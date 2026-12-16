// SPDX-License-Identifier: MIT OR Apache-2.0
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::units::Kw;

/// What the engine asks an adapter to do.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    /// Do nothing. The fail-safe default.
    NoAction,
    /// Set the signed charge rate. Positive charges, negative discharges.
    SetChargeRate { kw: Kw },
}

/// Outcome of one precondition check.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PreconditionResult {
    pub name: String,
    pub proven: bool,
    /// Human-readable explanation, e.g. "4.2 c/kWh is below the 12.0 c/kWh cap".
    pub detail: String,
}

/// The engine's output for one device at one instant.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    pub device_id: Uuid,
    pub policy_id: String,
    pub decided_at: DateTime<Utc>,
    pub action: Action,
    pub preconditions: Vec<PreconditionResult>,
    /// Plain-English reasons, shown to users in the decision history.
    pub reasons: Vec<String>,
}

impl Decision {
    /// Names of the preconditions that were proven.
    pub fn proven_names(&self) -> Vec<String> {
        self.preconditions
            .iter()
            .filter(|p| p.proven)
            .map(|p| p.name.clone())
            .collect()
    }
}
