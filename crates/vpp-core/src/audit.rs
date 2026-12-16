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

impl AuditEvent {
    /// A plain-English account of the decision, for the decision history
    /// ("Why did it charge at 3:14 AM?").
    pub fn explain(&self) -> String {
        let action = match self.action_taken {
            Action::NoAction => "took no action".to_owned(),
            Action::SetChargeRate { kw } => format!("set the charge rate to {:.2} kW", kw.get()),
        };
        let because = if self.reasons.is_empty() {
            String::new()
        } else {
            format!(" because {}", self.reasons.join(", and "))
        };
        format!(
            "At {} policy '{}' {}{}.",
            self.ts.format("%Y-%m-%d %H:%M UTC"),
            self.policy_id,
            action,
            because
        )
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use super::*;
    use crate::fixtures;
    use crate::units::Kw;

    #[test]
    fn explains_a_charge_in_plain_english() {
        let event = AuditEvent {
            schema_version: crate::SCHEMA_VERSION.to_owned(),
            event_id: Uuid::from_u128(1),
            ts: fixtures::now(),
            device_id: fixtures::device_id(),
            rate_snapshot: None,
            policy_id: "charge-when-cheap".to_owned(),
            preconditions_proven: vec![],
            action_taken: Action::SetChargeRate {
                kw: Kw::new(5.0).unwrap(),
            },
            reasons: vec!["price 4.00 c/kWh is below your 12.00 c/kWh cap".to_owned()],
        };
        assert_eq!(
            event.explain(),
            "At 2026-12-17 03:00 UTC policy 'charge-when-cheap' set the charge rate to 5.00 kW because price 4.00 c/kWh is below your 12.00 c/kWh cap."
        );
    }

    #[test]
    fn explains_a_hold() {
        let mut event = AuditEvent {
            schema_version: crate::SCHEMA_VERSION.to_owned(),
            event_id: Uuid::from_u128(2),
            ts: fixtures::now(),
            device_id: fixtures::device_id(),
            rate_snapshot: None,
            policy_id: "charge-when-cheap".to_owned(),
            preconditions_proven: vec![],
            action_taken: Action::NoAction,
            reasons: vec![],
        };
        assert!(event.explain().contains("took no action."));
        event.reasons = vec!["emergency stop is engaged".to_owned()];
        assert!(event
            .explain()
            .ends_with("because emergency stop is engaged."));
    }
}
