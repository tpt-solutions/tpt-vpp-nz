// SPDX-License-Identifier: MIT OR Apache-2.0
//! First-run setup: writes a starter configuration with a freshly generated API token.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;

/// Writes a starter config to `path` and returns nothing secret: the token is
/// only in the file. Refuses to overwrite an existing file.
pub fn write_initial_config(path: &Path) -> Result<(), String> {
    let token = generate_token()?;
    let text = starter_config(&token);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
    file.write_all(text.as_bytes())
        .map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// 32 random bytes, hex encoded.
pub fn generate_token() -> Result<String, String> {
    let mut bytes = [0u8; 32];
    getrandom::getrandom(&mut bytes).map_err(|e| format!("no secure random source: {e}"))?;
    Ok(bytes.iter().fold(String::with_capacity(64), |mut acc, b| {
        let _ = write!(acc, "{b:02x}");
        acc
    }))
}

pub fn starter_config(token: &str) -> String {
    format!(
        "# tpt-vpp configuration.\n\
         # This file holds the API token. Keep it private; anyone with the token\n\
         # can read data and stop or change the devices.\n\
         \n\
         [database]\n\
         backend = \"sqlite\"\n\
         sqlite_path = \"tpt-vpp.sqlite3\"\n\
         \n\
         [api]\n\
         # Loopback only. Change this deliberately if you need remote access.\n\
         listen = \"127.0.0.1:8740\"\n\
         token = \"{token}\"\n\
         \n\
         [prices]\n\
         max_rate_age_secs = 600\n\
         poll_interval_secs = 30\n"
    )
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use vpp_core::config::Config;

    use super::*;

    #[test]
    fn token_is_64_hex_characters_and_unique() {
        let a = generate_token().unwrap();
        let b = generate_token().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|c| c.is_ascii_hexdigit()));
        assert_ne!(a, b);
    }

    #[test]
    fn starter_config_parses_and_carries_the_token() {
        let config = Config::from_toml_str(&starter_config("abc123")).unwrap();
        assert!(config.validate().is_ok());
        assert_eq!(
            config.api.token.as_ref().map(|t| t.expose().as_str()),
            Some("abc123")
        );
    }

    #[test]
    fn refuses_to_overwrite() {
        let dir = std::env::temp_dir().join(format!("tpt-vpp-init-{}", uuid_like()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tpt-vpp.toml");
        write_initial_config(&path).unwrap();
        let first = std::fs::read_to_string(&path).unwrap();
        assert!(write_initial_config(&path).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), first);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn uuid_like() -> String {
        generate_token().unwrap()[..16].to_owned()
    }
}
