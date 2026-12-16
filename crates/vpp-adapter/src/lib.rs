// SPDX-License-Identifier: MIT OR Apache-2.0
//! The device adapter contract.
//!
//! Each adapter talks to one piece of hardware and normalises it into
//! [`DeviceState`]. It accepts [`Command`]s and reports [`CommandResult`]s.
//! The orchestrator depends only on [`DeviceAdapter`], so a hardware adapter
//! can run in-process, or as an isolated process speaking the JSON protocol
//! (ADR-002).
//!
//! Adapters must be idempotent on `command_id`: resending a command must not
//! apply it twice. The [`contract`] module checks this for every adapter.

pub mod contract;
pub mod sim;
pub mod supervisor;

use chrono::{DateTime, Utc};
use thiserror::Error;
use uuid::Uuid;
use vpp_core::command::{Command, CommandResult};
use vpp_core::device::{DeviceState, Vendor};

/// Static description of an adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdapterInfo {
    pub vendor: Vendor,
    pub name: String,
    /// Version of the adapter protocol, matching the schema version.
    pub protocol_version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Ok,
    Degraded,
    Down,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AdapterError {
    #[error("device unreachable: {0}")]
    Unreachable(String),

    #[error("protocol error: {0}")]
    Protocol(String),
}

/// What the orchestrator needs from any device adapter.
pub trait DeviceAdapter: Send {
    fn info(&self) -> AdapterInfo;
    fn device_id(&self) -> Uuid;
    fn health(&self) -> Health;

    /// Reads the current state. Errors are reported, never panicked on.
    fn poll_state(&mut self, now: DateTime<Utc>) -> Result<DeviceState, AdapterError>;

    /// Applies a command. Idempotent: a repeated `command_id` returns the
    /// original result and applies nothing new.
    fn set_command(&mut self, command: &Command) -> Result<CommandResult, AdapterError>;
}
