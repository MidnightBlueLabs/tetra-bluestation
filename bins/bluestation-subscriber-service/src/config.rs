use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use tetra_core::AieAlg;
use tetra_core::ssiset::{SsiSet, deserialize_ssiset};
use tetra_netcom::client::config::{CfgNetcom, RemoteServers, deserialize_netcom_section, resolve_ca_cert_path, resolve_config_path};
use tetra_netcom::clients::AuthorizedClients;
use tetra_netcom::protocols::netcom::NetcomAuthorization;
use tetra_netcom::validate_tls_paths;

fn default_listen() -> String {
    "127.0.0.1:9003".to_string()
}

/// Base stations allowed to connect, from the authorized clients file.
pub type ClientsFile = AuthorizedClients<NetcomAuthorization>;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuthConfig {
    /// Listen address (host:port) for incoming base-station connections.
    #[serde(default = "default_listen")]
    pub listen: String,

    /// SQLite database path, relative to this configuration file. Created when missing.
    pub database: String,

    /// PEM-encoded server certificate chain. Requires `key`.
    pub cert: Option<String>,

    /// PEM-encoded private key. Requires `cert`.
    pub key: Option<String>,

    /// Authorized clients file: the nodes that may connect, with their credentials and
    /// authorizations (e.g. `authorizations = ["MsAuthQuery"]`). Requests requiring any
    /// other authorization are refused. `CckQuery` hands out key material, so grant it only
    /// to nodes that need it.
    pub authorized_clients_file: Option<String>,

    /// Development only: accept any peer without credentials, granting it every
    /// authorization. Excludes `authorized_clients_file`.
    #[serde(default)]
    pub allow_anonymous: bool,

    /// File with further `[[netcom]]` endpoints, relative to this configuration file.
    pub remote_servers_file: Option<String>,

    /// Set to true to never send authentication keys K or near-equivalent KS, KS', RS to a base station
    #[serde(default)]
    pub never_send_keys: bool,

    /// Air interface encryption algorithms talkgroups may require, e.g. `["TEA1", "TEA3"]`.
    /// Empty (the default): encryption is disabled, so no talkgroup may require air interface or
    /// end-to-end encryption.
    #[serde(default, deserialize_with = "deserialize_aie_algs")]
    pub aie_enabled_algs: Vec<AieAlg>,

    /// Initial settings of a new database
    #[serde(default)]
    pub bootstrap: Bootstrap,

    /// Netcom endpoints this service connects to, such as a control service collecting
    /// telemetry. Same format as a base station's `[[netcom]]` entries.
    #[serde(default, deserialize_with = "deserialize_netcom_section")]
    pub netcom: Vec<CfgNetcom>,
}

/// The `[bootstrap]` section: settings of the database the service creates when it has none.
/// Ignored once the database exists.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bootstrap {
    /// Groups radios without an MS record may use, None to refuse such radios
    #[serde(default, deserialize_with = "deserialize_optional_ssiset")]
    pub unknown_ms_groups: Option<SsiSet>,
    /// Settings of GSSIs without a talkgroup profile, None to make such GSSIs unusable
    pub default_tg_profile: Option<BootstrapTgProfile>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BootstrapTgProfile {
    pub label: String,
    /// Air interface encryption algorithm, e.g. `aie_alg = "Tea2"`; omit for clear groups
    #[serde(default)]
    pub aie_alg: Option<AieAlg>,
    /// Calls must be end-to-end encrypted; by default they must be clear end-to-end
    #[serde(default)]
    pub etee: bool,
}

/// Algorithm names as in a base station config: "TEA1", "TEA2" or "TEA3"
fn deserialize_aie_algs<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<AieAlg>, D::Error> {
    let mut algs = Vec::new();
    for name in Vec::<String>::deserialize(d)? {
        let alg = match name.trim().to_ascii_uppercase().as_str() {
            "TEA1" => AieAlg::Tea1,
            "TEA2" => AieAlg::Tea2,
            "TEA3" => AieAlg::Tea3,
            _ => {
                return Err(serde::de::Error::custom(format!(
                    "unknown algorithm '{name}', expected TEA1, TEA2 or TEA3"
                )));
            }
        };
        if !algs.contains(&alg) {
            algs.push(alg);
        }
    }
    Ok(algs)
}

fn deserialize_optional_ssiset<'de, D: Deserializer<'de>>(d: D) -> Result<Option<SsiSet>, D::Error> {
    deserialize_ssiset(d).map(Some)
}

fn read_toml<T: DeserializeOwned>(path: &str) -> Result<T, ConfigError> {
    let text = std::fs::read_to_string(path).map_err(|e| ConfigError::Read(format!("cannot read '{path}': {e}")))?;
    toml::from_str(&text).map_err(|e| ConfigError::Parse(format!("cannot parse '{path}': {e}")))
}

#[derive(Debug)]
pub enum ConfigError {
    Read(String),
    Parse(String),
    Invalid(String),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Read(e) => write!(f, "{e}"),
            ConfigError::Parse(e) => write!(f, "{e}"),
            ConfigError::Invalid(e) => write!(f, "{e}"),
        }
    }
}

impl AuthConfig {
    pub fn load(path: &str) -> Result<Self, ConfigError> {
        let mut cfg: AuthConfig = read_toml(path)?;
        cfg.validate()?;
        for file in [
            Some(&mut cfg.database),
            cfg.cert.as_mut(),
            cfg.key.as_mut(),
            cfg.authorized_clients_file.as_mut(),
            cfg.remote_servers_file.as_mut(),
        ]
        .into_iter()
        .flatten()
        {
            resolve_config_path(file, Path::new(path));
        }
        for endpoint in &mut cfg.netcom {
            resolve_ca_cert_path(&mut endpoint.ca_cert, Path::new(path));
        }
        if let Some(file) = &cfg.remote_servers_file {
            RemoteServers::append_netcom(file, &mut cfg.netcom).map_err(ConfigError::Invalid)?;
        }
        Ok(cfg)
    }

    fn validate(&self) -> Result<(), ConfigError> {
        if self.database.trim().is_empty() {
            return Err(ConfigError::Invalid("'database' must name a database file".into()));
        }
        if let Some(profile) = &self.bootstrap.default_tg_profile {
            if let Some(alg) = profile.aie_alg.filter(|alg| !self.aie_enabled_algs.contains(alg)) {
                return Err(ConfigError::Invalid(format!(
                    "bootstrap.default_tg_profile: air interface encryption algorithm {alg:?} is not in aie_enabled_algs"
                )));
            }
            if profile.etee && self.aie_enabled_algs.is_empty() {
                return Err(ConfigError::Invalid(
                    "bootstrap.default_tg_profile: etee needs encryption enabled (aie_enabled_algs)".into(),
                ));
            }
        }
        match (&self.authorized_clients_file, self.allow_anonymous) {
            (Some(_), true) => {
                return Err(ConfigError::Invalid(
                    "'authorized_clients_file' and 'allow_anonymous' are mutually exclusive".into(),
                ));
            }
            (None, false) => {
                return Err(ConfigError::Invalid(
                    "set 'authorized_clients_file', or 'allow_anonymous = true' for development".into(),
                ));
            }
            _ => {}
        }
        validate_tls_paths(self.cert.as_deref(), self.key.as_deref()).map_err(ConfigError::Invalid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_paths_resolve_from_the_main_config_directory() {
        let directory = std::env::temp_dir().join(format!(
            "subscriber-config-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&directory).unwrap();
        let config = directory.join("service.toml");
        std::fs::create_dir(directory.join("links")).unwrap();
        std::fs::write(
            directory.join("links/servers.toml"),
            "[[netcom]]\nhost = 'ctl01'\nport = 9002\nuse_tls = true\nca_cert = 'ca.pem'\n",
        )
        .unwrap();
        std::fs::write(
            &config,
            "database = 'subscribers.sqlite'\n\
             cert = 'server.pem'\nkey = 'server-key.pem'\nauthorized_clients_file = 'clients.toml'\n\
             remote_servers_file = 'links/servers.toml'\n\
             [[netcom]]\nhost = 'localhost'\nport = 9002\nuse_tls = true\nca_cert = 'ca-cert.pem'\n",
        )
        .unwrap();
        let cfg = AuthConfig::load(config.to_str().unwrap()).unwrap();
        std::fs::write(directory.join("links/servers.toml"), "[brew]\nhost = 'h'\n").unwrap();
        assert!(AuthConfig::load(config.to_str().unwrap()).is_err(), "no Brew client");
        std::fs::remove_dir_all(&directory).unwrap();
        assert_eq!(cfg.netcom[1].host, "ctl01");
        for (actual, name) in [
            (cfg.database.as_str(), "subscribers.sqlite"),
            (cfg.cert.as_deref().unwrap(), "server.pem"),
            (cfg.key.as_deref().unwrap(), "server-key.pem"),
            (cfg.authorized_clients_file.as_deref().unwrap(), "clients.toml"),
            (cfg.netcom[0].ca_cert.as_deref().unwrap(), "ca-cert.pem"),
            (cfg.netcom[1].ca_cert.as_deref().unwrap(), "links/ca.pem"),
        ] {
            assert_eq!(Path::new(actual), directory.join(name));
        }
    }

    /// Parse a config without credentials checking, plus `s`.
    fn parse(s: &str) -> Result<AuthConfig, ConfigError> {
        parse_raw(&format!("allow_anonymous = true\n{s}"))
    }

    fn parse_raw(s: &str) -> Result<AuthConfig, ConfigError> {
        let text = format!("database = 'subscribers.sqlite'\n{s}");
        let cfg: AuthConfig = toml::from_str(&text).map_err(|e| ConfigError::Parse(e.to_string()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    #[test]
    fn test_minimal_config_uses_defaults() {
        let cfg = parse("").unwrap();
        assert_eq!(cfg.listen, "127.0.0.1:9003");
        assert!(cfg.netcom.is_empty());
        assert!(cfg.bootstrap.unknown_ms_groups.is_none() && cfg.bootstrap.default_tg_profile.is_none());
        assert!(
            toml::from_str::<AuthConfig>("allow_anonymous = true").is_err(),
            "database is required"
        );
    }

    #[test]
    fn test_peer_admission_must_be_explicit() {
        assert!(matches!(parse_raw(""), Err(ConfigError::Invalid(_))));
        assert!(parse_raw("authorized_clients_file = 'c.toml'").is_ok());
        assert!(matches!(parse("authorized_clients_file = 'c.toml'"), Err(ConfigError::Invalid(_))));
        assert!(
            matches!(parse("authorizations = [\"MsAuthQuery\"]"), Err(ConfigError::Parse(_))),
            "now per client"
        );
    }

    #[test]
    fn test_example_files() {
        let text = include_str!("../../../example_configs/subscriber-service/subscriber-service.toml");
        let cfg: AuthConfig = toml::from_str(text).unwrap();
        cfg.validate().unwrap();
        let clients = ClientsFile::parse(include_str!("../../../example_configs/subscriber-service/authorized-clients.toml")).unwrap();
        assert!(
            !clients.clients[0]
                .authorizations
                .contains(&NetcomAuthorization::SubscriberProvisioningManage)
        );
    }

    #[test]
    fn test_bootstrap() {
        let cfg = parse(
            "aie_enabled_algs = ['TEA2']\n[bootstrap]\nunknown_ms_groups = [91, [100, 199]]\n\
             default_tg_profile = { label = 'Default', aie_alg = 'Tea2', etee = true }",
        )
        .unwrap();
        assert_eq!(cfg.bootstrap.unknown_ms_groups.unwrap().ranges(), &[(91, 91), (100, 199)]);
        let default = cfg.bootstrap.default_tg_profile.unwrap();
        assert_eq!(
            (default.label.as_str(), default.aie_alg, default.etee),
            ("Default", Some(AieAlg::Tea2), true)
        );

        let all = parse("[bootstrap]\nunknown_ms_groups = 'all'").unwrap();
        assert_eq!(all.bootstrap.unknown_ms_groups, Some(SsiSet::all()));
        assert!(matches!(
            parse("[bootstrap]\nunknown_ms_groups = [[20, 10]]"),
            Err(ConfigError::Parse(_))
        ));
        for disabled in [
            "aie_enabled_algs = ['TEA1']\n[bootstrap]\ndefault_tg_profile = { label = 'x', aie_alg = 'Tea2' }",
            "[bootstrap]\ndefault_tg_profile = { label = 'x', aie_alg = 'Tea1' }",
            "[bootstrap]\ndefault_tg_profile = { label = 'x', etee = true }",
        ] {
            assert!(matches!(parse(disabled), Err(ConfigError::Invalid(_))), "{disabled}");
        }
        assert!(matches!(parse("[bootstrap]\ntypo = 1"), Err(ConfigError::Parse(_))));
    }

    #[test]
    fn test_aie_enabled_algs() {
        assert!(parse("").unwrap().aie_enabled_algs.is_empty(), "encryption disabled by default");
        let cfg = parse("aie_enabled_algs = ['tea3', 'TEA1', 'TEA3']").unwrap();
        assert_eq!(cfg.aie_enabled_algs, vec![AieAlg::Tea3, AieAlg::Tea1]);
        assert!(matches!(parse("aie_enabled_algs = ['TEA4']"), Err(ConfigError::Parse(_))));
    }

    #[test]
    fn test_full_config() {
        let cfg = parse_raw(
            r#"
            listen = "127.0.0.1:9100"
            authorized_clients_file = "clients.toml"
            remote_servers_file = "servers.toml"
        "#,
        )
        .unwrap();
        assert_eq!(cfg.listen, "127.0.0.1:9100");
        assert_eq!(cfg.authorized_clients_file.as_deref(), Some("clients.toml"));
        assert_eq!(cfg.remote_servers_file.as_deref(), Some("servers.toml"));
    }

    #[test]
    fn test_typo_and_removed_settings_are_rejected() {
        assert!(matches!(parse("lissen = \"x\""), Err(ConfigError::Parse(_))));
        assert!(matches!(parse("allow_unknown = true"), Err(ConfigError::Parse(_))));
    }

    #[test]
    fn test_half_configured_tls_is_rejected() {
        assert!(matches!(parse("cert = \"c.pem\""), Err(ConfigError::Invalid(_))));
    }

    #[test]
    fn test_netcom_endpoints() {
        let cfg = parse(
            r#"
[[netcom]]
host = "127.0.0.1"
port = 9001
authorizations = ["Telemetry"]
"#,
        )
        .unwrap();
        assert_eq!(cfg.netcom.len(), 1);
        assert_eq!(cfg.netcom[0].port, 9001);
        assert!(cfg.netcom[0].authorizations.contains(&NetcomAuthorization::Telemetry));
        assert!(parse("").unwrap().netcom.is_empty());

        let duplicate = "[[netcom]]\nhost = \"h\"\nport = 1\n";
        assert!(parse(&format!("{duplicate}{duplicate}")).is_err());
        assert!(parse(&format!("{duplicate}typo = 1\n")).is_err());
    }
}
