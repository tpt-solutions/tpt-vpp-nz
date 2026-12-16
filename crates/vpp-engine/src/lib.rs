// SPDX-License-Identifier: MIT OR Apache-2.0
//! The decision engine.
//!
//! Pure and deterministic: no I/O, no wall clock. The current time is an
//! input, so the same [`DecisionInputs`] always produce bit-identical
//! [`Decision`]s, and a stored decision can be replayed exactly.
//!
//! Fail-safe by construction: an action is emitted only when every
//! precondition is proven. Postconditions are checked on the chosen action
//! before it is returned. Any failure yields [`Action::NoAction`] with
//! plain-English reasons.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use vpp_core::decision::{Action, Decision, PreconditionResult};
use vpp_core::device::{DeviceState, Vendor};
use vpp_core::policy::{Policy, PolicyKind};
use vpp_core::rate::FullyLoadedRate;
use vpp_core::units::{Kw, SocPercent};

/// Hours in one dispatch interval. Commands are sized to hold for this long.
pub const DISPATCH_INTERVAL_HOURS: f64 = 5.0 / 60.0;

/// Everything one decision depends on. Stored with each audit event so the
/// decision can be replayed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DecisionInputs {
    pub now: DateTime<Utc>,
    pub device: DeviceState,
    /// `None` when no price is available for the device's ICP.
    pub rate: Option<FullyLoadedRate>,
    pub policy: Policy,
    /// Prices older than this are treated as unavailable.
    pub max_rate_age_secs: u64,
}

/// Re-runs a decision from stored inputs. Identical output to the original run.
pub fn replay(inputs: &DecisionInputs) -> Decision {
    decide(inputs)
}

/// Replays a decision from its stored JSON inputs.
pub fn replay_json(inputs_json: &str) -> Result<Decision, serde_json::Error> {
    let inputs: DecisionInputs = serde_json::from_str(inputs_json)?;
    Ok(decide(&inputs))
}

/// Produces the decision for one device at `inputs.now`.
pub fn decide(inputs: &DecisionInputs) -> Decision {
    let mut checks = Checks::default();

    match inputs.policy.validate() {
        Ok(()) => checks.add("policy_valid", true, "policy parameters are consistent"),
        Err(e) => checks.add("policy_valid", false, format!("policy is invalid: {e}")),
    }
    match inputs.device.validate() {
        Ok(()) => checks.add("device_state_valid", true, "device state is well-formed"),
        Err(e) => checks.add(
            "device_state_valid",
            false,
            format!("device state is invalid: {e}"),
        ),
    }

    let (action, reasons) = match inputs.policy.kind {
        PolicyKind::ChargeWhenCheap => charge_when_cheap(inputs, &mut checks),
    };

    let reasons = match action {
        Action::NoAction => checks.failure_reasons(reasons),
        Action::SetChargeRate { .. } => reasons,
    };

    Decision {
        device_id: inputs.device.device_id,
        policy_id: inputs.policy.policy_id.clone(),
        decided_at: inputs.now,
        action,
        preconditions: checks.0,
        reasons,
    }
}

/// `ChargeWhenCheap`: charge while the price is below the cap and the battery
/// is below target. Mirrors the `requires`/`ensures`/`action` block in spec §3.3.
fn charge_when_cheap(inputs: &DecisionInputs, checks: &mut Checks) -> (Action, Vec<String>) {
    let d = &inputs.device;
    let p = &inputs.policy;
    let max_age = Duration::seconds(i64::try_from(inputs.max_rate_age_secs).unwrap_or(i64::MAX));

    // requires { ... } — every precondition is recorded, even after a failure,
    // so the decision history can explain all of them.
    match &inputs.rate {
        Some(_) => checks.add("rate_available", true, "a price is available"),
        None => checks.add(
            "rate_available",
            false,
            "no price is available for this ICP",
        ),
    }
    let fresh = inputs
        .rate
        .as_ref()
        .is_some_and(|r| r.is_fresh(inputs.now, max_age));
    checks.add(
        "rate_fresh",
        fresh,
        if fresh {
            format!("price is no older than {}s", inputs.max_rate_age_secs)
        } else {
            format!(
                "price is missing, from the future, or older than {}s",
                inputs.max_rate_age_secs
            )
        },
    );
    let current = inputs.rate.as_ref().is_some_and(|r| !r.is_forecast);
    checks.add(
        "rate_is_current",
        current,
        if current {
            "price is a current price, not a forecast".to_owned()
        } else {
            "price is a forecast; v1 reacts only to current prices".to_owned()
        },
    );
    let under_cap = inputs
        .rate
        .as_ref()
        .is_some_and(|r| r.total_cents < p.max_price_cents);
    let price_detail = match &inputs.rate {
        Some(r) => format!(
            "price {:.2} c/kWh is {} your {:.2} c/kWh cap",
            r.total_cents.get(),
            if under_cap { "below" } else { "not below" },
            p.max_price_cents.get()
        ),
        None => "no price, so the cap cannot be checked".to_owned(),
    };
    checks.add("price_below_cap", under_cap, price_detail);

    checks.add(
        "device_controllable",
        d.controllable,
        if d.controllable {
            "device accepts commands".to_owned()
        } else {
            "device is advisory-only and cannot be controlled".to_owned()
        },
    );
    checks.add(
        "grid_connected",
        d.grid_connected,
        if d.grid_connected {
            "device is grid connected".to_owned()
        } else {
            "device is not grid connected".to_owned()
        },
    );
    let home_battery = d.vendor == Vendor::HomeBattery;
    let can_charge_here = d.is_plugged_in || home_battery;
    checks.add(
        "plugged_in_or_home_battery",
        can_charge_here,
        if can_charge_here {
            "device is connected for charging".to_owned()
        } else {
            "vehicle is not plugged in".to_owned()
        },
    );
    let below_target = d.soc_percent < p.target_soc_percent;
    checks.add(
        "soc_below_target",
        below_target,
        format!(
            "battery at {:.1}% is {} target {:.1}%",
            d.soc_percent.get(),
            if below_target { "below" } else { "at or above" },
            p.target_soc_percent.get()
        ),
    );
    let has_capacity = d.max_capacity_kwh.get() > 0.0;
    checks.add(
        "capacity_known",
        has_capacity,
        if has_capacity {
            "battery capacity is known".to_owned()
        } else {
            "battery capacity is zero".to_owned()
        },
    );
    let can_charge = d.max_charge_kw.get() > 0.0;
    checks.add(
        "charge_headroom",
        can_charge,
        format!("device can charge at up to {:.2} kW", d.max_charge_kw.get()),
    );

    if !checks.all_proven() {
        return (Action::NoAction, Vec::new());
    }

    // action { SetChargeRate(kw: optimal_rate(device, rate)) }
    let candidate = clamp_command(d, optimal_rate(d, p.target_soc_percent));
    if candidate <= 0.0 {
        checks.add(
            "charge_needed",
            false,
            "no charge is needed to reach the target in this interval",
        );
        return (Action::NoAction, Vec::new());
    }
    checks.add(
        "charge_needed",
        true,
        format!("{candidate:.2} kW is needed"),
    );

    // ensures { ... } — checked before the action is emitted.
    let projected = projected_soc(d, candidate);
    let within_rate = candidate <= d.max_charge_kw.get() + f64::EPSILON;
    checks.add(
        "post_max_charge_respected",
        within_rate,
        format!(
            "{candidate:.2} kW is within the {:.2} kW limit",
            d.max_charge_kw.get()
        ),
    );
    let within_soc = projected <= p.target_soc_percent.get() + 1e-9 && projected <= 100.0;
    checks.add(
        "post_soc_within_target",
        within_soc,
        format!("projected state of charge {projected:.1}% stays within target"),
    );
    if !(within_rate && within_soc) {
        return (Action::NoAction, Vec::new());
    }

    match Kw::new(candidate) {
        Ok(kw) => (
            Action::SetChargeRate { kw },
            vec![
                format!(
                    "price {:.2} c/kWh is below your {:.2} c/kWh cap",
                    inputs
                        .rate
                        .as_ref()
                        .map_or(f64::NAN, |r| r.total_cents.get()),
                    p.max_price_cents.get()
                ),
                format!(
                    "battery at {:.1}% is below your {:.1}% target",
                    d.soc_percent.get(),
                    p.target_soc_percent.get()
                ),
                format!(
                    "charging at {candidate:.2} kW for {} minutes, reaching about {projected:.1}%",
                    (DISPATCH_INTERVAL_HOURS * 60.0).round()
                ),
            ],
        ),
        Err(_) => {
            checks.add("post_finite", false, "computed rate is not a finite number");
            (Action::NoAction, Vec::new())
        }
    }
}

/// The charge rate (kW) that reaches `target` within one dispatch interval,
/// capped at the device's maximum charge rate. Zero when already at target.
pub fn optimal_rate(device: &DeviceState, target: SocPercent) -> f64 {
    let capacity = device.max_capacity_kwh.get();
    let missing_kwh = ((target.get() - device.soc_percent.get()) / 100.0 * capacity).max(0.0);
    (missing_kwh / DISPATCH_INTERVAL_HOURS)
        .min(device.max_charge_kw.get())
        .max(0.0)
}

/// Safety clamp applied to every command, independent of policy: zero when
/// the device is not controllable, otherwise within its charge and discharge limits.
pub fn clamp_command(device: &DeviceState, kw: f64) -> f64 {
    if !device.controllable || !kw.is_finite() {
        return 0.0;
    }
    kw.clamp(-device.max_discharge_kw.get(), device.max_charge_kw.get())
}

/// State of charge after holding `kw` for one dispatch interval.
pub fn projected_soc(device: &DeviceState, kw: f64) -> f64 {
    let capacity = device.max_capacity_kwh.get();
    if capacity <= 0.0 {
        return device.soc_percent.get();
    }
    device.soc_percent.get() + kw * DISPATCH_INTERVAL_HOURS / capacity * 100.0
}

#[derive(Default)]
struct Checks(Vec<PreconditionResult>);

impl Checks {
    fn add(&mut self, name: &str, proven: bool, detail: impl Into<String>) {
        self.0.push(PreconditionResult {
            name: name.to_owned(),
            proven,
            detail: detail.into(),
        });
    }

    fn all_proven(&self) -> bool {
        self.0.iter().all(|c| c.proven)
    }

    /// Reasons for a refusal: the details of every failed check, in order.
    /// Falls back to `fallback` if nothing failed (should not happen).
    fn failure_reasons(&self, fallback: Vec<String>) -> Vec<String> {
        let failed: Vec<String> = self
            .0
            .iter()
            .filter(|c| !c.proven)
            .map(|c| c.detail.clone())
            .collect();
        if failed.is_empty() {
            if fallback.is_empty() {
                vec!["no action is needed".to_owned()]
            } else {
                fallback
            }
        } else {
            failed
        }
    }
}

#[cfg(test)]
mod tests;
