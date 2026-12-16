// SPDX-License-Identifier: MIT OR Apache-2.0
//! The orchestrator: one dispatch cycle per five minutes (spec §4).
//!
//! For every registered device, a cycle polls the adapter, reads the latest
//! price, asks the engine for a decision, writes the audit record, and only
//! then dispatches the command. Writing the audit record first means a
//! decision is never acted on without a record of it.
//!
//! Safety holds in this layer too:
//! - an emergency stop holds every device,
//! - a price at or above the spike threshold pauses every device,
//! - a failed poll or failed audit write holds the device.
//!
//! Commands and audit events are named from the cycle start, so re-running a
//! cycle cannot dispatch or record a decision twice.

use std::sync::atomic::{AtomicBool, Ordering};

use chrono::{DateTime, Utc};
use tracing::{info, warn};
use uuid::Uuid;
use vpp_adapter::{AdapterError, DeviceAdapter};
use vpp_core::audit::AuditEvent;
use vpp_core::command::{Command, CommandStatus};
use vpp_core::decision::{Action, Decision, PreconditionResult};
use vpp_core::device::Device;
use vpp_core::policy::Policy;
use vpp_core::rate::FullyLoadedRate;
use vpp_core::time::{interval_start, Interval};
use vpp_core::units::Icp;
use vpp_engine::{decide, replay_json, DecisionInputs};
use vpp_store::{Store, StoreError};

/// Namespace for deterministic ids (UUID v5). Changing it changes every id.
const ID_NAMESPACE: Uuid = Uuid::from_u128(0x7470_742d_7670_702d_6379_636c_652d_3031);

#[derive(Debug, thiserror::Error)]
pub enum OrchestratorError {
    #[error(transparent)]
    Store(#[from] StoreError),

    #[error("device {0} is already registered")]
    Duplicate(Uuid),

    #[error("no audit event {0}")]
    UnknownEvent(Uuid),

    #[error("stored inputs for event {0} do not parse: {1}")]
    CorruptInputs(Uuid, String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CycleConfig {
    pub max_rate_age_secs: u64,
    /// A price at or above this pauses every device (c/kWh).
    pub spike_threshold_cents: f64,
    /// Dispatch attempts per command. The same command_id is reused, so a
    /// retry cannot apply twice.
    pub max_command_attempts: u32,
}

impl Default for CycleConfig {
    fn default() -> Self {
        Self {
            max_rate_age_secs: 600,
            spike_threshold_cents: 50.0,
            max_command_attempts: 3,
        }
    }
}

/// Steps of one cycle, as offsets from the cycle start (spec §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    PriceFetch,
    AdapterPoll,
    Assemble,
    Decide,
    Dispatch,
    Confirm,
    Persist,
}

pub const TIMELINE: [(i64, Step); 7] = [
    (0, Step::PriceFetch),
    (5, Step::AdapterPoll),
    (10, Step::Assemble),
    (11, Step::Decide),
    (12, Step::Dispatch),
    (15, Step::Confirm),
    (16, Step::Persist),
];

/// The five-minute cycle that `now` falls in.
pub fn cycle_start(now: DateTime<Utc>) -> DateTime<Utc> {
    interval_start(now, Interval::FiveMinute)
}

#[derive(Debug, Clone, PartialEq)]
pub enum DeviceOutcome {
    Dispatched {
        command_id: Uuid,
        status: CommandStatus,
    },
    Held,
    PollFailed(String),
    DispatchFailed(String),
    AuditFailed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeviceReport {
    pub device_id: Uuid,
    pub action: Action,
    pub outcome: DeviceOutcome,
    pub reasons: Vec<String>,
}

/// Running totals since the orchestrator started. Exposed on `/v1/metrics`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Metrics {
    pub cycles: u64,
    pub dispatched: u64,
    pub held: u64,
    pub poll_failures: u64,
    pub dispatch_failures: u64,
    pub audit_failures: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CycleReport {
    pub cycle_start: DateTime<Utc>,
    pub emergency_stop: bool,
    pub devices: Vec<DeviceReport>,
}

struct Slot {
    adapter: Box<dyn DeviceAdapter>,
    policy: Policy,
    icp: Option<Icp>,
}

impl<S: Store + std::fmt::Debug> std::fmt::Debug for Orchestrator<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Orchestrator")
            .field("store", &self.store)
            .field("devices", &self.slots.len())
            .field("emergency_stop", &self.emergency_stop_engaged())
            .finish()
    }
}

pub struct Orchestrator<S: Store> {
    store: S,
    config: CycleConfig,
    slots: Vec<Slot>,
    emergency_stop: AtomicBool,
    metrics: Metrics,
}

impl<S: Store> Orchestrator<S> {
    pub fn new(store: S, config: CycleConfig) -> Self {
        Self {
            store,
            config,
            slots: Vec::new(),
            emergency_stop: AtomicBool::new(false),
            metrics: Metrics::default(),
        }
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    /// Registers a device, storing its record. Duplicate ids are refused.
    pub fn register(
        &mut self,
        adapter: Box<dyn DeviceAdapter>,
        policy: Policy,
        icp: Option<Icp>,
        now: DateTime<Utc>,
    ) -> Result<(), OrchestratorError> {
        let device_id = adapter.device_id();
        if self
            .slots
            .iter()
            .any(|s| s.adapter.device_id() == device_id)
        {
            return Err(OrchestratorError::Duplicate(device_id));
        }
        let info = adapter.info();
        self.store.upsert_device(&Device {
            device_id,
            vendor: info.vendor,
            name: info.name,
            icp: icp.clone(),
            created_at: now,
        })?;
        self.slots.push(Slot {
            adapter,
            policy,
            icp,
        });
        Ok(())
    }

    pub fn metrics(&self) -> Metrics {
        self.metrics
    }

    /// Holds every device until released. Takes effect from the next cycle.
    pub fn engage_emergency_stop(&self) {
        warn!("emergency stop engaged");
        self.emergency_stop.store(true, Ordering::SeqCst);
    }

    pub fn release_emergency_stop(&self) {
        info!("emergency stop released");
        self.emergency_stop.store(false, Ordering::SeqCst);
    }

    pub fn emergency_stop_engaged(&self) -> bool {
        self.emergency_stop.load(Ordering::SeqCst)
    }

    /// Runs one cycle for the cycle that contains `now`.
    pub fn run_cycle(&mut self, now: DateTime<Utc>) -> CycleReport {
        let stop = self.emergency_stop_engaged();
        let start = cycle_start(now);
        let Self {
            store,
            config,
            slots,
            metrics,
            ..
        } = self;
        let devices: Vec<DeviceReport> = slots
            .iter_mut()
            .map(|slot| run_device(store, config, slot, start, stop))
            .collect();
        metrics.cycles += 1;
        for device in &devices {
            match device.outcome {
                DeviceOutcome::Dispatched { .. } => metrics.dispatched += 1,
                DeviceOutcome::Held => metrics.held += 1,
                DeviceOutcome::PollFailed(_) => metrics.poll_failures += 1,
                DeviceOutcome::DispatchFailed(_) => metrics.dispatch_failures += 1,
                DeviceOutcome::AuditFailed(_) => metrics.audit_failures += 1,
            }
        }
        CycleReport {
            cycle_start: start,
            emergency_stop: stop,
            devices,
        }
    }
}

fn run_device<S: Store>(
    store: &S,
    config: &CycleConfig,
    slot: &mut Slot,
    start: DateTime<Utc>,
    stop: bool,
) -> DeviceReport {
    let device_id = slot.adapter.device_id();
    let policy_id = slot.policy.policy_id.clone();

    // AdapterPoll
    let state = match slot.adapter.poll_state(start) {
        Ok(state) => state,
        Err(e) => {
            warn!(%device_id, error = %e, "poll failed; holding device");
            return hold_and_audit(
                store,
                device_id,
                &policy_id,
                start,
                None,
                vec![check(
                    "device_polled",
                    false,
                    format!("device could not be polled: {e}"),
                )],
                DeviceOutcome::PollFailed(e.to_string()),
            );
        }
    };
    if let Err(e) = store.record_telemetry(&state) {
        warn!(%device_id, error = %e, "telemetry write failed");
    }

    // Assemble
    let rate = slot
        .icp
        .as_ref()
        .and_then(|icp| match store.latest_rate(icp) {
            Ok(rate) => rate,
            Err(e) => {
                warn!(%device_id, error = %e, "rate read failed; treating price as unavailable");
                None
            }
        });

    // Decide
    let inputs = DecisionInputs {
        now: start,
        device: state,
        rate: rate.clone(),
        policy: slot.policy.clone(),
        max_rate_age_secs: config.max_rate_age_secs,
    };

    if stop {
        return hold_and_audit(
            store,
            device_id,
            &policy_id,
            start,
            rate.as_ref(),
            vec![check(
                "no_emergency_stop",
                false,
                "emergency stop is engaged",
            )],
            DeviceOutcome::Held,
        );
    }
    if let Some(r) = rate
        .as_ref()
        .filter(|r| r.total_cents.get() >= config.spike_threshold_cents)
    {
        let detail = format!(
            "price {:.2} c/kWh is at or above the {:.2} c/kWh spike threshold; devices paused",
            r.total_cents.get(),
            config.spike_threshold_cents
        );
        return hold_and_audit(
            store,
            device_id,
            &policy_id,
            start,
            rate.as_ref(),
            vec![check("no_price_spike", false, detail)],
            DeviceOutcome::Held,
        );
    }

    let decision = decide(&inputs);
    let inputs_json = match serde_json::to_string(&inputs) {
        Ok(json) => json,
        Err(e) => {
            return hold_and_audit(
                store,
                device_id,
                &policy_id,
                start,
                rate.as_ref(),
                vec![check(
                    "inputs_recorded",
                    false,
                    format!("inputs could not be recorded: {e}"),
                )],
                DeviceOutcome::Held,
            )
        }
    };

    // Persist the decision before acting on it.
    let event = AuditEvent::from_decision(
        event_id(device_id, start, "decision"),
        &decision,
        rate.as_ref(),
    );
    if let Err(e) = store.append_audit(&event, Some(&inputs_json)) {
        warn!(%device_id, error = %e, "audit write failed; not dispatching");
        return DeviceReport {
            device_id,
            action: Action::NoAction,
            outcome: DeviceOutcome::AuditFailed(e.to_string()),
            reasons: decision.reasons,
        };
    }

    // Dispatch
    let outcome = match decision.action {
        Action::NoAction => DeviceOutcome::Held,
        Action::SetChargeRate { .. } => dispatch(slot, config, device_id, start, decision.action),
    };
    info!(%device_id, action = ?decision.action, "cycle complete");
    DeviceReport {
        device_id,
        action: decision.action,
        outcome,
        reasons: decision.reasons,
    }
}

fn dispatch(
    slot: &mut Slot,
    config: &CycleConfig,
    device_id: Uuid,
    start: DateTime<Utc>,
    action: Action,
) -> DeviceOutcome {
    let command = Command {
        schema_version: vpp_core::SCHEMA_VERSION.to_owned(),
        command_id: event_id(device_id, start, "command"),
        device_id,
        issued_at: start,
        action,
    };
    let mut last_error = String::from("no attempt made");
    for attempt in 1..=config.max_command_attempts.max(1) {
        match slot.adapter.set_command(&command) {
            Ok(result) if result.status != CommandStatus::Failed => {
                return DeviceOutcome::Dispatched {
                    command_id: command.command_id,
                    status: result.status,
                };
            }
            Ok(result) => {
                last_error = result
                    .message
                    .unwrap_or_else(|| "command failed".to_owned());
            }
            Err(e) => last_error = describe(&e),
        }
        warn!(%device_id, attempt, error = %last_error, "command attempt failed");
    }
    DeviceOutcome::DispatchFailed(last_error)
}

fn describe(e: &AdapterError) -> String {
    e.to_string()
}

/// Records a hold decision (the orchestrator, not the engine, chose not to act)
/// and returns the device report. Inputs are not stored, so the event is
/// marked as not replayable.
fn hold_and_audit<S: Store>(
    store: &S,
    device_id: Uuid,
    policy_id: &str,
    start: DateTime<Utc>,
    rate: Option<&FullyLoadedRate>,
    preconditions: Vec<PreconditionResult>,
    outcome: DeviceOutcome,
) -> DeviceReport {
    let reasons: Vec<String> = preconditions
        .iter()
        .filter(|p| !p.proven)
        .map(|p| p.detail.clone())
        .collect();
    let decision = Decision {
        device_id,
        policy_id: policy_id.to_owned(),
        decided_at: start,
        action: Action::NoAction,
        preconditions,
        reasons: reasons.clone(),
    };
    let event = AuditEvent::from_decision(event_id(device_id, start, "decision"), &decision, rate);
    let outcome = match store.append_audit(&event, None) {
        Ok(_) => outcome,
        Err(e) => {
            warn!(%device_id, error = %e, "audit write failed for a hold");
            DeviceOutcome::AuditFailed(e.to_string())
        }
    };
    DeviceReport {
        device_id,
        action: Action::NoAction,
        outcome,
        reasons,
    }
}

fn check(name: &str, proven: bool, detail: impl Into<String>) -> PreconditionResult {
    PreconditionResult {
        name: name.to_owned(),
        proven,
        detail: detail.into(),
    }
}

/// Deterministic id for a cycle's record of `kind` for one device.
fn event_id(device_id: Uuid, start: DateTime<Utc>, kind: &str) -> Uuid {
    let name = format!("{kind}:{device_id}:{}", start.timestamp());
    Uuid::new_v5(&ID_NAMESPACE, name.as_bytes())
}

/// The result of re-running a recorded decision from its stored inputs.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplayCheck {
    pub event_id: Uuid,
    /// `None` when the event was a hold with no engine inputs to replay.
    pub matches: Option<bool>,
    pub replayed: Option<Decision>,
}

/// Re-runs the engine on the stored inputs of `event_id` and compares the result
/// with the recorded action and proven preconditions.
pub fn replay_audit<S: Store>(store: &S, event_id: Uuid) -> Result<ReplayCheck, OrchestratorError> {
    let entry = store
        .audit_entry(event_id)?
        .ok_or(OrchestratorError::UnknownEvent(event_id))?;
    let Some(json) = entry.inputs_json.as_deref() else {
        return Ok(ReplayCheck {
            event_id,
            matches: None,
            replayed: None,
        });
    };
    let replayed =
        replay_json(json).map_err(|e| OrchestratorError::CorruptInputs(event_id, e.to_string()))?;
    let matches = replayed.action == entry.event.action_taken
        && replayed.proven_names() == entry.event.preconditions_proven;
    Ok(ReplayCheck {
        event_id,
        matches: Some(matches),
        replayed: Some(replayed),
    })
}

#[cfg(test)]
mod tests;
