// SPDX-License-Identifier: MIT OR Apache-2.0
//! The adapter contract suite. Every adapter must pass it before it is
//! released. It checks the behaviour the orchestrator relies on, not the
//! hardware.

use chrono::{DateTime, Utc};
use uuid::Uuid;
use vpp_core::command::{Command, CommandStatus};
use vpp_core::decision::Action;
use vpp_core::units::Kw;

use crate::{DeviceAdapter, Health};

/// Builds a `SetChargeRate` command. The kW values passed here are always finite.
#[allow(clippy::expect_used)]
fn charge_command(device_id: Uuid, now: DateTime<Utc>, id: u128, kw: f64) -> Command {
    Command {
        schema_version: vpp_core::SCHEMA_VERSION.to_owned(),
        command_id: Uuid::from_u128(id),
        device_id,
        issued_at: now,
        action: Action::SetChargeRate {
            kw: Kw::new(kw).expect("contract test values are finite"),
        },
    }
}

fn require(failures: &mut Vec<String>, ok: bool, what: &str) {
    if !ok {
        failures.push(what.to_owned());
    }
}

/// Runs every check and returns all failures, so one run shows everything broken.
pub fn run(adapter: &mut dyn DeviceAdapter, now: DateTime<Utc>) -> Result<(), Vec<String>> {
    let mut failures = Vec::new();

    require(
        &mut failures,
        adapter.health() != Health::Down,
        "health must not report Down when idle",
    );
    require(
        &mut failures,
        !adapter.info().name.is_empty(),
        "info().name must not be empty",
    );

    // Polling reports the adapter's own device, with valid values.
    match adapter.poll_state(now) {
        Ok(state) => {
            require(
                &mut failures,
                state.device_id == adapter.device_id(),
                "poll_state device_id must match device_id()",
            );
            require(
                &mut failures,
                state.validate().is_ok(),
                "poll_state must return a valid DeviceState",
            );
        }
        Err(e) => failures.push(format!("poll_state failed on a healthy device: {e}")),
    }

    // A command applies once, and a repeat returns the same result.
    let device_id = adapter.device_id();
    let command = |id: u128, kw: f64| charge_command(device_id, now, id, kw);
    let first = adapter.set_command(&command(1, 1.0));
    let second = adapter.set_command(&command(1, 1.0));
    match (&first, &second) {
        (Ok(a), Ok(b)) => {
            require(
                &mut failures,
                a.command_id == Uuid::from_u128(1),
                "result must carry the command_id",
            );
            require(
                &mut failures,
                a == b,
                "resending a command_id must return the original result",
            );
        }
        _ => failures.push("set_command must succeed for a valid command".to_owned()),
    }

    // A command for another device is refused.
    let mut foreign = command(2, 1.0);
    foreign.device_id = Uuid::from_u128(0xdead_beef);
    require(
        &mut failures,
        adapter.set_command(&foreign).is_err(),
        "a command for another device must be refused",
    );

    // Limits are enforced by the adapter as well as the engine.
    if let Ok(state) = adapter.poll_state(now) {
        let over = command(3, state.max_charge_kw.get() + 100.0);
        if let Ok(result) = adapter.set_command(&over) {
            require(
                &mut failures,
                result.status == CommandStatus::Executed || result.status == CommandStatus::Failed,
                "an over-limit command must be executed (clamped) or failed, not left pending",
            );
        }
        if let Ok(after) = adapter.poll_state(now) {
            require(
                &mut failures,
                after.current_charge_kw.get() <= after.max_charge_kw.get() + 1e-9,
                "the adapter must never charge above max_charge_kw",
            );
        }
    }

    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use vpp_core::command::{Command, CommandResult};
    use vpp_core::device::DeviceState;
    use vpp_core::fixtures;

    use super::*;
    use crate::sim::SimBattery;
    use crate::{AdapterError, AdapterInfo};

    #[test]
    fn simulator_passes_the_contract() {
        let mut sim = SimBattery::new(fixtures::battery());
        run(&mut sim, fixtures::now()).expect("simulator meets the contract");
    }

    /// An adapter that re-applies every command: the contract must catch it.
    struct NonIdempotent {
        inner: SimBattery,
        count: u32,
    }

    impl DeviceAdapter for NonIdempotent {
        fn info(&self) -> AdapterInfo {
            self.inner.info()
        }
        fn device_id(&self) -> Uuid {
            self.inner.device_id()
        }
        fn health(&self) -> Health {
            self.inner.health()
        }
        fn poll_state(&mut self, now: DateTime<Utc>) -> Result<DeviceState, AdapterError> {
            self.inner.poll_state(now)
        }
        fn set_command(&mut self, command: &Command) -> Result<CommandResult, AdapterError> {
            self.count += 1;
            let mut result = self.inner.set_command(command)?;
            result.message = Some(format!("applied {} times", self.count));
            Ok(result)
        }
    }

    #[test]
    fn contract_catches_non_idempotent_commands() {
        let mut bad = NonIdempotent {
            inner: SimBattery::new(fixtures::battery()),
            count: 0,
        };
        let failures = run(&mut bad, fixtures::now()).expect_err("must fail");
        assert!(
            failures.iter().any(|f| f.contains("resending")),
            "{failures:?}"
        );
    }
}
