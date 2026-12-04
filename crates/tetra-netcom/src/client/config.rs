//! `[[netcom]]` configuration: the netcom endpoints a node connects to.
//!
//! ```toml
//! [[netcom]]
//! host = "control.example.org"
//! port = 9000
//! use_tls = true                    # optional, default false
//! ca_cert = "ca.pem"                # optional, needs use_tls; relative to the config file
//! username = "bs01"                 # optional, with password: HTTP Basic Auth
//! password = "secret"
//! usage = ["MsAuthQuery"]           # optional: what this node queries the endpoint for
//! authorizations = ["Telemetry"]    # optional: what the endpoint may ask of this node
//! ```
//!
//! Endpoints must be unique by host and port. A node may keep them in a separate
//! [`RemoteServers`] file.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use crate::protocols::netcom::{NETCOM_ENDPOINT_PATH, NETCOM_SUBPROTOCOL, NetcomAuthorization, NetcomServiceUsage};
use crate::transports::websocket::WebSocketTransportConfig;
use serde::{Deserialize, Deserializer};
use tetra_core::secret::SecretString;

use crate::client::{CONTROL_HEARTBEAT_INTERVAL, CONTROL_HEARTBEAT_TIMEOUT};
use toml::Value;

/// Netcom endpoint configuration
#[derive(Debug, Clone)]
pub struct CfgNetcom {
    /// Remote service hostname or IP
    pub host: String,
    /// Remote service port
    pub port: u16,
    /// Use TLS (wss://)
    pub use_tls: bool,
    /// Optional path to a PEM-encoded CA certificate for self-signed TLS, relative to the config file.
    pub ca_cert: Option<String>,
    /// Optional (username, password) for HTTP Basic authentication
    pub credentials: Option<(String, SecretString)>,

    /// For which purposes the BS can use this service
    pub usage: HashSet<NetcomServiceUsage>,

    /// Authorizations granted to this endpoint
    pub authorizations: HashSet<NetcomAuthorization>,
}

#[derive(Deserialize)]
pub struct CfgNetcomDto {
    /// Remote service hostname or IP
    pub host: String,
    /// Remote service port
    pub port: u16,
    /// Use TLS (wss://)
    #[serde(default)]
    pub use_tls: bool,
    /// Optional path to a PEM-encoded CA certificate for self-signed TLS, relative to the config file.
    pub ca_cert: Option<String>,
    /// Optional username for HTTP Basic auth
    pub username: Option<String>,
    /// Optional password for HTTP Basic auth
    pub password: Option<String>,

    /// Services that the base station can use at this endpoint
    /// enum-variant names, e.g. `usage = ["MsAuthQuery"]`.
    #[serde(default)]
    pub usage: Vec<NetcomServiceUsage>,

    /// Authorizations granted to this endpoint. Provided as a TOML array of
    /// enum-variant names, e.g. `authorizations = ["ControlSendSds", "Telemetry"]`.
    #[serde(default)]
    pub authorizations: Vec<NetcomAuthorization>,

    #[serde(flatten)]
    pub extra: HashMap<String, Value>,
}

/// Convert a [`CfgNetcomDto`] (from TOML) into a [`CfgNetcom`].
///
/// Returns an error string if `ca_cert` is set but `use_tls` is `false`. Uniqueness of the
/// endpoints is checked by [`validate_netcom_endpoints`].
pub fn apply_netcom_patch(src: CfgNetcomDto) -> Result<CfgNetcom, String> {
    if src.ca_cert.is_some() && !src.use_tls {
        return Err("netcom: ca_cert requires use_tls = true".to_string());
    }

    Ok(CfgNetcom {
        host: src.host,
        port: src.port,
        use_tls: src.use_tls,
        credentials: match (src.username, src.password) {
            (Some(u), Some(p)) => Some((u, SecretString::from(p))),
            (None, None) => None,
            _ => return Err("netcom: both username and password must be set for credentials".to_string()),
        },
        ca_cert: src.ca_cert,
        usage: src.usage.into_iter().collect(),
        authorizations: src.authorizations.into_iter().collect(),
    })
}

/// Convert all `[[netcom]]` entries, rejecting unknown fields and duplicate endpoints.
pub fn parse_netcom_section(dtos: Vec<CfgNetcomDto>) -> Result<Vec<CfgNetcom>, String> {
    let mut endpoints = Vec::with_capacity(dtos.len());
    for dto in dtos {
        if dto.extra.contains_key("label") {
            return Err(format!(
                "netcom {}:{}: `label` is no longer supported; endpoints are identified by host and port, remove it",
                dto.host, dto.port
            ));
        }
        if !dto.extra.is_empty() {
            let mut keys: Vec<&str> = dto.extra.keys().map(|k| k.as_str()).collect();
            keys.sort_unstable();
            return Err(format!("netcom {}:{}: unrecognized fields {:?}", dto.host, dto.port, keys));
        }
        endpoints.push(apply_netcom_patch(dto)?);
    }
    validate_netcom_endpoints(&endpoints)?;
    Ok(endpoints)
}

/// Serde `deserialize_with` hook for a `[[netcom]]` section in a service's own config:
/// `#[serde(default, deserialize_with = "deserialize_netcom_section")]`.
pub fn deserialize_netcom_section<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<CfgNetcom>, D::Error> {
    let dtos = Vec::<CfgNetcomDto>::deserialize(deserializer)?;
    parse_netcom_section(dtos).map_err(serde::de::Error::custom)
}

/// Require every netcom endpoint to be unique by host and port (host compared ignoring case),
/// as that is how endpoints are identified in connectivity reports.
pub fn validate_netcom_endpoints(endpoints: &[CfgNetcom]) -> Result<(), String> {
    let mut seen = HashSet::new();
    for ep in endpoints {
        if !seen.insert((ep.host.to_ascii_lowercase(), ep.port)) {
            return Err(format!("netcom: duplicate endpoint {}:{}", ep.host, ep.port));
        }
    }
    Ok(())
}

/// Contents of a `remote_servers_file`: the servers a node connects to, kept apart from
/// its main configuration. Holds `[[netcom]]` entries and, for base stations, `[brew]`.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteServers {
    /// The `[brew]` section as written, parsed by the base station configs that support it.
    #[serde(default)]
    pub brew: Option<toml::Table>,
    #[serde(default, deserialize_with = "deserialize_netcom_section")]
    pub netcom: Vec<CfgNetcom>,
}

impl RemoteServers {
    /// Load the file at `path`, resolving `[[netcom]]` CA certificates relative to it.
    pub fn load(path: &str) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read '{path}': {e}"))?;
        let mut servers: Self = toml::from_str(&text).map_err(|e| format!("cannot parse '{path}': {e}"))?;
        for endpoint in &mut servers.netcom {
            resolve_ca_cert_path(&mut endpoint.ca_cert, Path::new(path));
        }
        Ok(servers)
    }

    /// For services without a Brew client: append the file's endpoints to `netcom`, the
    /// endpoints of the main configuration, and check the combination.
    pub fn append_netcom(path: &str, netcom: &mut Vec<CfgNetcom>) -> Result<(), String> {
        let servers = Self::load(path)?;
        if servers.brew.is_some() {
            return Err(format!("'{path}': [brew] is not supported by this service"));
        }
        netcom.extend(servers.netcom);
        validate_netcom_endpoints(netcom)
    }
}

impl CfgNetcom {
    /// Username the node authenticates with at this endpoint, if any.
    pub fn username(&self) -> Option<String> {
        self.credentials.as_ref().map(|(username, _)| username.clone())
    }
}

/// Resolve a relative CA certificate path against the configuration file's directory.
/// Absolute paths and absent certificates are left unchanged. The certificate need not exist yet.
pub fn resolve_ca_cert_path(ca_cert: &mut Option<String>, config_path: &Path) {
    if let Some(cert) = ca_cert {
        resolve_config_path(cert, config_path);
    }
}

/// Resolve a file path against the configuration file's directory, preserving absolute paths.
pub fn resolve_config_path(path: &mut String, config_path: &Path) {
    if Path::new(path).is_relative() {
        let directory = config_path.parent().unwrap_or_else(|| Path::new(""));
        *path = directory.join(&*path).to_string_lossy().into_owned();
    }
}

/// Build a WebSocket transport config for a single netcom endpoint.
pub fn build_control_ws_config(ccfg: &CfgNetcom) -> WebSocketTransportConfig {
    let custom_root_certs = ccfg.ca_cert.as_ref().map(|path| {
        crate::auth::load_ca_certificates(path).unwrap_or_else(|e| {
            eprintln!("{e}");
            std::process::exit(1);
        })
    });

    WebSocketTransportConfig {
        host: ccfg.host.clone(),
        port: ccfg.port,
        use_tls: ccfg.use_tls,
        digest_auth_credentials: None,
        basic_auth_credentials: ccfg.credentials.clone(),
        endpoint_path: NETCOM_ENDPOINT_PATH.to_string(),
        subprotocol: Some(NETCOM_SUBPROTOCOL.to_string()),
        user_agent: format!("BlueStation/{}", tetra_core::STACK_VERSION),
        heartbeat_interval: CONTROL_HEARTBEAT_INTERVAL,
        heartbeat_timeout: CONTROL_HEARTBEAT_TIMEOUT,
        custom_root_certs,
        extra_headers: Vec::new(),
    }
}
