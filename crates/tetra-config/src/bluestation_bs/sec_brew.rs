//! The `[brew]` section: the connection to a Brew backend (TetraPack or
//! `bluestation-network-core`). It may also come from a `remote_servers_file`.

use std::{collections::HashMap, time::Duration};

use serde::de::Error as _;
use serde::{Deserialize, Deserializer};
use tetra_core::secret::SecretString;
use toml::Value;

/// Brew protocol (TetraPack/BrandMeister) configuration
#[derive(Debug, Clone)]
pub struct CfgBrew {
    /// TetraPack server hostname or IP
    pub host: String,
    /// TetraPack server port
    pub port: u16,
    /// Use TLS (wss:// / https://)
    pub tls: bool,
    /// Optional path to a PEM-encoded CA certificate, relative to the config file (requires TLS).
    pub ca_cert: Option<String>,
    /// Optional username for HTTP auth
    pub username: Option<String>,
    /// Optional password for HTTP auth
    pub password: Option<SecretString>,
    /// Authenticate with HTTP Digest auth instead of HTTP Basic auth. Only for TetraPack;
    /// bluestation-network-core accepts only Basic auth.
    pub use_digest_auth: bool,
    /// Reconnection delay
    pub reconnect_delay: Duration,
    /// Extra initial jitter playout delay in frames (added on top of adaptive baseline)
    pub jitter_initial_latency_frames: u8,

    /// Set to true when SDS between local and Brew clients is enabled
    pub feature_sds_enabled: bool,
    /// If present, restrict Brew call to these remote SSIs
    pub whitelisted_ssis: Option<Vec<u32>>,
}

impl CfgBrew {
    /// Whether the configured host is TetraPack, allowing DNS case and a trailing root dot.
    pub fn is_tetrapack(&self) -> bool {
        self.host
            .strip_suffix('.')
            .unwrap_or(&self.host)
            .eq_ignore_ascii_case("core.tetrapack.online")
    }
}

#[derive(Default, Deserialize)]
pub struct CfgBrewDto {
    /// TetraPack server hostname or IP
    pub host: String,
    /// TetraPack server port
    #[serde(default = "default_brew_port")]
    pub port: u16,
    /// Use TLS (wss:// / https://)
    pub tls: bool,
    /// Optional path to a PEM-encoded CA certificate, relative to the config file (requires TLS).
    pub ca_cert: Option<String>,
    /// Username for HTTP auth
    #[serde(deserialize_with = "deserialize_username")]
    pub username: String,
    /// Password for HTTP auth
    pub password: String,
    /// Authenticate with HTTP Digest auth instead of HTTP Basic auth. Only for TetraPack;
    /// bluestation-network-core accepts only Basic auth.
    #[serde(default)]
    pub use_digest_auth: bool,
    /// Reconnection delay in seconds
    #[serde(default = "default_brew_reconnect_delay")]
    pub reconnect_delay_secs: u64,
    /// Extra initial jitter playout delay in frames (added on top of adaptive baseline)
    #[serde(default)]
    pub jitter_initial_latency_frames: u8,

    /// If present, restrict Brew call to these remote SSIs
    pub whitelisted_ssis: Option<Vec<u32>>,

    /// Set to true when SDS between local and Brew clients is enabled
    #[serde(default = "default_brew_feature_sds_enabled")]
    pub feature_sds_enabled: bool,

    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

fn deserialize_username<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let username = String::deserialize(d)?;
    // HTTP Basic auth separates username and password with the first ':' (RFC 7617)
    if username.is_empty() || username.contains(':') {
        return Err(D::Error::custom("brew username must be non-empty and must not contain ':'"));
    }
    Ok(username)
}

fn default_brew_port() -> u16 {
    443
}

fn default_brew_reconnect_delay() -> u64 {
    15
}

fn default_brew_feature_sds_enabled() -> bool {
    true
}

/// Convert a CfgBrewDto (from TOML) into a CfgBrew (used in the stack config)
pub fn apply_brew_patch(src: CfgBrewDto) -> CfgBrew {
    CfgBrew {
        host: src.host,
        port: src.port,
        tls: src.tls,
        ca_cert: src.ca_cert,
        username: Some(src.username),
        password: Some(SecretString::from(src.password)),
        use_digest_auth: src.use_digest_auth,
        reconnect_delay: Duration::from_secs(src.reconnect_delay_secs),
        jitter_initial_latency_frames: src.jitter_initial_latency_frames,
        feature_sds_enabled: src.feature_sds_enabled,
        whitelisted_ssis: src.whitelisted_ssis,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(username: &str) -> Result<CfgBrewDto, toml::de::Error> {
        toml::from_str(&format!("host = \"h\"\ntls = false\nusername = {username}\npassword = \"p\""))
    }

    #[test]
    fn test_username_must_be_a_string() {
        assert_eq!(apply_brew_patch(parse("\"site-a\"").unwrap()).username.as_deref(), Some("site-a"));
        assert!(parse("123456700").is_err());
        assert!(parse("\"\"").is_err());
        assert!(parse("\"a:b\"").is_err());
    }
    #[test]
    fn custom_ca_is_preserved() {
        let dto: CfgBrewDto =
            toml::from_str("host = 'h'\ntls = true\nca_cert = './ca-cert.pem'\nusername = 'bs01'\npassword = 'p'").unwrap();
        assert_eq!(apply_brew_patch(dto).ca_cert.as_deref(), Some("./ca-cert.pem"));
    }
}
