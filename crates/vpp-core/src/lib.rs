// SPDX-License-Identifier: MIT OR Apache-2.0
//! Core domain types for tpt-vpp: validated units, device state, prices,
//! policies, decisions, commands, audit events, NZ trading-period time
//! handling and configuration.
//!
//! Everything here is pure and deterministic. The only I/O is reading a
//! config file ([`config::Config::load`]) and installing the tracing
//! subscriber ([`logging::init`]).

pub mod audit;
pub mod clock;
pub mod command;
pub mod config;
pub mod decision;
pub mod device;
pub mod error;
#[cfg(any(test, feature = "test-fixtures"))]
pub mod fixtures;
pub mod logging;
pub mod policy;
pub mod rate;
#[cfg(test)]
mod schema_tests;
pub mod time;
pub mod units;
pub mod user;

pub use error::VppError;

/// Version of the JSON schemas in `schemas/`.
///
/// Compatibility rule: a reader accepts any document whose *major* version
/// equals its own. Minor versions only add optional fields; a major bump is
/// required for any removal, rename or semantic change.
pub const SCHEMA_VERSION: &str = "1.0.0";

/// Returns an error unless `found` has the same major version as [`SCHEMA_VERSION`].
pub fn check_schema_version(found: &str) -> Result<(), VppError> {
    let major = |v: &str| v.split('.').next().unwrap_or_default().to_owned();
    if major(found) == major(SCHEMA_VERSION) {
        Ok(())
    } else {
        Err(VppError::Invalid {
            field: "schema_version",
            reason: format!(
                "'{found}' is incompatible with supported major version of {SCHEMA_VERSION}"
            ),
        })
    }
}
