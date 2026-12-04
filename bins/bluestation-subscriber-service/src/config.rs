use std::collections::HashSet;
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};
use tetra_core::ssiset::{MAX_SSI, SsiSet, deserialize_ssiset};
use tetra_core::{AieAlg, TdmaTime};
use tetra_netcom::client::config::{CfgNetcom, RemoteServers, deserialize_netcom_section, resolve_ca_cert_path, resolve_config_path};
use tetra_netcom::clients::AuthorizedClients;
use tetra_netcom::protocols::netcom::NetcomAuthorization;
use tetra_netcom::protocols::netcom::convert::ToWire;
use tetra_netcom::protocols::netcom::subscriber_service::{CckRecord, GroupRecord};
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

    /// Subscriber database TOML path, relative to this configuration file.
    pub database: String,

    /// Group database TOML path, relative to this configuration file.
    pub groups: String,

    /// Common Cipher Key database TOML path, relative to this configuration file.
    pub keys: String,

    /// PEM-encoded server certificate chain. Requires `key`.
    pub cert: Option<String>,

    /// PEM-encoded private key. Requires `cert`.
    pub key: Option<String>,

    /// Authorized clients file: the nodes that may connect, with their credentials and
    /// authorizations (e.g. `authorizations = ["MsAuthQuery"]`). Queries requiring any
    /// other authorization are refused. `CckQuery` and `SubscriberStoreQuery` hand out key
    /// material, so grant them only to nodes that need them.
    pub authorized_clients_file: Option<String>,

    /// Development only: accept any peer without credentials, granting it every
    /// authorization. Excludes `authorized_clients_file`.
    #[serde(default)]
    pub allow_anonymous: bool,

    /// File with further `[[netcom]]` endpoints, relative to this configuration file.
    pub remote_servers_file: Option<String>,

    /// Accept unknown radios onto the network as class1
    #[serde(default)]
    pub allow_unknown: bool,

    /// Set to true to never send authentication keys K or near-equivalent KS, KS', RS to a base station
    #[serde(default)]
    pub never_send_keys: bool,

    /// Netcom endpoints this service connects to, such as a control service collecting
    /// telemetry. Same format as a base station's `[[netcom]]` entries.
    #[serde(default, deserialize_with = "deserialize_netcom_section")]
    pub netcom: Vec<CfgNetcom>,
}

/// Contents of the subscriber database file.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Database {
    #[serde(default, rename = "record")]
    pub records: Vec<SubscriberRecord>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubscriberRecord {
    pub ssi: u32,
    #[serde(default)]
    #[allow(dead_code)] // not yet used by any query
    pub tei: Option<u64>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// 128-bit authentication key K, written as 32 hex digits.
    #[serde(default, deserialize_with = "deserialize_key_k")]
    pub key_k: Option<[u8; 16]>,
    /// Groups this subscriber may attach to: `"all"` (the default when omitted), a list of
    /// inclusive `[start, end]` ranges, a list of specific GSSIs, or a mix of both.
    #[serde(default = "SsiSet::all", deserialize_with = "deserialize_ssiset")]
    pub groups: SsiSet,
}

/// Contents of the group database file.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupDatabase {
    #[serde(default, rename = "group")]
    pub groups: Vec<GroupEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupEntry {
    pub gssi: u32,
    pub label: String,
    /// Air interface encryption algorithm, e.g. `aie_alg = "Tea2"`. Omit for a group without encryption.
    #[serde(default)]
    pub aie_alg: Option<AieAlg>,
}

/// Contents of the key database file.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KeyDatabase {
    #[serde(default, rename = "cck")]
    pub ccks: Vec<CckEntry>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CckEntry {
    pub cck_id: u16,
    /// 80-bit key, written as 20 hex digits.
    #[serde(deserialize_with = "deserialize_cck_key")]
    pub key: [u8; 10],
    /// Time from which this CCK is valid, e.g. `valid_from = { h = 0, m = 1, f = 1, t = 1 }`.
    /// Omit for a CCK that is valid from the start.
    #[serde(default)]
    pub valid_from: Option<TdmaTime>,
}

impl std::fmt::Debug for CckEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CckEntry")
            .field("cck_id", &self.cck_id)
            .field("valid_from", &self.valid_from)
            .finish_non_exhaustive()
    }
}

fn default_enabled() -> bool {
    true
}

/// Parses a key written as exactly `2 * N` hex digits.
fn parse_hex_key<const N: usize>(s: &str, name: &str) -> Result<[u8; N], String> {
    if s.len() != 2 * N || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("{name} must be exactly {} hex digits", 2 * N));
    }
    let mut key = [0u8; N];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).map_err(|e| e.to_string())?;
    }
    Ok(key)
}

fn deserialize_key_k<'de, D: Deserializer<'de>>(d: D) -> Result<Option<[u8; 16]>, D::Error> {
    let s = String::deserialize(d)?;
    parse_hex_key(&s, "key_k").map(Some).map_err(serde::de::Error::custom)
}

fn deserialize_cck_key<'de, D: Deserializer<'de>>(d: D) -> Result<[u8; 10], D::Error> {
    let s = String::deserialize(d)?;
    parse_hex_key(&s, "key").map_err(serde::de::Error::custom)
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
        for file in [&mut cfg.database, &mut cfg.groups, &mut cfg.keys] {
            resolve_config_path(file, Path::new(path));
        }
        for file in [
            &mut cfg.cert,
            &mut cfg.key,
            &mut cfg.authorized_clients_file,
            &mut cfg.remote_servers_file,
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
        for (name, path) in [("database", &self.database), ("groups", &self.groups), ("keys", &self.keys)] {
            if path.trim().is_empty() {
                return Err(ConfigError::Invalid(format!("'{name}' must name a database file")));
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

impl Database {
    pub fn load(path: &str) -> Result<Self, ConfigError> {
        let db: Database = read_toml(path)?;
        db.validate().map_err(|e| ConfigError::Invalid(format!("'{path}': {e}")))?;
        Ok(db)
    }

    fn validate(&self) -> Result<(), String> {
        let mut seen = HashSet::new();
        for r in &self.records {
            if r.ssi > MAX_SSI {
                return Err(format!("SSI {} exceeds 24 bits", r.ssi));
            }
            if !seen.insert(r.ssi) {
                return Err(format!("SSI {} appears more than once", r.ssi));
            }
        }
        Ok(())
    }
}

impl GroupDatabase {
    pub fn load(path: &str) -> Result<Self, ConfigError> {
        let db: GroupDatabase = read_toml(path)?;
        db.validate().map_err(|e| ConfigError::Invalid(format!("'{path}': {e}")))?;
        Ok(db)
    }

    fn validate(&self) -> Result<(), String> {
        let mut seen = HashSet::new();
        for g in &self.groups {
            if g.gssi > MAX_SSI {
                return Err(format!("GSSI {} exceeds 24 bits", g.gssi));
            }
            if !seen.insert(g.gssi) {
                return Err(format!("GSSI {} appears more than once", g.gssi));
            }
            if let Some(alg) = g.aie_alg.filter(|alg| !alg.is_supported()) {
                return Err(format!(
                    "GSSI {}: air interface encryption algorithm {:?} is not supported",
                    g.gssi, alg
                ));
            }
        }
        Ok(())
    }

    pub fn into_records(self) -> Vec<GroupRecord> {
        self.groups
            .into_iter()
            .map(|g| GroupRecord {
                gssi: g.gssi,
                label: g.label,
                aie_alg: g.aie_alg.to_wire(),
            })
            .collect()
    }
}

impl KeyDatabase {
    pub fn load(path: &str) -> Result<Self, ConfigError> {
        let db: KeyDatabase = read_toml(path)?;
        db.validate().map_err(|e| ConfigError::Invalid(format!("'{path}': {e}")))?;
        Ok(db)
    }

    fn validate(&self) -> Result<(), String> {
        let mut seen = HashSet::new();
        for c in &self.ccks {
            // TS 100 392-7 table A.42
            if !seen.insert(c.cck_id) {
                return Err(format!("CCK-id {} appears more than once", c.cck_id));
            }
        }
        Ok(())
    }

    pub fn into_records(self) -> Vec<CckRecord> {
        self.ccks
            .into_iter()
            .map(|c| CckRecord {
                cck_id: c.cck_id,
                key: c.key,
                valid_from: c.valid_from.to_wire(),
            })
            .collect()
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
        let absolute_groups = directory.join("groups.toml");
        let config = directory.join("service.toml");
        std::fs::create_dir(directory.join("links")).unwrap();
        std::fs::write(
            directory.join("links/servers.toml"),
            "[[netcom]]\nhost = 'ctl01'\nport = 9002\nuse_tls = true\nca_cert = 'ca.pem'\n",
        )
        .unwrap();
        std::fs::write(
            &config,
            format!(
                "database = 'subscribers.toml'\ngroups = '{}'\nkeys = './keys.toml'\n\
                 cert = 'server.pem'\nkey = 'server-key.pem'\nauthorized_clients_file = 'clients.toml'\n\
                 remote_servers_file = 'links/servers.toml'\n\
                 [[netcom]]\nhost = 'localhost'\nport = 9002\nuse_tls = true\nca_cert = 'ca-cert.pem'\n",
                absolute_groups.display()
            ),
        )
        .unwrap();
        let cfg = AuthConfig::load(config.to_str().unwrap()).unwrap();
        std::fs::write(directory.join("links/servers.toml"), "[brew]\nhost = 'h'\n").unwrap();
        assert!(AuthConfig::load(config.to_str().unwrap()).is_err(), "no Brew client");
        std::fs::remove_dir_all(&directory).unwrap();
        assert_eq!(cfg.netcom[1].host, "ctl01");
        for (actual, name) in [
            (cfg.database.as_str(), "subscribers.toml"),
            (cfg.keys.as_str(), "./keys.toml"),
            (cfg.cert.as_deref().unwrap(), "server.pem"),
            (cfg.key.as_deref().unwrap(), "server-key.pem"),
            (cfg.authorized_clients_file.as_deref().unwrap(), "clients.toml"),
            (cfg.netcom[0].ca_cert.as_deref().unwrap(), "ca-cert.pem"),
            (cfg.netcom[1].ca_cert.as_deref().unwrap(), "links/ca.pem"),
        ] {
            assert_eq!(Path::new(actual), directory.join(name));
        }
        assert_eq!(Path::new(&cfg.groups), absolute_groups);
    }

    #[test]
    fn database_references_are_required() {
        for missing in ["database", "groups", "keys"] {
            let text: String = ["database", "groups", "keys"]
                .into_iter()
                .filter(|name| *name != missing)
                .map(|name| format!("{name} = '{name}.toml'\n"))
                .collect();
            assert!(toml::from_str::<AuthConfig>(&text).is_err());
        }
    }

    /// Parse a config without credentials checking, plus `s`.
    fn parse(s: &str) -> Result<AuthConfig, ConfigError> {
        parse_raw(&format!("allow_anonymous = true\n{s}"))
    }

    fn parse_raw(s: &str) -> Result<AuthConfig, ConfigError> {
        let text = format!("database = 'subscribers.toml'\ngroups = 'groups.toml'\nkeys = 'keys.toml'\n{s}");
        let cfg: AuthConfig = toml::from_str(&text).map_err(|e| ConfigError::Parse(e.to_string()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    fn parse_groups(s: &str) -> Result<GroupDatabase, ConfigError> {
        let db: GroupDatabase = toml::from_str(s).map_err(|e| ConfigError::Parse(e.to_string()))?;
        db.validate().map_err(ConfigError::Invalid)?;
        Ok(db)
    }

    fn parse_keys(s: &str) -> Result<KeyDatabase, ConfigError> {
        let db: KeyDatabase = toml::from_str(s).map_err(|e| ConfigError::Parse(e.to_string()))?;
        db.validate().map_err(ConfigError::Invalid)?;
        Ok(db)
    }

    fn parse_db(s: &str) -> Result<Database, ConfigError> {
        let db: Database = toml::from_str(s).map_err(|e| ConfigError::Parse(e.to_string()))?;
        db.validate().map_err(ConfigError::Invalid)?;
        Ok(db)
    }

    #[test]
    fn test_minimal_config_uses_defaults() {
        let cfg = parse("").unwrap();
        assert_eq!(cfg.listen, "127.0.0.1:9003");
        assert!(cfg.netcom.is_empty());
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
        assert!(matches!(parse("auth_file = 'auth.creds'"), Err(ConfigError::Parse(_))));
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
                .contains(&NetcomAuthorization::SubscriberStoreQuery)
        );
    }

    #[test]
    fn test_groups() {
        let db = parse_groups(
            r#"
            [[group]]
            gssi = 870000
            label = "Ops"
            aie_alg = "Tea2"

            [[group]]
            gssi = 870001
            label = "Clear"
        "#,
        )
        .unwrap();
        let records = db.into_records();
        assert_eq!(records.len(), 2);
        assert_eq!(
            records[0],
            GroupRecord {
                gssi: 870000,
                label: "Ops".into(),
                aie_alg: Some(AieAlg::Tea2.to_wire())
            }
        );
        assert_eq!(
            records[1],
            GroupRecord {
                gssi: 870001,
                label: "Clear".into(),
                aie_alg: None
            }
        );
        assert!(parse_groups("").unwrap().groups.is_empty());
    }

    #[test]
    fn test_example_key_database() {
        let text = include_str!("../bluestation-subscriber-service-keys.toml");
        let records = parse_keys(text).unwrap().into_records();
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].valid_from, None);
        assert_eq!(records[0].key, [0x01, 0x23, 0x45, 0x67, 0x89, 0xAB, 0xCD, 0xEF, 0x01, 0x23]);
        let start = records[1].valid_from.unwrap();
        assert_eq!((start.h, start.m, start.f, start.t), (1000, 1, 1, 1));
        assert!(parse_keys("").unwrap().ccks.is_empty());
    }

    #[test]
    fn test_invalid_keys_are_rejected() {
        let key = "key = \"00112233445566778899\"";
        assert!(matches!(
            parse_keys(&format!("[[cck]]\ncck_id = 1\n{key}\n[[cck]]\ncck_id = 1\n{key}")),
            Err(ConfigError::Invalid(_))
        ));
        assert!(matches!(
            parse_keys(&format!("[[cck]]\ncck_id = 65536\n{key}")),
            Err(ConfigError::Parse(_))
        ));
        assert!(
            matches!(
                parse_keys("[[cck]]\ncck_id = 1\nkey = \"0011223344556677889\""),
                Err(ConfigError::Parse(_))
            ),
            "short key"
        );
        assert!(
            matches!(
                parse_keys("[[cck]]\ncck_id = 1\nkey = \"0011223344556677889g\""),
                Err(ConfigError::Parse(_))
            ),
            "not hex"
        );
        assert!(
            matches!(parse_keys("[[cck]]\ncck_id = 1"), Err(ConfigError::Parse(_))),
            "missing key"
        );
    }

    #[test]
    fn test_invalid_groups_are_rejected() {
        assert!(matches!(
            parse_groups("[[group]]\ngssi = 1\nlabel = \"a\"\n[[group]]\ngssi = 1\nlabel = \"b\""),
            Err(ConfigError::Invalid(_))
        ));
        assert!(matches!(
            parse_groups("[[group]]\ngssi = 16777216\nlabel = \"a\""),
            Err(ConfigError::Invalid(_))
        ));
        assert!(matches!(
            parse_groups("[[group]]\ngssi = 1\nlabel = \"a\"\naie_alg = \"Tea9\""),
            Err(ConfigError::Parse(_))
        ));
        assert!(
            matches!(
                parse_groups("[[group]]\ngssi = 1\nlabel = \"a\"\naie_alg = \"Tea4\""),
                Err(ConfigError::Invalid(_))
            ),
            "unsupported algorithm"
        );
        assert!(matches!(parse_groups("[[group]]\ngssi = 1"), Err(ConfigError::Parse(_))));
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
    fn test_typo_is_rejected() {
        assert!(matches!(parse("lissen = \"x\""), Err(ConfigError::Parse(_))));
        assert!(matches!(
            parse_db("[[record]]\nssi = 1\nenabeld = true"),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn test_half_configured_tls_is_rejected() {
        assert!(matches!(parse("cert = \"c.pem\""), Err(ConfigError::Invalid(_))));
    }

    #[test]
    fn test_record_defaults() {
        let db = parse_db("[[record]]\nssi = 1000001").unwrap();
        let r = &db.records[0];
        assert_eq!(r.ssi, 1000001);
        assert_eq!(r.tei, None);
        assert!(r.enabled);
        assert_eq!(r.key_k, None);
        assert_eq!(r.groups, SsiSet::all());
    }

    #[test]
    fn test_full_record() {
        let db = parse_db(
            r#"
            [[record]]
            ssi = 1000001
            tei = 0x123456789ABCDEF
            enabled = false
            key_k = "000102030405060708090a0B0c0D0e0F"
            groups = [[100, 199], [500, 500]]
        "#,
        )
        .unwrap();
        let r = &db.records[0];
        assert_eq!(r.tei, Some(0x123456789ABCDEF));
        assert!(!r.enabled);
        assert_eq!(r.key_k, Some([0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]));
        assert_eq!(r.groups.ranges(), &[(100, 199), (500, 500)]);
    }

    #[test]
    fn test_example_database() {
        let db = parse_db(include_str!(
            "../../../example_configs/subscriber-service/subscriber-service-db.toml"
        ))
        .unwrap();
        let groups = |ssi| db.records.iter().find(|r| r.ssi == ssi).unwrap().groups.clone();
        assert_eq!(groups(1000001), SsiSet::all());
        assert_eq!(groups(1000002).ranges(), &[(91, 91), (2000000, 2000099)]);
        assert_eq!(groups(1000003).ranges(), &[(91, 91), (2000001, 2000001)]);
    }

    #[test]
    fn test_empty_database() {
        assert!(parse_db("").unwrap().records.is_empty());
    }

    fn parse_groups_field(groups: &str) -> Result<SsiSet, ConfigError> {
        parse_db(&format!("[[record]]\nssi = 1\ngroups = {groups}")).map(|db| db.records[0].groups.clone())
    }

    #[test]
    fn test_groups_all() {
        assert_eq!(parse_groups_field("\"all\"").unwrap(), SsiSet::all());
        assert!(matches!(parse_groups_field("\"none\""), Err(ConfigError::Parse(_))));
    }

    #[test]
    fn test_groups_ranges() {
        let groups = parse_groups_field("[[500, 599], [100, 199], [200, 200]]").unwrap();
        assert_eq!(groups.ranges(), &[(100, 200), (500, 599)]);
    }

    #[test]
    fn test_groups_ssis() {
        let groups = parse_groups_field("[91, 2000001, 92, 2000000]").unwrap();
        assert_eq!(groups.ranges(), &[(91, 92), (2000000, 2000001)]);
        assert!(groups.contains(91) && !groups.contains(93));
    }

    #[test]
    fn test_groups_mixed_and_empty() {
        let groups = parse_groups_field("[91, [100, 199]]").unwrap();
        assert_eq!(groups.ranges(), &[(91, 91), (100, 199)]);
        assert!(parse_groups_field("[]").unwrap().is_empty());
    }

    #[test]
    fn test_invalid_groups_field_is_rejected() {
        for bad in [
            "[16777216]",
            "[-1]",
            "[[1]]",
            "[[1, 2, 3]]",
            "[\"a\"]",
            "42",
            "[[10, 5]]",
            "[[0, 16777216]]",
        ] {
            assert!(matches!(parse_groups_field(bad), Err(ConfigError::Parse(_))), "{bad}");
        }
    }

    #[test]
    fn test_duplicate_ssi_is_rejected() {
        let err = parse_db("[[record]]\nssi = 7\n[[record]]\nssi = 7").unwrap_err();
        assert!(matches!(err, ConfigError::Invalid(_)));
    }

    #[test]
    fn test_out_of_range_ssi_is_rejected() {
        assert!(matches!(parse_db("[[record]]\nssi = 16777216"), Err(ConfigError::Invalid(_))));
        assert!(matches!(
            parse_db("[[record]]\nssi = 1\ngroups = [[10, 5]]"),
            Err(ConfigError::Parse(_))
        ));
        assert!(matches!(
            parse_db("[[record]]\nssi = 1\ngroups = [[0, 16777216]]"),
            Err(ConfigError::Parse(_))
        ));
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
