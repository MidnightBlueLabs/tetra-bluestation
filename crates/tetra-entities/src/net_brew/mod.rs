//! Brew integration: bridges the cell to a Brew backend, such as TetraPack or
//! `bluestation-network-core`.
//!
//! Brew carries subscriber registrations and group affiliations, group and individual calls
//! with their speech, and SDS. [`BrewEntity`](entity::BrewEntity) is the entity in the stack. Its
//! [`BrewWorker`](worker::BrewWorker) thread speaks the protocol over the network transport
//! (WebSocket, QUIC, TCP, …) injected at construction time. See [`websocket_transport_config`]
//! for the default WebSocket configuration used with TetraPack/BrandMeister.

pub mod components;
pub mod entity;
pub mod worker;

pub use components::brew_routable::feature_sds_enabled;
/// Convenience re-export of commonly externally used functions
pub use components::brew_routable::is_active;
pub use components::brew_routable::is_brew_gssi_routable;
pub use components::brew_routable::is_brew_issi_routable;
#[cfg(feature = "net-transport-websocket")]
use tetra_netcom::protocols::brew::protocol::{BREW_ENDPOINT_PATH, DTMF_SIGNALLING_HEADER};

#[cfg(feature = "net-transport-websocket")]
use std::time::Duration;

#[cfg(feature = "net-transport-websocket")]
use tetra_config::bluestation_bs::CfgBrew;
#[cfg(feature = "net-transport-websocket")]
use tetra_netcom::transports::websocket::{WebSocketTransport, WebSocketTransportConfig};

pub const BREW_PROTOCOL_VERSION: &str = "brew";

/// Build a [`WebSocketTransportConfig`] from the Brew section of the stack config.
///
/// This wires the Brew-specific defaults (endpoint path `/brew/`, subprotocol `"brew"`,
/// heartbeat intervals) into the generic WebSocket transport.
#[cfg(feature = "net-transport-websocket")]
pub fn websocket_transport_config(cfg: &CfgBrew) -> WebSocketTransportConfig {
    let credentials = match (&cfg.username, &cfg.password) {
        (Some(u), Some(p)) => Some((u.clone(), p.clone())),
        _ => None,
    };
    let (digest_auth_credentials, basic_auth_credentials) = if cfg.use_digest_auth {
        (credentials, None)
    } else {
        (None, credentials)
    };
    WebSocketTransportConfig {
        host: cfg.host.clone(),
        port: cfg.port,
        use_tls: cfg.tls,
        digest_auth_credentials,
        basic_auth_credentials,
        endpoint_path: BREW_ENDPOINT_PATH.to_string(),
        subprotocol: Some(BREW_PROTOCOL_VERSION.to_string()),
        user_agent: format!("BlueStation/{}", tetra_core::STACK_VERSION),
        // Version 0 until SS-TPI mnemonic parsing lands.
        // Mode Basestation, we want server-pushed registration updates.
        extra_headers: vec![
            ("X-Brew-Version".to_string(), "0".to_string()),
            ("X-Brew-Mode".to_string(), "Basestation".to_string()),
            (DTMF_SIGNALLING_HEADER.to_string(), "1".to_string()),
        ],
        heartbeat_interval: Duration::from_secs(10),
        heartbeat_timeout: Duration::from_secs(30),
        custom_root_certs: cfg.ca_cert.as_ref().map(|path| {
            tetra_netcom::auth::load_ca_certificates(path).unwrap_or_else(|e| {
                eprintln!("Brew: {e}");
                std::process::exit(1);
            })
        }),
    }
}

/// Create a [`WebSocketTransport`] configured for Brew from the stack config.
#[cfg(feature = "net-transport-websocket")]
pub fn new_websocket_transport(cfg: &CfgBrew) -> WebSocketTransport {
    WebSocketTransport::new(websocket_transport_config(cfg))
}

#[cfg(all(test, feature = "net-transport-websocket"))]
mod tests {
    use super::*;

    fn cfg(use_digest_auth: bool) -> CfgBrew {
        CfgBrew {
            host: "brew.example.org".into(),
            port: 443,
            tls: true,
            ca_cert: None,
            username: Some("1000001".into()),
            password: Some("pw".to_string().into()),
            use_digest_auth,
            reconnect_delay: Duration::from_secs(1),
            jitter_initial_latency_frames: 0,
            feature_sds_enabled: true,
            whitelisted_ssis: None,
        }
    }

    #[test]
    fn test_credentials_follow_auth_mode() {
        let basic = websocket_transport_config(&cfg(false));
        assert!(basic.digest_auth_credentials.is_none());
        assert_eq!(basic.basic_auth_credentials.map(|(u, _)| u).as_deref(), Some("1000001"));

        let digest = websocket_transport_config(&cfg(true));
        assert!(digest.basic_auth_credentials.is_none());
        assert_eq!(digest.digest_auth_credentials.map(|(u, _)| u).as_deref(), Some("1000001"));
    }
    #[test]
    fn custom_ca_reaches_brew_transport() {
        let path = std::env::temp_dir().join(format!("brew-ca-{}.pem", uuid::Uuid::new_v4()));
        // PEM decoding is checked here; X.509 validation happens when TLS connects.
        std::fs::write(&path, "-----BEGIN CERTIFICATE-----\nAQID\n-----END CERTIFICATE-----\n").unwrap();
        let mut config = cfg(false);
        assert!(websocket_transport_config(&config).custom_root_certs.is_none());
        config.ca_cert = Some(path.to_str().unwrap().to_string());
        let transport = websocket_transport_config(&config);
        std::fs::remove_file(path).unwrap();
        assert_eq!(transport.custom_root_certs.unwrap()[0].as_ref(), &[1, 2, 3]);
    }
}
