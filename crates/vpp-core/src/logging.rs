// SPDX-License-Identifier: MIT OR Apache-2.0
//! Structured logging setup shared by all binaries.
//!
//! Filter with `TPT_VPP_LOG` using the usual `tracing` directive syntax
//! (default `info`). Set `TPT_VPP_LOG_JSON=1` for JSON lines.

use tracing_subscriber::EnvFilter;

use crate::error::VppError;

/// Installs the global subscriber. Call once, early in `main`.
pub fn init() -> Result<(), VppError> {
    let filter = EnvFilter::try_from_env("TPT_VPP_LOG").unwrap_or_else(|_| EnvFilter::new("info"));
    let json = std::env::var("TPT_VPP_LOG_JSON").is_ok_and(|v| v == "1");
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    let result = if json {
        builder.json().try_init()
    } else {
        builder.try_init()
    };
    result.map_err(|e| VppError::Config(format!("logging already initialised: {e}")))
}
