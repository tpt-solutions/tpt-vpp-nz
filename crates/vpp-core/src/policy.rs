// SPDX-License-Identifier: MIT OR Apache-2.0
use serde::{Deserialize, Serialize};

use crate::error::VppError;
use crate::units::{CentsPerKwh, SocPercent};

/// The built-in policy kinds. Only `ChargeWhenCheap` exists in v1; the DSL
/// (Phase 8) will add more.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyKind {
    ChargeWhenCheap,
}

/// User-configured policy parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Policy {
    pub policy_id: String,
    pub kind: PolicyKind,
    /// Increases whenever the parameters change; recorded in audit events.
    pub version: u32,
    /// Charge only when the fully loaded rate is strictly below this.
    pub max_price_cents: CentsPerKwh,
    /// Charge only while state of charge is strictly below this.
    pub target_soc_percent: SocPercent,
    /// Never discharge below this (used by discharge policies).
    pub reserve_floor_percent: SocPercent,
}

impl Policy {
    /// Checks the cross-field rules the types cannot express.
    pub fn validate(&self) -> Result<(), VppError> {
        if self.policy_id.trim().is_empty() {
            return Err(VppError::Invalid {
                field: "policy_id",
                reason: "must not be empty".to_owned(),
            });
        }
        if self.version == 0 {
            return Err(VppError::Invalid {
                field: "version",
                reason: "must be at least 1".to_owned(),
            });
        }
        if self.reserve_floor_percent.get() > self.target_soc_percent.get() {
            return Err(VppError::Invalid {
                field: "reserve_floor_percent",
                reason: "must not exceed target_soc_percent".to_owned(),
            });
        }
        Ok(())
    }
}
