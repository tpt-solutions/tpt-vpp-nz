// SPDX-License-Identifier: MIT OR Apache-2.0
//! Validated newtypes. Construction is the only way to get a value, so an
//! out-of-domain number cannot reach the decision engine. Deserialisation
//! goes through the same checks.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::error::VppError;

macro_rules! unit {
    ($(#[$doc:meta])* $name:ident, $label:literal, $check:expr) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Serialize, Deserialize)]
        #[serde(try_from = "f64", into = "f64")]
        pub struct $name(f64);

        impl $name {
            /// Validates and wraps `value`.
            pub fn new(value: f64) -> Result<Self, VppError> {
                let ok: fn(f64) -> bool = $check;
                if ok(value) {
                    Ok(Self(value))
                } else {
                    Err(VppError::OutOfRange { unit: $label, value })
                }
            }

            /// The underlying number.
            pub const fn get(self) -> f64 {
                self.0
            }
        }

        impl TryFrom<f64> for $name {
            type Error = VppError;
            fn try_from(value: f64) -> Result<Self, VppError> {
                Self::new(value)
            }
        }

        impl From<$name> for f64 {
            fn from(value: $name) -> f64 {
                value.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{} {}", self.0, $label)
            }
        }
    };
}

unit!(
    /// Power in kilowatts. Signed: negative means discharging.
    Kw,
    "kW",
    |v| v.is_finite()
);

unit!(
    /// Energy in kilowatt-hours. Never negative.
    Kwh,
    "kWh",
    |v| v.is_finite() && v >= 0.0
);

unit!(
    /// Price in cents per kilowatt-hour. Finite; NZ spot prices can be negative.
    CentsPerKwh,
    "c/kWh",
    |v| v.is_finite()
);

unit!(
    /// State of charge as a percentage, 0.0 ..= 100.0.
    SocPercent,
    "%",
    |v| v.is_finite() && (0.0..=100.0).contains(&v)
);

/// An NZ Installation Control Point identifier.
///
/// Only the shape is checked here: 15 ASCII alphanumeric characters. The
/// official check-digit and registry rules are not yet confirmed; the
/// lines-company ICP lookup (Phase 2) must confirm them before this is
/// treated as authoritative.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Icp(String);

impl Icp {
    /// Validates the identifier shape.
    pub fn new(value: impl Into<String>) -> Result<Self, VppError> {
        let value = value.into();
        if value.len() == 15 && value.bytes().all(|b| b.is_ascii_alphanumeric()) {
            Ok(Self(value))
        } else {
            Err(VppError::Invalid {
                field: "icp",
                reason: "expected 15 ASCII alphanumeric characters".to_owned(),
            })
        }
    }

    /// The identifier as text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Icp {
    type Error = VppError;
    fn try_from(value: String) -> Result<Self, VppError> {
        Self::new(value)
    }
}

impl From<Icp> for String {
    fn from(icp: Icp) -> String {
        icp.0
    }
}

impl fmt::Display for Icp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soc_bounds_are_inclusive() {
        assert!(SocPercent::new(0.0).is_ok());
        assert!(SocPercent::new(100.0).is_ok());
        assert!(SocPercent::new(100.0001).is_err());
        assert!(SocPercent::new(-0.1).is_err());
        assert!(SocPercent::new(f64::NAN).is_err());
    }

    #[test]
    fn energy_must_be_non_negative_and_finite() {
        assert!(Kwh::new(0.0).is_ok());
        assert!(Kwh::new(-1.0).is_err());
        assert!(Kwh::new(f64::INFINITY).is_err());
    }

    #[test]
    fn power_is_signed_but_finite() {
        assert!(Kw::new(-5.0).is_ok());
        assert!(Kw::new(f64::NAN).is_err());
    }

    #[test]
    fn deserialisation_is_validated() {
        assert!(serde_json::from_str::<SocPercent>("101").is_err());
        assert_eq!(
            serde_json::from_str::<SocPercent>("42.5")
                .map(SocPercent::get)
                .ok(),
            Some(42.5)
        );
    }

    #[test]
    fn icp_shape_is_checked() {
        assert!(Icp::new("0000123456NNPA1").is_ok());
        assert!(Icp::new("short").is_err());
        assert!(Icp::new("0000123456NNPA-").is_err());
        assert!(serde_json::from_str::<Icp>("\"bad\"").is_err());
    }
}
