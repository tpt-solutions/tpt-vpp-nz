// SPDX-License-Identifier: MIT OR Apache-2.0
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use crate::error::VppError;
use crate::units::{CentsPerKwh, Icp};

/// Price components that make up a [`FullyLoadedRate`], all in ¢/kWh.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct RateComponents {
    pub wholesale_cents: CentsPerKwh,
    pub lines_variable: CentsPerKwh,
    /// Fixed network charge amortised to a per-kWh figure for the decision window.
    pub lines_fixed: CentsPerKwh,
    pub retailer_margin: CentsPerKwh,
}

/// The all-in price for one ICP at one instant.
///
/// `schemas/fully_loaded_rate.schema.json` is the wire contract for this type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FullyLoadedRate {
    pub schema_version: String,
    pub icp: Icp,
    pub timestamp: DateTime<Utc>,
    pub wholesale_cents: CentsPerKwh,
    pub lines_variable: CentsPerKwh,
    pub lines_fixed: CentsPerKwh,
    pub retailer_margin: CentsPerKwh,
    /// Sum of the four components.
    pub total_cents: CentsPerKwh,
    /// True when the price is a forecast. v1 decisions ignore forecasts.
    pub is_forecast: bool,
}

impl FullyLoadedRate {
    /// Builds a rate and computes `total_cents` from the components.
    pub fn assemble(
        icp: Icp,
        timestamp: DateTime<Utc>,
        components: RateComponents,
        is_forecast: bool,
    ) -> Result<Self, VppError> {
        let total = components.wholesale_cents.get()
            + components.lines_variable.get()
            + components.lines_fixed.get()
            + components.retailer_margin.get();
        Ok(Self {
            schema_version: crate::SCHEMA_VERSION.to_owned(),
            icp,
            timestamp,
            wholesale_cents: components.wholesale_cents,
            lines_variable: components.lines_variable,
            lines_fixed: components.lines_fixed,
            retailer_margin: components.retailer_margin,
            total_cents: CentsPerKwh::new(total)?,
            is_forecast,
        })
    }

    /// Checks schema version and that `total_cents` equals the sum of its parts.
    pub fn validate(&self) -> Result<(), VppError> {
        crate::check_schema_version(&self.schema_version)?;
        let sum = self.wholesale_cents.get()
            + self.lines_variable.get()
            + self.lines_fixed.get()
            + self.retailer_margin.get();
        if (sum - self.total_cents.get()).abs() > 1e-9 {
            return Err(VppError::Invalid {
                field: "total_cents",
                reason: format!(
                    "{} does not equal the sum of components {sum}",
                    self.total_cents
                ),
            });
        }
        Ok(())
    }

    /// True when the rate is not from the future and is no older than `max_age`.
    pub fn is_fresh(&self, now: DateTime<Utc>, max_age: Duration) -> bool {
        let age = now - self.timestamp;
        age >= Duration::zero() && age <= max_age
    }
}
