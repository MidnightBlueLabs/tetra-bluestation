//! Configuration of the control service: the main TOML file and the authorized clients file it refers to.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Deserializer};
use tetra_netcom::auth::validate_password_hash;
use tetra_netcom::client::config::resolve_config_path;
use tetra_netcom::clients::AuthorizedClients;
use tetra_netcom::protocols::netcom::NetcomAuthorization;
use tetra_netcom::protocols::netcom::node::NodeType;
use tetra_netcom::validate_tls_paths;

fn default_listen() -> String {
    "127.0.0.1:9002".to_string()
}

fn default_db_path() -> String {
    "./control.sqlite".to_string()
}

fn default_web_listen() -> String {
    "127.0.0.1:8443".to_string()
}

fn default_idle_timeout() -> u64 {
    1800
}

fn default_max_lifetime() -> u64 {
    43200
}

pub const DEFAULT_THEME: &str = "daylight";

fn default_theme() -> String {
    DEFAULT_THEME.to_string()
}

/// Theme names are folder names and appear in URLs: lowercase letters, digits and '-'.
pub fn is_valid_theme_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ControlConfig {
    /// Listen address (host:port) for incoming netcom node connections.
    #[serde(default = "default_listen")]
    pub listen: String,

    /// PEM-encoded server certificate chain for the netcom listener. Requires `key`.
    pub cert: Option<String>,

    /// PEM-encoded private key for the netcom listener. Requires `cert`.
    pub key: Option<String>,

    /// Authorized clients file declaring the nodes that may connect, with their credentials.
    pub authorized_clients_file: Option<String>,

    /// Development only: accept undeclared nodes without credentials. Excludes `authorized_clients_file`.
    #[serde(default)]
    pub allow_anonymous: bool,

    #[serde(default)]
    pub database: DatabaseConfig,

    /// Web dashboard; disabled when the section is absent, leaving the service headless.
    pub web: Option<WebConfig>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DatabaseConfig {
    /// Path of the SQLite database file, created if missing.
    #[serde(default = "default_db_path")]
    pub path: String,

    /// Do not store the periodic `SystemState` telemetry of nodes.
    #[serde(default)]
    pub dont_log_client_systemstate: bool,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            path: default_db_path(),
            dont_log_client_systemstate: false,
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebConfig {
    /// Listen address (host:port) of the dashboard. HTTPS when `cert` and `key` are set, plain HTTP otherwise.
    #[serde(default = "default_web_listen")]
    pub listen: String,

    /// PEM-encoded server certificate chain for HTTPS. Requires `key`.
    pub cert: Option<String>,

    /// PEM-encoded private key for HTTPS. Requires `cert`.
    pub key: Option<String>,

    /// Dashboard users as `username:<argon2 PHC hash>` lines, as printed by `infra_helper generate-credential`.
    #[serde(deserialize_with = "deserialize_web_users")]
    pub users: WebUsers,

    #[serde(default = "default_idle_timeout")]
    pub session_idle_timeout_secs: u64,

    #[serde(default = "default_max_lifetime")]
    pub session_max_lifetime_secs: u64,

    /// Dashboard theme, by name: a built-in theme, or a folder in `themes_dir`.
    #[serde(default = "default_theme")]
    pub theme: String,

    /// Folder of additional themes, one sub-folder per theme. A theme here overrides a built-in
    /// theme of the same name.
    pub themes_dir: Option<String>,
}

impl WebConfig {
    pub fn session_idle_timeout(&self) -> Duration {
        Duration::from_secs(self.session_idle_timeout_secs)
    }

    pub fn session_max_lifetime(&self) -> Duration {
        Duration::from_secs(self.session_max_lifetime_secs)
    }
}

/// Dashboard users: username → Argon2 PHC hash. Validated on parse.
#[derive(Clone, Default)]
pub struct WebUsers(pub BTreeMap<String, String>);

// Hand-written so password hashes never end up in logs.
impl std::fmt::Debug for WebUsers {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.0.keys()).finish()
    }
}

fn deserialize_web_users<'de, D: Deserializer<'de>>(d: D) -> Result<WebUsers, D::Error> {
    let lines = Vec::<String>::deserialize(d)?;
    parse_web_users(&lines).map_err(serde::de::Error::custom)
}

fn parse_web_users(lines: &[String]) -> Result<WebUsers, String> {
    let mut users = BTreeMap::new();
    for line in lines {
        let (username, hash) = line
            .split_once(':')
            .ok_or_else(|| "web user entries must be 'username:<argon2 hash>'".to_string())?;
        if username.is_empty() {
            return Err("web user name must not be empty".to_string());
        }
        validate_password_hash(hash).map_err(|e| format!("web user '{username}': {e}"))?;
        if users.insert(username.to_string(), hash.to_string()).is_some() {
            return Err(format!("duplicate web user '{username}'"));
        }
    }
    Ok(WebUsers(users))
}

impl ControlConfig {
    pub fn load(path: &str) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read '{path}': {e}"))?;
        let mut cfg = Self::parse(&text).map_err(|e| format!("cannot parse '{path}': {e}"))?;
        let web_files = cfg.web.as_mut().map(|web| [&mut web.cert, &mut web.key, &mut web.themes_dir]);
        for file in [&mut cfg.authorized_clients_file, &mut cfg.cert, &mut cfg.key]
            .into_iter()
            .chain(web_files.into_iter().flatten())
            .flatten()
        {
            resolve_config_path(file, Path::new(path));
        }
        resolve_config_path(&mut cfg.database.path, Path::new(path));
        Ok(cfg)
    }

    fn parse(text: &str) -> Result<Self, String> {
        let cfg: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        cfg.validate()?;
        Ok(cfg)
    }

    fn validate(&self) -> Result<(), String> {
        validate_tls_paths(self.cert.as_deref(), self.key.as_deref())?;
        match (&self.authorized_clients_file, self.allow_anonymous) {
            (Some(_), true) => {
                return Err("'authorized_clients_file' and 'allow_anonymous' are mutually exclusive".to_string());
            }
            (None, false) => {
                return Err("set 'authorized_clients_file', or 'allow_anonymous = true' for development".to_string());
            }
            _ => {}
        }
        if let Some(web) = &self.web {
            if !cfg!(feature = "web") {
                return Err("[web] is configured, but this build lacks the 'web' feature".to_string());
            }
            validate_tls_paths(web.cert.as_deref(), web.key.as_deref()).map_err(|e| format!("[web] {e}"))?;
            if web.users.0.is_empty() {
                return Err("[web] requires at least one entry in 'users'".to_string());
            }
            if web.session_idle_timeout_secs == 0 || web.session_max_lifetime_secs == 0 {
                return Err("[web] session timeouts must be at least 1 second".to_string());
            }
            if !is_valid_theme_name(&web.theme) {
                return Err(format!(
                    "[web] theme '{}' is not a valid theme name (lowercase letters, digits and '-')",
                    web.theme
                ));
            }
        }
        Ok(())
    }
}

/// Nodes allowed to connect, from the authorized clients file.
pub type ClientsFile = AuthorizedClients<NetcomAuthorization>;

/// Load the authorized clients file. The control service grants its peers no authorizations.
pub fn load_clients(path: &str) -> Result<ClientsFile, String> {
    let file = ClientsFile::load(path)?;
    check_clients(&file).map_err(|e| format!("cannot load '{path}': {e}"))?;
    Ok(file)
}

fn check_clients(file: &ClientsFile) -> Result<(), String> {
    for c in &file.clients {
        if c.node_type == NodeType::Control {
            return Err(format!(
                "client '{}': node_type Control cannot connect to a control service",
                c.username
            ));
        }
        if !c.authorizations.is_empty() {
            return Err(format!(
                "client '{}': the control service grants no authorizations; set authorizations = []",
                c.username
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_paths_resolve_from_the_config_directory() {
        let directory = std::env::temp_dir().join(format!("control-config-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        let config = directory.join("service.toml");
        let absolute = directory.join("key.pem");
        std::fs::write(
            &config,
            format!(
                r#"authorized_clients_file = 'clients.toml'
cert = 'server.pem'
key = '{absolute}'
[database]
path = 'control.sqlite'
[web]
cert = 'webserver-cert.pem'
key = 'webserver-key.pem'
themes_dir = 'themes'
users = ["admin:{HASH}"]
"#,
                absolute = absolute.display()
            ),
        )
        .unwrap();
        std::fs::write(directory.join("clients.toml"), "").unwrap();
        let cfg = ControlConfig::load(config.to_str().unwrap()).unwrap();
        assert_eq!(
            Path::new(cfg.authorized_clients_file.as_deref().unwrap()),
            directory.join("clients.toml")
        );
        load_clients(cfg.authorized_clients_file.as_deref().unwrap()).unwrap();
        assert_eq!(Path::new(&cfg.database.path), directory.join("control.sqlite"));
        assert_eq!(Path::new(cfg.cert.as_deref().unwrap()), directory.join("server.pem"));
        assert_eq!(Path::new(cfg.key.as_deref().unwrap()), absolute);
        let web = cfg.web.unwrap();
        assert_eq!(Path::new(web.cert.as_deref().unwrap()), directory.join("webserver-cert.pem"));
        assert_eq!(Path::new(web.key.as_deref().unwrap()), directory.join("webserver-key.pem"));
        assert_eq!(Path::new(web.themes_dir.as_deref().unwrap()), directory.join("themes"));
        std::fs::remove_dir_all(directory).unwrap();
    }

    const HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$uCljnK/fHC0nxmUdE5eLjg$kC/fDCGWxrXthoCLRdqHNZShIw1uIbKAUaxfYKmeYcY";

    #[test]
    fn test_node_admission_must_be_explicit() {
        assert!(ControlConfig::parse("").is_err(), "neither clients file nor allow_anonymous");
        assert!(ControlConfig::parse("authorized_clients_file = \"c.toml\"\nallow_anonymous = true").is_err());
        assert!(ControlConfig::parse("authorized_clients_file = \"c.toml\"").is_ok());
    }

    #[test]
    fn test_invalid_config_is_rejected() {
        assert!(
            ControlConfig::parse("allow_anonymous = true\ncert = \"c.pem\"").is_err(),
            "cert without key"
        );
        assert!(ControlConfig::parse("allow_anonymous = true\nbogus = 1").is_err(), "unknown field");
        assert!(ControlConfig::parse("allow_anonymous = true\n[database]\nbogus = 1").is_err());
    }

    #[test]
    fn test_database_flag() {
        let cfg = ControlConfig::parse("allow_anonymous = true\n[database]\ndont_log_client_systemstate = true").unwrap();
        assert!(cfg.database.dont_log_client_systemstate);
    }

    #[test]
    fn test_web_users() {
        let cfg = ControlConfig::parse(&format!("allow_anonymous = true\n[web]\nusers = [\"admin:{HASH}\"]")).unwrap();
        let web = cfg.web.unwrap();
        assert_eq!(web.listen, "127.0.0.1:8443");
        assert_eq!(web.users.0.get("admin").map(String::as_str), Some(HASH));
        assert!(!format!("{:?}", web.users).contains("argon2"), "hashes stay out of debug output");

        let bad = |users: &str| ControlConfig::parse(&format!("allow_anonymous = true\n[web]\nusers = {users}")).is_err();
        assert!(bad("[]"), "no anonymous dashboard");
        assert!(bad(&format!("[\":{HASH}\"]")), "empty username");
        assert!(bad("[\"admin:plaintext\"]"), "not a hash");
        assert!(bad("[\"admin\"]"), "no separator");
        assert!(bad(&format!("[\"admin:{HASH}\", \"admin:{HASH}\"]")), "duplicate");

        let tls = |fields: &str| ControlConfig::parse(&format!("allow_anonymous = true\n[web]\n{fields}\nusers = [\"admin:{HASH}\"]"));
        assert!(tls("cert = \"c.pem\"").is_err(), "cert without key");
        assert!(tls("key = \"k.pem\"").is_err(), "key without cert");
        let web = tls("cert = \"c.pem\"\nkey = \"k.pem\"").unwrap().web.unwrap();
        assert_eq!((web.cert.as_deref(), web.key.as_deref()), (Some("c.pem"), Some("k.pem")));
    }

    #[test]
    fn test_web_theme() {
        let web = |fields: &str| ControlConfig::parse(&format!("allow_anonymous = true\n[web]\n{fields}\nusers = [\"admin:{HASH}\"]"));
        let default = web("").unwrap().web.unwrap();
        assert_eq!((default.theme.as_str(), default.themes_dir), (DEFAULT_THEME, None));
        assert_eq!(web("theme = \"my-theme2\"").unwrap().web.unwrap().theme, "my-theme2");
        for bad in ["", "../x", "Daylight", "a/b", "-x", "a b"] {
            assert!(web(&format!("theme = \"{bad}\"")).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn test_clients_file() {
        let parse = |text: &str| ClientsFile::parse(text).and_then(|file| check_clients(&file).map(|_| file));
        let entry = |ty: &str, authorizations: &str| {
            format!("[[client]]\nusername = \"a\"\npassword_hash = \"{HASH}\"\nnode_type = \"{ty}\"\nauthorizations = {authorizations}\n")
        };
        assert_eq!(
            parse(&entry("SubscriberService", "[]")).unwrap().clients[0].node_type,
            NodeType::SubscriberService
        );
        assert!(parse(&entry("Control", "[]")).is_err());
        assert!(parse(&entry("BaseStation", "[\"Telemetry\"]")).is_err(), "control grants nothing");
    }

    #[test]
    fn test_example_configs() {
        ControlConfig::parse(include_str!("../../../example_configs/control/control.toml")).unwrap();
        check_clients(&ClientsFile::parse(include_str!("../../../example_configs/control/authorized-clients.toml")).unwrap()).unwrap();
    }
}
