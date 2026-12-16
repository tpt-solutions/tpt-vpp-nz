// SPDX-License-Identifier: MIT OR Apache-2.0
use thiserror::Error;

/// Errors produced by validation and configuration in the core crate.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum VppError {
    /// A numeric unit was outside its valid domain (e.g. SoC above 100 %).
    #[error("{unit} value {value} is out of range")]
    OutOfRange { unit: &'static str, value: f64 },

    /// A structured value failed a validation rule.
    #[error("invalid {field}: {reason}")]
    Invalid { field: &'static str, reason: String },

    /// Configuration could not be parsed or is inconsistent.
    #[error("configuration error: {0}")]
    Config(String),
}
