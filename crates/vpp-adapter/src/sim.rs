// SPDX-License-Identifier: MIT OR Apache-2.0
//! A simulated battery for development and CI. It integrates charge rate into
//! state of charge between polls, and clamps commands to the device limits.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use uuid::Uuid;
use vpp_core::command::{Command, CommandResult, CommandStatus};
use vpp_core::decision::Action;
use vpp_core::device::{DeviceState, Vendor};
use vpp_core::units::{Kw, SocPercent};

use crate::{AdapterError, AdapterInfo, DeviceAdapter, Health};

#[derive(Debug)]
pub struct SimBattery {
    info: AdapterInfo,
    state: DeviceState,
    last_poll: Option<DateTime<Utc>>,
    results: HashMap<Uuid, CommandResult>,
    /// Number of upcoming polls that will fail. For failure-path tests.
    pub fail_polls: u32,
    /// Number of upcoming commands that will fail with an unreachable error.
    pub fail_commands: u32,
}

impl SimBattery {
    pub fn new(state: DeviceState) -> Self {
        Self {
            info: AdapterInfo {
                vendor: Vendor::HomeBattery,
                name: "simulated battery".to_owned(),
                protocol_version: vpp_core::SCHEMA_VERSION.to_owned(),
            },
            state,
            last_poll: None,
            results: HashMap::new(),
            fail_polls: 0,
            fail_commands: 0,
        }
    }

    /// Integrates the current charge rate since the previous poll.
    fn advance(&mut self, now: DateTime<Utc>) {
        if let Some(last) = self.last_poll {
            let hours = (now - last).num_milliseconds() as f64 / 3_600_000.0;
            let capacity = self.state.max_capacity_kwh.get();
            if hours > 0.0 && capacity > 0.0 {
                let soc = self.state.soc_percent.get()
                    + self.state.current_charge_kw.get() * hours / capacity * 100.0;
                if let Ok(soc) = SocPercent::new(soc.clamp(0.0, 100.0)) {
                    self.state.soc_percent = soc;
                }
            }
        }
        self.last_poll = Some(now);
    }
}

impl DeviceAdapter for SimBattery {
    fn info(&self) -> AdapterInfo {
        self.info.clone()
    }

    fn device_id(&self) -> Uuid {
        self.state.device_id
    }

    fn health(&self) -> Health {
        Health::Ok
    }

    fn poll_state(&mut self, now: DateTime<Utc>) -> Result<DeviceState, AdapterError> {
        if self.fail_polls > 0 {
            self.fail_polls -= 1;
            return Err(AdapterError::Unreachable(
                "simulated poll failure".to_owned(),
            ));
        }
        self.advance(now);
        self.state.observed_at = now;
        Ok(self.state.clone())
    }

    fn set_command(&mut self, command: &Command) -> Result<CommandResult, AdapterError> {
        if let Some(previous) = self.results.get(&command.command_id) {
            return Ok(previous.clone());
        }
        if command.device_id != self.state.device_id {
            return Err(AdapterError::Protocol(format!(
                "command is for device {}, not {}",
                command.device_id, self.state.device_id
            )));
        }
        if self.fail_commands > 0 {
            self.fail_commands -= 1;
            return Err(AdapterError::Unreachable(
                "simulated command failure".to_owned(),
            ));
        }

        let (status, message) = if !self.state.controllable {
            (
                CommandStatus::Failed,
                Some("device is not controllable".to_owned()),
            )
        } else {
            let requested = match command.action {
                Action::NoAction => 0.0,
                Action::SetChargeRate { kw } => kw.get(),
            };
            let limited = requested.clamp(
                -self.state.max_discharge_kw.get(),
                self.state.max_charge_kw.get(),
            );
            // Lossy comparison is fine: only "was it changed" matters here.
            let note = ((limited - requested).abs() > 1e-12)
                .then(|| "clamped to device limits".to_owned());
            if let Ok(kw) = Kw::new(limited) {
                self.state.current_charge_kw = kw;
            }
            (CommandStatus::Executed, note)
        };

        let result = CommandResult {
            schema_version: vpp_core::SCHEMA_VERSION.to_owned(),
            command_id: command.command_id,
            status,
            message,
            completed_at: Some(self.last_poll.unwrap_or(command.issued_at)),
        };
        self.results.insert(command.command_id, result.clone());
        Ok(result)
    }
}
