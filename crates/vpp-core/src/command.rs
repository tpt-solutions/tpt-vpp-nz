// SPDX-License-Identifier: MIT OR Apache-2.0
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::decision::Action;

/// A command dispatched from the orchestrator to an adapter.
///
/// `schemas/command.schema.json` is the wire contract for this type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Command {
    pub schema_version: String,
    pub command_id: Uuid,
    pub device_id: Uuid,
    pub issued_at: DateTime<Utc>,
    pub action: Action,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandStatus {
    Accepted,
    Executed,
    Failed,
    TimedOut,
}

/// An adapter's report on a command.
///
/// `schemas/command_result.schema.json` is the wire contract for this type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandResult {
    pub schema_version: String,
    pub command_id: Uuid,
    pub status: CommandStatus,
    pub message: Option<String>,
    pub completed_at: Option<DateTime<Utc>>,
}
