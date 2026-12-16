// SPDX-License-Identifier: MIT OR Apache-2.0
//! Shared test fixtures. Enabled for tests in this crate and, via the
//! `test-fixtures` feature, for dependent crates. Not part of the runtime API.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use chrono::{DateTime, TimeZone, Utc};
use uuid::Uuid;

use crate::device::{Device, DeviceState, Vendor};
use crate::policy::{Policy, PolicyKind};
use crate::rate::{FullyLoadedRate, RateComponents};
use crate::units::{CentsPerKwh, Icp, Kw, Kwh, SocPercent};

/// A fixed reference instant: 2026-12-17 03:00 UTC.
pub fn now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 17, 3, 0, 0).unwrap()
}

pub fn device_id() -> Uuid {
    Uuid::from_u128(0x0000_0000_0000_0000_0000_0000_0000_0001)
}

pub fn icp() -> Icp {
    Icp::new("0000123456NNPA1").unwrap()
}

/// A plugged-in, controllable 13.5 kWh battery at 40 % with 5 kW limits.
pub fn battery() -> DeviceState {
    DeviceState {
        schema_version: crate::SCHEMA_VERSION.to_owned(),
        device_id: device_id(),
        vendor: Vendor::TeslaPowerwall,
        soc_percent: SocPercent::new(40.0).unwrap(),
        max_capacity_kwh: Kwh::new(13.5).unwrap(),
        current_charge_kw: Kw::new(0.0).unwrap(),
        max_charge_kw: Kw::new(5.0).unwrap(),
        max_discharge_kw: Kw::new(5.0).unwrap(),
        is_plugged_in: true,
        grid_connected: true,
        controllable: true,
        observed_at: now(),
    }
}

pub fn device_record() -> Device {
    Device {
        device_id: device_id(),
        vendor: Vendor::TeslaPowerwall,
        name: "Garage battery".to_owned(),
        icp: Some(icp()),
        created_at: now(),
    }
}

/// A current (non-forecast) rate of `total` ¢/kWh, split evenly across the
/// wholesale component so every field is exercised.
pub fn rate_at(timestamp: DateTime<Utc>, total: f64) -> FullyLoadedRate {
    let c = |v: f64| CentsPerKwh::new(v).unwrap();
    FullyLoadedRate::assemble(
        icp(),
        timestamp,
        RateComponents {
            wholesale_cents: c(total - 3.0),
            lines_variable: c(1.5),
            lines_fixed: c(0.5),
            retailer_margin: c(1.0),
        },
        false,
    )
    .unwrap()
}

pub fn rate(total: f64) -> FullyLoadedRate {
    rate_at(now(), total)
}

/// Cap 12 ¢/kWh, target 80 %, reserve floor 20 %.
pub fn policy() -> Policy {
    Policy {
        policy_id: "charge-when-cheap".to_owned(),
        kind: PolicyKind::ChargeWhenCheap,
        version: 1,
        max_price_cents: CentsPerKwh::new(12.0).unwrap(),
        target_soc_percent: SocPercent::new(80.0).unwrap(),
        reserve_floor_percent: SocPercent::new(20.0).unwrap(),
    }
}

/// Re-exported so tests can build a deterministic clock.
pub use crate::clock::FixedClock;
