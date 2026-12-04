use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use tetra_netcom::client::config::{CfgNetcom, RemoteServers, deserialize_netcom_section, resolve_ca_cert_path, resolve_config_path};
use tetra_netcom::clients::AuthorizedClients;
use tetra_netcom::protocols::netcom::node::NodeType;
use tetra_netcom::validate_tls_paths;

fn default_listen() -> String {
    "127.0.0.1:9005".to_string()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoreConfig {
    /// Listen address (host:port) for incoming base-station Brew connections.
    #[serde(default = "default_listen")]
    pub listen: String,

    /// Authorized clients file: the base stations that may connect, relative to this configuration file.
    pub authorized_clients_file: String,

    /// File with further `[[netcom]]` endpoints, relative to this configuration file.
    pub remote_servers_file: Option<String>,

    /// PEM-encoded server certificate chain. Requires `key`.
    pub cert: Option<String>,

    /// PEM-encoded private key. Requires `cert`.
    pub key: Option<String>,

    #[serde(default)]
    pub timers: TimerConfig,

    /// Netcom endpoints this core connects to, such as a control service collecting
    /// telemetry. Same format as a base station's `[[netcom]]` entries.
    #[serde(default, deserialize_with = "deserialize_netcom_section")]
    pub netcom: Vec<CfgNetcom>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct TimerConfig {
    /// Drop a base station that sends nothing, not even a heartbeat, for this long.
    pub idle_timeout_secs: u64,
    /// End a group transmission when its talker sends nothing for this long.
    pub group_tx_timeout_secs: u64,
    /// Release an individual call that is not through-connected within this time.
    pub setup_timeout_secs: u64,
    /// Fail an SDS whose payload (after its SHORT_TRANSFER header) or delivery report does not
    /// arrive within this time; the sender gets a "delivery failed" report.
    pub sds_timeout_secs: u64,
}

impl Default for TimerConfig {
    fn default() -> Self {
        Self {
            idle_timeout_secs: 45,
            group_tx_timeout_secs: 10,
            setup_timeout_secs: 60,
            sds_timeout_secs: 30,
        }
    }
}

/// Timers as used by the core.
#[derive(Debug, Clone, Copy)]
pub struct Timers {
    pub group_tx_timeout: Duration,
    pub setup_timeout: Duration,
    pub sds_timeout: Duration,
}

impl From<TimerConfig> for Timers {
    fn from(t: TimerConfig) -> Self {
        Self {
            group_tx_timeout: Duration::from_secs(t.group_tx_timeout_secs),
            setup_timeout: Duration::from_secs(t.setup_timeout_secs),
            sds_timeout: Duration::from_secs(t.sds_timeout_secs),
        }
    }
}

/// What a connecting base station is allowed to use the core for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
pub enum ClientAuthorization {
    /// Originate and receive group calls
    GroupCall,
    /// Originate and receive individual calls
    IndividualCall,
    /// Send and receive SDS
    Sds,
}

/// Base stations allowed to connect, from the authorized clients file.
pub type ClientDatabase = AuthorizedClients<ClientAuthorization>;

/// Load the authorized clients file. Only base stations connect to the core.
pub fn load_clients(path: &str) -> Result<ClientDatabase, ConfigError> {
    let db = ClientDatabase::load(path).map_err(ConfigError::Parse)?;
    check_clients(&db).map_err(|e| ConfigError::Invalid(format!("'{path}': {e}")))?;
    Ok(db)
}

fn check_clients(db: &ClientDatabase) -> Result<(), String> {
    match db.clients.iter().find(|c| c.node_type != NodeType::BaseStation) {
        Some(c) => Err(format!("client '{}': only base stations connect to the network core", c.username)),
        None => Ok(()),
    }
}

/// Profiles by username.
pub fn into_profiles(db: ClientDatabase) -> HashMap<String, Arc<ClientProfile>> {
    db.clients
        .into_iter()
        .map(|c| {
            let profile = ClientProfile {
                name: c.label().to_string(),
                username: c.username.clone(),
                authorizations: c.authorizations.into_iter().collect(),
            };
            (c.username, Arc::new(profile))
        })
        .collect()
}

/// What the core knows about an authenticated base station.
#[derive(Debug)]
pub struct ClientProfile {
    pub username: String,
    pub name: String,
    pub authorizations: HashSet<ClientAuthorization>,
}

impl ClientProfile {
    pub fn may(&self, authorization: ClientAuthorization) -> bool {
        self.authorizations.contains(&authorization)
    }

    /// Profile with every authorization, for tests.
    #[cfg(test)]
    pub fn unrestricted(name: &str) -> Arc<Self> {
        Arc::new(Self {
            username: name.to_string(),
            name: name.to_string(),
            authorizations: [
                ClientAuthorization::GroupCall,
                ClientAuthorization::IndividualCall,
                ClientAuthorization::Sds,
            ]
            .into(),
        })
    }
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
            ConfigError::Read(m) | ConfigError::Parse(m) => write!(f, "{m}"),
            ConfigError::Invalid(m) => write!(f, "invalid configuration: {m}"),
        }
    }
}

impl CoreConfig {
    pub fn load(path: &str) -> Result<Self, ConfigError> {
        let mut cfg: Self = read_toml(path)?;
        resolve_config_path(&mut cfg.authorized_clients_file, Path::new(path));
        for file in [&mut cfg.cert, &mut cfg.key, &mut cfg.remote_servers_file].into_iter().flatten() {
            resolve_config_path(file, Path::new(path));
        }
        for endpoint in &mut cfg.netcom {
            resolve_ca_cert_path(&mut endpoint.ca_cert, Path::new(path));
        }
        if let Some(file) = &cfg.remote_servers_file {
            RemoteServers::append_netcom(file, &mut cfg.netcom).map_err(ConfigError::Invalid)?;
        }
        cfg.validate().map_err(ConfigError::Invalid)?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<(), String> {
        validate_tls_paths(self.cert.as_deref(), self.key.as_deref())?;
        let t = &self.timers;
        if [
            t.idle_timeout_secs,
            t.group_tx_timeout_secs,
            t.setup_timeout_secs,
            t.sds_timeout_secs,
        ]
        .contains(&0)
        {
            return Err("timers must be at least 1 second".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetra_netcom::verify_password;

    fn parse(s: &str) -> Result<CoreConfig, ConfigError> {
        let text = format!("authorized_clients_file = 'authorized-clients.toml'\n{s}");
        let cfg: CoreConfig = toml::from_str(&text).map_err(|e| ConfigError::Parse(e.to_string()))?;
        cfg.validate().map_err(ConfigError::Invalid)?;
        Ok(cfg)
    }

    fn parse_db(s: &str) -> Result<ClientDatabase, ConfigError> {
        let db = ClientDatabase::parse(s).map_err(ConfigError::Parse)?;
        check_clients(&db).map_err(ConfigError::Invalid)?;
        Ok(db)
    }

    #[test]
    fn file_paths_resolve_from_the_config_directory() {
        let directory = std::env::temp_dir().join(format!("network-core-config-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(directory.join("links")).unwrap();
        let config = directory.join("service.toml");
        let absolute = directory.join("key.pem");
        std::fs::write(
            &config,
            format!(
                r#"authorized_clients_file = 'clients.toml'
remote_servers_file = 'links/servers.toml'
cert = 'server.pem'
key = '{absolute}'
[[netcom]]
host = 'localhost'
port = 9002
use_tls = true
ca_cert = 'ca.pem'
"#,
                absolute = absolute.display()
            ),
        )
        .unwrap();
        std::fs::write(directory.join("clients.toml"), "").unwrap();
        std::fs::write(
            directory.join("links/servers.toml"),
            "[[netcom]]\nhost = 'ctl01'\nport = 9002\nuse_tls = true\nca_cert = 'ca.pem'\n",
        )
        .unwrap();
        let cfg = CoreConfig::load(config.to_str().unwrap()).unwrap();
        assert_eq!(Path::new(&cfg.authorized_clients_file), directory.join("clients.toml"));
        load_clients(&cfg.authorized_clients_file).unwrap();
        assert_eq!(Path::new(cfg.netcom[0].ca_cert.as_deref().unwrap()), directory.join("ca.pem"));
        assert_eq!(cfg.netcom[1].host, "ctl01");
        assert_eq!(Path::new(cfg.netcom[1].ca_cert.as_deref().unwrap()), directory.join("links/ca.pem"));
        assert_eq!(Path::new(cfg.cert.as_deref().unwrap()), directory.join("server.pem"));
        assert_eq!(Path::new(cfg.key.as_deref().unwrap()), absolute);

        std::fs::write(directory.join("links/servers.toml"), "[brew]\nhost = 'h'\n").unwrap();
        assert!(CoreConfig::load(config.to_str().unwrap()).is_err(), "the core has no Brew client");
        std::fs::write(&config, "").unwrap();
        assert!(CoreConfig::load(config.to_str().unwrap()).is_err(), "the clients file is required");
        std::fs::remove_dir_all(directory).unwrap();
    }

    /// Argon2 hash of "secret-a", from the example client database.
    const HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$uCljnK/fHC0nxmUdE5eLjg$kC/fDCGWxrXthoCLRdqHNZShIw1uIbKAUaxfYKmeYcY";

    #[test]
    fn test_minimal_config_uses_defaults() {
        let cfg = parse("").unwrap();
        assert_eq!(cfg.listen, "127.0.0.1:9005");
        assert_eq!(cfg.timers.group_tx_timeout_secs, 10);
        assert!(cfg.netcom.is_empty());
        assert!(cfg.remote_servers_file.is_none());
    }

    #[test]
    fn test_netcom_endpoints() {
        let cfg = parse("[[netcom]]\nhost = \"127.0.0.1\"\nport = 9001\nauthorizations = [\"Telemetry\"]\n").unwrap();
        assert_eq!(cfg.netcom.len(), 1);
        assert_eq!(cfg.netcom[0].port, 9001);
        assert!(matches!(
            parse("[[netcom]]\nlabel = \"dashboard\"\nhost = \"h\"\nport = 1\n"),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn test_invalid_config_is_rejected() {
        assert!(matches!(parse("cert = \"a.pem\""), Err(ConfigError::Invalid(_))));
        assert!(matches!(parse("[timers]\nsetup_timeout_secs = 0"), Err(ConfigError::Invalid(_))));
        assert!(matches!(parse("lisen = \"x\""), Err(ConfigError::Parse(_))));
    }

    fn client(node_type: &str, authorizations: &str) -> String {
        format!(
            "[[client]]\nusername = \"site-a\"\npassword_hash = \"{HASH}\"\nlabel = \"Site A\"\n\
             node_type = \"{node_type}\"\nauthorizations = {authorizations}"
        )
    }

    #[test]
    fn test_client_profile() {
        let db = parse_db(&client("BaseStation", "[\"Sds\"]")).unwrap();
        let p = &into_profiles(db)["site-a"];
        assert_eq!(p.name, "Site A");
        assert!(p.may(ClientAuthorization::Sds) && !p.may(ClientAuthorization::GroupCall));
    }

    #[test]
    fn test_example_files() {
        let cfg: CoreConfig = toml::from_str(include_str!("../../../example_configs/network-core/network-core.toml")).unwrap();
        cfg.validate().unwrap();
        let db = parse_db(include_str!("../../../example_configs/network-core/authorized-clients.toml")).unwrap();
        // The documented example passwords match the example hashes
        let creds = db.credentials();
        assert!(verify_password("secret-a", &creds["1000001"]));
        assert!(verify_password("secret-b", &creds["1000002"]));
        assert!(!verify_password("secret-b", &creds["1000001"]));
        let profiles = into_profiles(db);
        assert!(!profiles["1000002"].may(ClientAuthorization::IndividualCall));
    }

    #[test]
    fn test_invalid_clients_are_rejected() {
        assert!(matches!(
            parse_db(&client("BaseStation", "[\"Telemetry\"]")),
            Err(ConfigError::Parse(_))
        ));
        assert!(matches!(
            parse_db(&client("BaseStation", "[]\nissis = \"all\"")),
            Err(ConfigError::Parse(_))
        ));
        assert!(matches!(parse_db(&client("SubscriberService", "[]")), Err(ConfigError::Invalid(_))));
    }
}
