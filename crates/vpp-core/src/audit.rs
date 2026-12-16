// SPDX-License-Identifier: MIT OR Apache-2.0
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::decision::{Action, Decision};
use crate::rate::FullyLoadedRate;

/// One decision, recorded for later explanation and replay.
///
/// `schemas/audit_event.schema.json` is the wire contract for this type.
/// The hash chain (`prev_hash` / `hash`) is added in Phase 8 as a minor
/// schema bump; readers of 1.0 ignore unknown fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AuditEvent {
    pub schema_version: String,
    pub event_id: Uuid,
    pub ts: DateTime<Utc>,
    pub device_id: Uuid,
    pub rate_snapshot: Option<FullyLoadedRate>,
    pub policy_id: String,
    pub preconditions_proven: Vec<String>,
    pub action_taken: Action,
    pub reasons: Vec<String>,
}

impl AuditEvent {
    /// Builds an audit event from a decision. `event_id` is supplied by the
    /// caller so this function stays deterministic.
    pub fn from_decision(
        event_id: Uuid,
        decision: &Decision,
        rate: Option<&FullyLoadedRate>,
    ) -> Self {
        Self {
            schema_version: crate::SCHEMA_VERSION.to_owned(),
            event_id,
            ts: decision.decided_at,
            device_id: decision.device_id,
            rate_snapshot: rate.cloned(),
            policy_id: decision.policy_id.clone(),
            preconditions_proven: decision.proven_names(),
            action_taken: decision.action,
            reasons: decision.reasons.clone(),
        }
    }
}
