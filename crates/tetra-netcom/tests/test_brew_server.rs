//! End-to-end check that the Brew endpoint completes the connection procedure of the base
//! station's own Brew client (`WebSocketTransport` with Basic Auth and subprotocol `brew`).

use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tetra_netcom::brew_server::{self, BrewFrame, BrewServerCfg};
use tetra_netcom::hash_password;
use tetra_netcom::protocols::brew::protocol::{BREW_ENDPOINT_PATH, BREW_SUBPROTOCOL, DTMF_SIGNALLING_HEADER};
use tetra_netcom::transports::NetworkTransport;
use tetra_netcom::transports::websocket::{WebSocketTransport, WebSocketTransportConfig};
use tetra_netcom::ws_server::ConnectionHandler;

/// Echoes every frame back, after recording the authenticated identity.
struct EchoHandler {
    identities: Arc<Mutex<Vec<String>>>,
}

impl ConnectionHandler<BrewFrame> for EchoHandler {
    fn on_connected(&mut self, _peer: &str, identity: Option<&str>) {
        self.identities.lock().unwrap().extend(identity.map(str::to_string));
    }

    fn on_message(&mut self, msg: BrewFrame, out: &mut Vec<BrewFrame>) {
        out.push(msg);
    }
}

fn start_server() -> (u16, Arc<Mutex<Vec<String>>>) {
    start_server_with_dtmf(true)
}

fn start_server_with_dtmf(dtmf_signalling: bool) -> (u16, Arc<Mutex<Vec<String>>>) {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let identities = Arc::new(Mutex::new(Vec::new()));
    let auth = Arc::new([("1234567".to_string(), hash_password("hunter2"))].into());
    let ids = identities.clone();
    std::thread::spawn(move || {
        brew_server::run(
            BrewServerCfg {
                listen: format!("127.0.0.1:{port}"),
                tls: None,
                auth,
                idle_timeout: Duration::from_secs(30),
                dtmf_signalling,
            },
            move |_peer| EchoHandler { identities: ids.clone() },
        )
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "server never came up");
        std::thread::sleep(Duration::from_millis(20));
    }
    (port, identities)
}

/// Same settings as the base station's `net_brew::websocket_transport_config`.
fn brew_client(port: u16, credentials: Option<(&str, &str)>, use_digest_auth: bool) -> WebSocketTransport {
    brew_client_with_dtmf(port, credentials, use_digest_auth, false)
}

fn brew_client_with_dtmf(port: u16, credentials: Option<(&str, &str)>, use_digest_auth: bool, dtmf_signalling: bool) -> WebSocketTransport {
    let credentials = credentials.map(|(u, p)| (u.to_string(), p.to_string().into()));
    let (digest_auth_credentials, basic_auth_credentials) = if use_digest_auth {
        (credentials, None)
    } else {
        (None, credentials)
    };
    let mut extra_headers = vec![
        ("X-Brew-Version".to_string(), "0".to_string()),
        ("X-Brew-Mode".to_string(), "Basestation".to_string()),
    ];
    if dtmf_signalling {
        extra_headers.push((DTMF_SIGNALLING_HEADER.to_string(), "1".to_string()));
    }
    WebSocketTransport::new(WebSocketTransportConfig {
        host: "127.0.0.1".to_string(),
        port,
        use_tls: false,
        digest_auth_credentials,
        endpoint_path: BREW_ENDPOINT_PATH.to_string(),
        subprotocol: Some(BREW_SUBPROTOCOL.to_string()),
        user_agent: "integration-test".to_string(),
        extra_headers,
        heartbeat_interval: Duration::from_secs(10),
        heartbeat_timeout: Duration::from_secs(30),
        custom_root_certs: None,
        basic_auth_credentials,
    })
}

#[test]
fn dtmf_offer_requires_client_opt_in_and_server_support() {
    use tetra_netcom::protocols::brew::{codec, protocol::BrewMessage};

    for (server_support, client_opt_in) in [(true, true), (true, false), (false, true)] {
        let (port, _) = start_server_with_dtmf(server_support);
        let mut client = brew_client_with_dtmf(port, Some(("1234567", "hunter2")), false, client_opt_in);
        client.connect().unwrap();
        let marker = vec![0xf2, 0x00, 1, 2, 3];
        client.send(&marker).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut offered = false;
        let mut echoed = false;
        while !echoed {
            for frame in client.receive() {
                if frame == marker {
                    echoed = true;
                } else {
                    let BrewMessage::Service(service) = codec::parse_brew_message(&frame).unwrap() else {
                        panic!()
                    };
                    assert!(codec::is_dtmf_capability(&service).unwrap());
                    offered = true;
                }
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(offered, server_support && client_opt_in);
    }
}

#[test]
fn test_basic_auth_handshake_and_echo() {
    let (port, identities) = start_server();
    let mut client = brew_client(port, Some(("1234567", "hunter2")), false);
    client.connect().expect("Brew connect");

    let frame = vec![0xf2, 0x00, 1, 2, 3];
    client.send(&frame).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let echoed = loop {
        if let Some(msg) = client.receive().into_iter().next() {
            break msg;
        }
        assert!(Instant::now() < deadline, "no echo");
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(echoed, frame);
    assert_eq!(identities.lock().unwrap().as_slice(), ["1234567"]);
}

#[test]
fn test_wrong_password_is_refused() {
    let (port, identities) = start_server();
    assert!(brew_client(port, Some(("1234567", "wrong")), false).connect().is_err());
    assert!(brew_client(port, Some(("7654321", "hunter2")), false).connect().is_err());
    assert!(identities.lock().unwrap().is_empty());
}

#[test]
fn test_upgrade_without_credentials_is_refused() {
    let (port, identities) = start_server();
    assert!(brew_client(port, None, false).connect().is_err());
    assert!(identities.lock().unwrap().is_empty());
}

#[test]
fn test_digest_auth_client_is_refused() {
    let (port, identities) = start_server();
    assert!(brew_client(port, Some(("1234567", "hunter2")), true).connect().is_err());
    assert!(identities.lock().unwrap().is_empty());
}
