// SPDX-License-Identifier: MIT OR Apache-2.0
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::VppError;
use crate::units::{Icp, Kw, Kwh, SocPercent};

/// Hardware vendor or device class. Adapters map their hardware onto one of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Vendor {
    TeslaPowerwall,
    AoteaAe1,
    BydAtto,
    AnkerSolix,
    /// Generic stationary battery (e.g. Modbus/SunSpec, MQTT, HTTP adapters).
    HomeBattery,
    /// Generic EV charger (OCPP and similar).
    EvCharger,
    Other,
}

/// A registered device, as stored by the orchestrator.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Device {
    pub device_id: Uuid,
    pub vendor: Vendor,
    pub name: String,
    pub icp: Option<Icp>,
    pub created_at: DateTime<Utc>,
}

/// The canonical device state every adapter normalises into.
///
/// `schemas/device_state.schema.json` is the wire contract for this type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DeviceState {
    pub schema_version: String,
    pub device_id: Uuid,
    pub vendor: Vendor,
    pub soc_percent: SocPercent,
    pub max_capacity_kwh: Kwh,
    /// Negative means discharging.
    pub current_charge_kw: Kw,
    /// Non-negative charge ceiling.
    pub max_charge_kw: Kw,
    /// Non-negative discharge ceiling (magnitude).
    pub max_discharge_kw: Kw,
    pub is_plugged_in: bool,
    pub grid_connected: bool,
    /// False when the device only reports state and cannot accept commands.
    pub controllable: bool,
    pub observed_at: DateTime<Utc>,
}

impl DeviceState {
    /// Checks the invariants the serde layer cannot express.
    pub fn validate(&self) -> Result<(), VppError> {
        crate::check_schema_version(&self.schema_version)?;
        if self.max_charge_kw.get() < 0.0 {
            return Err(VppError::Invalid {
                field: "max_charge_kw",
                reason: "must not be negative".to_owned(),
            });
        }
        if self.max_discharge_kw.get() < 0.0 {
            return Err(VppError::Invalid {
                field: "max_discharge_kw",
                reason: "must not be negative".to_owned(),
            });
        }
        Ok(())
    }
}
