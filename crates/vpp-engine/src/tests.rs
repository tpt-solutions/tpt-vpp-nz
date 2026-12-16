// SPDX-License-Identifier: MIT OR Apache-2.0
#![allow(clippy::unwrap_used, clippy::expect_used)]

use chrono::Duration;
use proptest::prelude::*;

use vpp_core::decision::Action;
use vpp_core::device::{DeviceState, Vendor};
use vpp_core::fixtures;
use vpp_core::rate::FullyLoadedRate;
use vpp_core::units::{Kw, Kwh, SocPercent};

use super::*;

const MAX_AGE_SECS: u64 = 600;

fn inputs(device: DeviceState, rate: Option<FullyLoadedRate>) -> DecisionInputs {
    DecisionInputs {
        now: fixtures::now(),
        device,
        rate,
        policy: fixtures::policy(),
        max_rate_age_secs: MAX_AGE_SECS,
    }
}

fn charge_kw(d: &Decision) -> Option<f64> {
    match d.action {
        Action::SetChargeRate { kw } => Some(kw.get()),
        Action::NoAction => None,
    }
}

fn proven(d: &Decision, name: &str) -> bool {
    d.preconditions.iter().any(|p| p.name == name && p.proven)
}

#[test]
fn cheap_price_low_soc_charges_at_the_interval_rate() {
    let d = decide(&inputs(fixtures::battery(), Some(fixtures::rate(4.0))));
    // 40 % -> 80 % of 13.5 kWh is 5.4 kWh; over 5 min that is 64.8 kW, capped at 5 kW.
    assert_eq!(charge_kw(&d), Some(5.0));
    assert_eq!(d.reasons.len(), 3);
    assert!(d.reasons[0].contains("below your"));
}

#[test]
fn small_top_up_is_sized_to_reach_target_not_the_device_maximum() {
    let mut dev = fixtures::battery();
    dev.soc_percent = SocPercent::new(79.0).unwrap();
    let d = decide(&inputs(dev, Some(fixtures::rate(4.0))));
    // 1 % of 13.5 kWh = 0.135 kWh over 5/60 h = 1.62 kW.
    let kw = charge_kw(&d).expect("charges");
    assert!((kw - 1.62).abs() < 1e-9, "got {kw}");
}

#[test]
fn price_at_cap_does_not_charge() {
    let d = decide(&inputs(fixtures::battery(), Some(fixtures::rate(12.0))));
    assert_eq!(d.action, Action::NoAction);
    assert!(d.reasons.iter().any(|r| r.contains("not below")));
}

#[test]
fn missing_price_is_fail_safe() {
    let d = decide(&inputs(fixtures::battery(), None));
    assert_eq!(d.action, Action::NoAction);
    assert!(d.reasons.iter().any(|r| r.contains("no price")));
}

#[test]
fn stale_price_is_fail_safe() {
    let old = fixtures::rate_at(
        fixtures::now() - Duration::seconds(i64::try_from(MAX_AGE_SECS).unwrap() + 1),
        4.0,
    );
    let d = decide(&inputs(fixtures::battery(), Some(old)));
    assert_eq!(d.action, Action::NoAction);
    assert!(!proven(&d, "rate_fresh"));
}

#[test]
fn future_price_is_not_trusted() {
    let future = fixtures::rate_at(fixtures::now() + Duration::seconds(30), 4.0);
    let d = decide(&inputs(fixtures::battery(), Some(future)));
    assert_eq!(d.action, Action::NoAction);
    assert!(!proven(&d, "rate_fresh"));
}

#[test]
fn forecast_price_is_ignored_in_v1() {
    let mut forecast = fixtures::rate(4.0);
    forecast.is_forecast = true;
    let d = decide(&inputs(fixtures::battery(), Some(forecast)));
    assert_eq!(d.action, Action::NoAction);
    assert!(!proven(&d, "rate_is_current"));
}

#[test]
fn uncontrollable_device_is_advisory_only() {
    let mut dev = fixtures::battery();
    dev.controllable = false;
    let d = decide(&inputs(dev, Some(fixtures::rate(4.0))));
    assert_eq!(d.action, Action::NoAction);
    assert!(d.reasons.iter().any(|r| r.contains("advisory-only")));
}

#[test]
fn islanded_device_does_not_charge() {
    let mut dev = fixtures::battery();
    dev.grid_connected = false;
    let d = decide(&inputs(dev, Some(fixtures::rate(4.0))));
    assert_eq!(d.action, Action::NoAction);
}

#[test]
fn unplugged_ev_does_not_charge_but_home_battery_does() {
    let mut ev = fixtures::battery();
    ev.vendor = Vendor::EvCharger;
    ev.is_plugged_in = false;
    assert_eq!(
        decide(&inputs(ev.clone(), Some(fixtures::rate(4.0)))).action,
        Action::NoAction
    );

    ev.vendor = Vendor::HomeBattery;
    assert!(charge_kw(&decide(&inputs(ev, Some(fixtures::rate(4.0))))).is_some());
}

#[test]
fn at_or_above_target_does_not_charge() {
    let mut dev = fixtures::battery();
    dev.soc_percent = SocPercent::new(80.0).unwrap();
    let d = decide(&inputs(dev, Some(fixtures::rate(4.0))));
    assert_eq!(d.action, Action::NoAction);
    assert!(!proven(&d, "soc_below_target"));
}

#[test]
fn zero_headroom_and_zero_capacity_are_refused() {
    let mut no_power = fixtures::battery();
    no_power.max_charge_kw = Kw::new(0.0).unwrap();
    assert_eq!(
        decide(&inputs(no_power, Some(fixtures::rate(4.0)))).action,
        Action::NoAction
    );

    let mut no_capacity = fixtures::battery();
    no_capacity.max_capacity_kwh = Kwh::new(0.0).unwrap();
    assert_eq!(
        decide(&inputs(no_capacity, Some(fixtures::rate(4.0)))).action,
        Action::NoAction
    );
}

#[test]
fn invalid_policy_is_refused() {
    let mut i = inputs(fixtures::battery(), Some(fixtures::rate(4.0)));
    i.policy.reserve_floor_percent = SocPercent::new(90.0).unwrap();
    let d = decide(&i);
    assert_eq!(d.action, Action::NoAction);
    assert!(d.reasons.iter().any(|r| r.contains("policy is invalid")));
}

#[test]
fn negative_prices_charge_when_under_cap() {
    // NZ spot prices can go negative; the fully loaded rate still goes below the cap.
    let d = decide(&inputs(fixtures::battery(), Some(fixtures::rate(-2.0))));
    assert_eq!(charge_kw(&d), Some(5.0));
}

#[test]
fn clamp_respects_controllability_and_limits() {
    let mut dev = fixtures::battery();
    assert_eq!(clamp_command(&dev, 99.0), 5.0);
    assert_eq!(clamp_command(&dev, -99.0), -5.0);
    assert_eq!(clamp_command(&dev, f64::NAN), 0.0);
    dev.controllable = false;
    assert_eq!(clamp_command(&dev, 3.0), 0.0);
}

#[test]
fn decisions_are_bit_identical_for_identical_inputs() {
    let i = inputs(fixtures::battery(), Some(fixtures::rate(4.0)));
    let a = decide(&i);
    let b = decide(&i);
    assert_eq!(a, b);
    assert_eq!(
        charge_kw(&a).map(f64::to_bits),
        charge_kw(&b).map(f64::to_bits)
    );
}

#[test]
fn replay_from_stored_json_reproduces_the_decision() {
    let i = inputs(fixtures::battery(), Some(fixtures::rate(4.0)));
    let original = decide(&i);
    let stored = serde_json::to_string(&i).unwrap();
    let replayed = replay_json(&stored).unwrap();
    assert_eq!(original, replayed);
    assert_eq!(replay(&i), original);
}

#[test]
fn every_precondition_is_reported_even_after_a_failure() {
    let mut dev = fixtures::battery();
    dev.grid_connected = false;
    let d = decide(&inputs(dev, None));
    let names: Vec<&str> = d.preconditions.iter().map(|p| p.name.as_str()).collect();
    for expected in [
        "rate_available",
        "price_below_cap",
        "grid_connected",
        "soc_below_target",
    ] {
        assert!(names.contains(&expected), "missing {expected}");
    }
}

fn arb_device() -> impl Strategy<Value = DeviceState> {
    (
        0.0f64..=100.0,
        0.0f64..=100.0,
        0.0f64..=30.0,
        0.0f64..=30.0,
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(|(soc, cap, max_c, max_d, plugged, grid, ctrl)| {
            let mut d = fixtures::battery();
            d.soc_percent = SocPercent::new(soc).unwrap();
            d.max_capacity_kwh = Kwh::new(cap).unwrap();
            d.max_charge_kw = Kw::new(max_c).unwrap();
            d.max_discharge_kw = Kw::new(max_d).unwrap();
            d.is_plugged_in = plugged;
            d.grid_connected = grid;
            d.controllable = ctrl;
            d
        })
}

fn arb_rate() -> impl Strategy<Value = Option<FullyLoadedRate>> {
    prop_oneof![
        Just(None),
        (-50.0f64..=100.0, -1200i64..=1200, any::<bool>()).prop_map(|(total, age, forecast)| {
            let mut r = fixtures::rate_at(fixtures::now() - Duration::seconds(age), total);
            r.is_forecast = forecast;
            Some(r)
        }),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(2000))]

    /// Never charge above the device's maximum, never push SoC past 100 % or
    /// the target, never command a controllable-false device.
    #[test]
    fn safety_invariants_hold(device in arb_device(), rate in arb_rate()) {
        let i = inputs(device.clone(), rate);
        let d = decide(&i);
        if let Action::SetChargeRate { kw } = d.action {
            prop_assert!(kw.get().is_finite());
            prop_assert!(kw.get() > 0.0, "charging only");
            prop_assert!(kw.get() <= device.max_charge_kw.get() + 1e-12);
            prop_assert!(device.controllable, "never command an uncontrollable device");
            let projected = projected_soc(&device, kw.get());
            prop_assert!(projected <= 100.0);
            prop_assert!(projected <= fixtures::policy().target_soc_percent.get() + 1e-9);
        }
    }

    /// A price older than the limit, from the future, or a forecast never produces a charge.
    #[test]
    fn untrusted_prices_never_charge(device in arb_device(), age in -1200i64..=1200, forecast in any::<bool>()) {
        let max_age = i64::try_from(MAX_AGE_SECS).unwrap();
        let mut rate = fixtures::rate_at(fixtures::now() - Duration::seconds(age), 1.0);
        rate.is_forecast = forecast;
        let untrusted = age > max_age || age < 0 || forecast;
        let d = decide(&inputs(device, Some(rate)));
        if untrusted {
            prop_assert_eq!(d.action, Action::NoAction);
        }
    }

    /// Identical inputs always give identical decisions.
    #[test]
    fn determinism(device in arb_device(), rate in arb_rate()) {
        let i = inputs(device, rate);
        prop_assert_eq!(decide(&i), decide(&i));
    }

    /// Decisions reproduce from their serialised inputs.
    #[test]
    fn replay_is_exact(device in arb_device(), rate in arb_rate()) {
        let i = inputs(device, rate);
        let json = serde_json::to_string(&i).unwrap();
        prop_assert_eq!(decide(&i), replay_json(&json).unwrap());
    }
}
