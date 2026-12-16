// SPDX-License-Identifier: MIT OR Apache-2.0
//! Configuration: a TOML file overridden by `TPT_VPP_*` environment variables.
//!
//! Secrets are wrapped in [`Secret`], whose `Debug` output is redacted, so
//! they do not leak into logs or panics.

use std::fmt;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::VppError;

/// A value that must not appear in logs. `Debug` prints `Secret(***)`.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct Secret<T>(T);

impl<T> Secret<T> {
    pub fn new(value: T) -> Self {
        Self(value)
    }

    /// Access the wrapped value. Call sites should be few and deliberate.
    pub fn expose(&self) -> &T {
        &self.0
    }
}

impl<T> fmt::Debug for Secret<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    #[default]
    Sqlite,
    Postgres,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DatabaseConfig {
    pub backend: Backend,
    pub sqlite_path: PathBuf,
    pub postgres_url: Option<Secret<String>>,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            backend: Backend::Sqlite,
            sqlite_path: PathBuf::from("tpt-vpp.sqlite3"),
            postgres_url: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ApiConfig {
    /// Loopback by default. Binding beyond loopback is an explicit choice.
    pub listen: String,
    pub unix_socket: Option<PathBuf>,
    /// Bearer token required on every API call except `/v1/health`.
    /// The server refuses to start without one (ADR-006).
    pub token: Option<Secret<String>>,
    /// Directory of static UI files served at `/`. Unset: no UI is served.
    pub ui_dir: Option<PathBuf>,
}

impl Default for ApiConfig {
    fn default() -> Self {
        Self {
            listen: "127.0.0.1:8740".to_owned(),
            unix_socket: None,
            token: None,
            ui_dir: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PriceConfig {
    /// Older rates are treated as unavailable (fail-safe).
    pub max_rate_age_secs: u64,
    pub poll_interval_secs: u64,
}

impl Default for PriceConfig {
    fn default() -> Self {
        Self {
            max_rate_age_secs: 600,
            poll_interval_secs: 30,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub database: DatabaseConfig,
    pub api: ApiConfig,
    pub prices: PriceConfig,
}

impl Config {
    /// Parses a TOML document. Unknown keys are rejected.
    pub fn from_toml_str(text: &str) -> Result<Self, VppError> {
        toml::from_str(text).map_err(|e| VppError::Config(e.to_string()))
    }

    /// Applies overrides from `get`, a lookup such as `std::env::var(name).ok()`.
    ///
    /// Recognised variables: `TPT_VPP_BACKEND`, `TPT_VPP_SQLITE_PATH`,
    /// `TPT_VPP_POSTGRES_URL`, `TPT_VPP_LISTEN`, `TPT_VPP_API_TOKEN`, `TPT_VPP_MAX_RATE_AGE_SECS`,
    /// `TPT_VPP_POLL_INTERVAL_SECS`.
    pub fn apply_overrides(
        &mut self,
        get: impl Fn(&str) -> Option<String>,
    ) -> Result<(), VppError> {
        if let Some(v) = get("TPT_VPP_BACKEND") {
            self.database.backend = match v.to_ascii_lowercase().as_str() {
                "sqlite" => Backend::Sqlite,
                "postgres" => Backend::Postgres,
                other => return Err(VppError::Config(format!("unknown backend '{other}'"))),
            };
        }
        if let Some(v) = get("TPT_VPP_SQLITE_PATH") {
            self.database.sqlite_path = PathBuf::from(v);
        }
        if let Some(v) = get("TPT_VPP_POSTGRES_URL") {
            self.database.postgres_url = Some(Secret::new(v));
        }
        if let Some(v) = get("TPT_VPP_LISTEN") {
            self.api.listen = v;
        }
        if let Some(v) = get("TPT_VPP_UI_DIR") {
            self.api.ui_dir = Some(PathBuf::from(v));
        }
        if let Some(v) = get("TPT_VPP_API_TOKEN") {
            self.api.token = Some(Secret::new(v));
        }
        if let Some(v) = get("TPT_VPP_MAX_RATE_AGE_SECS") {
            self.prices.max_rate_age_secs = parse_u64("TPT_VPP_MAX_RATE_AGE_SECS", &v)?;
        }
        if let Some(v) = get("TPT_VPP_POLL_INTERVAL_SECS") {
            self.prices.poll_interval_secs = parse_u64("TPT_VPP_POLL_INTERVAL_SECS", &v)?;
        }
        Ok(())
    }

    /// Checks cross-field rules.
    pub fn validate(&self) -> Result<(), VppError> {
        if self.api.listen.trim().is_empty() {
            return Err(VppError::Config("api.listen must not be empty".to_owned()));
        }
        if self.prices.max_rate_age_secs == 0 || self.prices.poll_interval_secs == 0 {
            return Err(VppError::Config(
                "price intervals must be greater than zero".to_owned(),
            ));
        }
        if self.database.backend == Backend::Postgres && self.database.postgres_url.is_none() {
            return Err(VppError::Config(
                "backend 'postgres' requires postgres_url".to_owned(),
            ));
        }
        Ok(())
    }

    /// Loads from an optional file, then applies `get` overrides, then validates.
    pub fn load(
        path: Option<&Path>,
        get: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, VppError> {
        let mut config = match path {
            Some(p) => {
                let text = std::fs::read_to_string(p)
                    .map_err(|e| VppError::Config(format!("cannot read {}: {e}", p.display())))?;
                Self::from_toml_str(&text)?
            }
            None => Self::default(),
        };
        config.apply_overrides(get)?;
        config.validate()?;
        Ok(config)
    }
}

fn parse_u64(name: &str, value: &str) -> Result<u64, VppError> {
    value
        .parse::<u64>()
        .map_err(|_| VppError::Config(format!("{name} must be a whole number, got '{value}'")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secret_debug_is_redacted() {
        let s = Secret::new("hunter2".to_owned());
        assert_eq!(format!("{s:?}"), "Secret(***)");
    }

    #[test]
    fn defaults_are_valid() {
        assert!(Config::default().validate().is_ok());
    }

    #[test]
    fn toml_rejects_unknown_keys() {
        assert!(Config::from_toml_str("[api]\nlisten = \"127.0.0.1:1\"\nbogus = 1\n").is_err());
    }

    #[test]
    fn env_overrides_file_values() {
        let mut c = Config::from_toml_str("[prices]\nmax_rate_age_secs = 300\n").expect("parse");
        c.apply_overrides(|k| (k == "TPT_VPP_MAX_RATE_AGE_SECS").then(|| "120".to_owned()))
            .expect("override");
        assert_eq!(c.prices.max_rate_age_secs, 120);
    }

    #[test]
    fn postgres_requires_url() {
        let mut c = Config::default();
        c.apply_overrides(|k| (k == "TPT_VPP_BACKEND").then(|| "postgres".to_owned()))
            .expect("override");
        assert!(c.validate().is_err());
        c.apply_overrides(|k| (k == "TPT_VPP_POSTGRES_URL").then(|| "postgres://x".to_owned()))
            .expect("override");
        assert!(c.validate().is_ok());
    }

    #[test]
    fn api_token_comes_from_env_and_is_redacted() {
        let mut c = Config::default();
        c.apply_overrides(|k| (k == "TPT_VPP_API_TOKEN").then(|| "s3cret".to_owned()))
            .expect("override");
        let token = c.api.token.clone().expect("token set");
        assert_eq!(token.expose(), "s3cret");
        assert!(!format!("{c:?}").contains("s3cret"));
    }

    #[test]
    fn bad_numbers_are_reported() {
        let mut c = Config::default();
        assert!(c
            .apply_overrides(|k| (k == "TPT_VPP_POLL_INTERVAL_SECS").then(|| "soon".to_owned()))
            .is_err());
    }
}
