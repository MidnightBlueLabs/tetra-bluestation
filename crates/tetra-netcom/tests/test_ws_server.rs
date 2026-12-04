//! End-to-end check that the shared endpoint server interoperates with the
//! base station's own `WebSocketTransport` client: handshake, subprotocol
//! negotiation, framing and codec direction.

use std::net::TcpListener;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tetra_netcom::AuthDb;
use tetra_netcom::common::error::NetErrorType;
use tetra_netcom::protocols::netcom::codec::{ControlCodecBitcode, NetcomMessage};
use tetra_netcom::protocols::netcom::node::{NodeProfile, NodeType};
use tetra_netcom::protocols::netcom::request::{NetcomRequest, NetcomRequestType};
use tetra_netcom::protocols::netcom::response::NetcomResponse;
use tetra_netcom::protocols::netcom::{NETCOM_ENDPOINT_PATH, NETCOM_SUBPROTOCOL, NetcomAuthorization};
use tetra_netcom::transports::websocket::{WebSocketTransport, WebSocketTransportConfig};
use tetra_netcom::transports::{NetworkError, NetworkTransport};
use tetra_netcom::ws_server::{self, ConnectionHandler, ServerCfg, SessionEnd};

/// Answers every query with a fixed register, and pushes one command as soon
/// as the session is up so the `poll` path is covered too.
#[derive(Default)]
struct TestHandler {
    greeted: bool,
}

impl ConnectionHandler for TestHandler {
    fn poll(&mut self, out: &mut Vec<NetcomMessage>) {
        if !self.greeted {
            self.greeted = true;
            out.push(NetcomMessage::Request(NetcomRequest::GetCapabilities { handle: 1 }));
        }
    }

    fn on_message(&mut self, msg: NetcomMessage, out: &mut Vec<NetcomMessage>) {
        let NetcomMessage::Request(query) = msg else {
            return;
        };
        let answer = match query {
            NetcomRequest::GetCapabilities { handle } => {
                let profile = NodeProfile {
                    node_type: NodeType::SubscriberService,
                    supported_requests: vec![NetcomRequestType::GetCapabilities, NetcomRequestType::AuthAuthorizeMs],
                    supported_telemetry: Vec::new(),
                };
                NetcomResponse::Capabilities {
                    handle,
                    capabilities: profile.capabilities_for(&[NetcomAuthorization::MsAuthQuery].into_iter().collect()),
                }
            }
            NetcomRequest::AuthAuthorizeMs { handle, issi } => NetcomResponse::AuthAuthorizeMs {
                handle,
                is_authorized: issi == 4242,
                auth_data: None,
            },
            other => NetcomResponse::Error {
                handle: other.get_handle(),
                error: NetErrorType::InvalidCommand("nope".into()),
            },
        };
        out.push(NetcomMessage::Response(answer));
    }
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral");
    listener.local_addr().expect("local_addr").port()
}

fn client(port: u16) -> WebSocketTransport {
    client_with_auth(port, None)
}

fn client_with_auth(port: u16, credentials: Option<(&str, &str)>) -> WebSocketTransport {
    WebSocketTransport::new(WebSocketTransportConfig {
        host: "127.0.0.1".to_string(),
        port,
        use_tls: false,
        digest_auth_credentials: None,
        basic_auth_credentials: credentials.map(|(u, p)| (u.to_string(), p.to_string().into())),
        endpoint_path: NETCOM_ENDPOINT_PATH.to_string(),
        subprotocol: Some(NETCOM_SUBPROTOCOL.to_string()),
        user_agent: "integration-test".to_string(),
        heartbeat_interval: Duration::from_secs(10),
        heartbeat_timeout: Duration::from_secs(30),
        custom_root_certs: None,
        extra_headers: Vec::new(),
    })
}

/// Poll until a message arrives or we give up.
fn recv(transport: &mut WebSocketTransport) -> Option<NetcomMessage> {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if let Some(msg) = transport.receive().first() {
            return ControlCodecBitcode.decode(msg).ok();
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    None
}

#[test]
fn test_query_round_trip_over_a_real_websocket() {
    let port = free_port();
    std::thread::spawn(move || {
        ws_server::run(
            ServerCfg {
                listen: format!("127.0.0.1:{port}"),
                tls: None,
                auth: None,
                idle_timeout: ws_server::DEFAULT_IDLE_TIMEOUT,
            },
            |_peer| TestHandler::default(),
        )
    });

    let mut transport = client(port);
    let deadline = Instant::now() + Duration::from_secs(5);
    while transport.connect().is_err() {
        assert!(Instant::now() < deadline, "server never came up");
        std::thread::sleep(Duration::from_millis(50));
    }

    // The handler's `poll` output arrives without us asking for anything.
    assert!(matches!(
        recv(&mut transport),
        Some(NetcomMessage::Request(NetcomRequest::GetCapabilities { handle: 1 }))
    ));

    let codec = ControlCodecBitcode;
    transport
        .send(&codec.encode(&NetcomMessage::Request(NetcomRequest::AuthAuthorizeMs { handle: 77, issi: 4242 })))
        .expect("send query");

    assert!(matches!(
        recv(&mut transport),
        Some(NetcomMessage::Response(NetcomResponse::AuthAuthorizeMs {
            handle: 77,
            is_authorized: true,
            auth_data: None,
        }))
    ));

    transport
        .send(&codec.encode(&NetcomMessage::Request(NetcomRequest::GetCapabilities { handle: 78 })))
        .expect("send query");

    match recv(&mut transport) {
        Some(NetcomMessage::Response(NetcomResponse::Capabilities { handle, capabilities })) => {
            assert_eq!(handle, 78);
            assert_eq!(capabilities.node_type, NodeType::SubscriberService);
            assert_eq!(
                capabilities.allowed_requests,
                vec![NetcomRequestType::GetCapabilities, NetcomRequestType::AuthAuthorizeMs]
            );
        }
        other => panic!("unexpected {other:?}"),
    }
}

#[test]
fn test_wrong_subprotocol_is_rejected() {
    let port = free_port();
    std::thread::spawn(move || {
        ws_server::run(
            ServerCfg {
                listen: format!("127.0.0.1:{port}"),
                tls: None,
                auth: None,
                idle_timeout: ws_server::DEFAULT_IDLE_TIMEOUT,
            },
            |_peer| TestHandler::default(),
        )
    });

    // Let the listener bind before we probe it with the wrong version.
    let mut probe = client(port);
    let deadline = Instant::now() + Duration::from_secs(5);
    while probe.connect().is_err() {
        assert!(Instant::now() < deadline, "server never came up");
        std::thread::sleep(Duration::from_millis(50));
    }

    let mut stale = WebSocketTransport::new(WebSocketTransportConfig {
        host: "127.0.0.1".to_string(),
        port,
        use_tls: false,
        digest_auth_credentials: None,
        basic_auth_credentials: None,
        endpoint_path: NETCOM_ENDPOINT_PATH.to_string(),
        subprotocol: Some("bluestation-control-v0.1".to_string()),
        user_agent: "integration-test".to_string(),
        heartbeat_interval: Duration::from_secs(10),
        heartbeat_timeout: Duration::from_secs(30),
        custom_root_certs: None,
        extra_headers: Vec::new(),
    });
    match stale.connect() {
        Err(NetworkError::SubprotocolMismatch { remote }) => {
            assert_eq!(
                remote.as_deref(),
                Some(NETCOM_SUBPROTOCOL),
                "the server names the version it expects"
            )
        }
        other => panic!("an old protocol version must be refused, got {:?}", other),
    }
}

fn spawn_server(port: u16, auth: Option<AuthDb>) {
    std::thread::spawn(move || {
        ws_server::run(
            ServerCfg {
                listen: format!("127.0.0.1:{port}"),
                tls: None,
                auth: auth.map(Arc::new),
                idle_timeout: ws_server::DEFAULT_IDLE_TIMEOUT,
            },
            |_peer| TestHandler::default(),
        )
    });
}

fn connect_when_up(transport: &mut WebSocketTransport) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while transport.connect().is_err() {
        assert!(Instant::now() < deadline, "server never came up");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn test_credentials_are_rejected_when_server_has_no_auth_db() {
    let port = free_port();
    spawn_server(port, None);

    connect_when_up(&mut client(port));

    assert!(
        client_with_auth(port, Some(("alice", "secret"))).connect().is_err(),
        "credentials the server cannot verify must be refused"
    );
}

#[test]
fn test_unknown_credentials_are_rejected_when_server_has_auth_db() {
    use argon2::{Argon2, password_hash::PasswordHasher};

    let hash = Argon2::default().hash_password(b"secret").expect("hash").to_string();
    let port = free_port();
    spawn_server(port, Some(AuthDb::from([("alice".to_string(), hash)])));

    connect_when_up(&mut client_with_auth(port, Some(("alice", "secret"))));

    assert!(client_with_auth(port, Some(("alice", "wrong"))).connect().is_err());
    assert!(client_with_auth(port, Some(("mallory", "secret"))).connect().is_err());
    assert!(client(port).connect().is_err(), "anonymous peers must be refused");
}

#[test]
fn test_undecodable_frame_ends_the_session() {
    let port = free_port();
    std::thread::spawn(move || {
        ws_server::run(
            ServerCfg {
                listen: format!("127.0.0.1:{port}"),
                tls: None,
                auth: None,
                idle_timeout: ws_server::DEFAULT_IDLE_TIMEOUT,
            },
            |_peer| TestHandler::default(),
        )
    });

    let mut transport = client(port);
    let deadline = Instant::now() + Duration::from_secs(5);
    while transport.connect().is_err() {
        assert!(Instant::now() < deadline, "server never came up");
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(recv(&mut transport).is_some(), "greeting");

    transport.send(b"not a netcom frame").expect("send garbage");

    // Both ends agreed on the protocol version, so an undecodable frame is a bug: the server
    // ends the session.
    let deadline = Instant::now() + Duration::from_secs(5);
    while transport.is_connected() {
        assert!(Instant::now() < deadline, "session must end after an undecodable frame");
        let _ = transport.receive();
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Reports what the session loop tells it, and asks to close the session once the peer spoke.
struct ClosingHandler {
    events: std::sync::mpsc::Sender<String>,
    close: bool,
}

impl ConnectionHandler for ClosingHandler {
    fn on_connected(&mut self, _peer: &str, identity: Option<&str>) {
        if let Some(identity) = identity {
            let _ = self.events.send(format!("identity:{identity}"));
        }
    }

    fn on_message(&mut self, _msg: NetcomMessage, _out: &mut Vec<NetcomMessage>) {
        self.close = true;
    }

    fn should_close(&mut self) -> bool {
        self.close
    }

    fn on_disconnected(&mut self, end: &SessionEnd) {
        let _ = self.events.send(format!("disconnected: {end}"));
    }
}

#[test]
fn test_authenticated_identity_is_reported_and_handler_can_close_the_session() {
    use argon2::{Argon2, password_hash::PasswordHasher};

    let hash = Argon2::default().hash_password(b"secret").expect("hash").to_string();
    let port = free_port();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        ws_server::run(
            ServerCfg {
                listen: format!("127.0.0.1:{port}"),
                tls: None,
                auth: Some(Arc::new(AuthDb::from([("alice".to_string(), hash)]))),
                idle_timeout: ws_server::DEFAULT_IDLE_TIMEOUT,
            },
            move |_peer| ClosingHandler {
                events: tx.clone(),
                close: false,
            },
        )
    });

    let mut transport = client_with_auth(port, Some(("alice", "secret")));
    connect_when_up(&mut transport);
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), "identity:alice");

    transport
        .send(&ControlCodecBitcode.encode(&NetcomMessage::Request(NetcomRequest::GetCapabilities { handle: 1 })))
        .expect("send");
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap(),
        "disconnected: closed by this server"
    );
}

#[test]
fn test_silent_peer_is_dropped_after_the_idle_timeout() {
    let port = free_port();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        ws_server::run(
            ServerCfg {
                listen: format!("127.0.0.1:{port}"),
                tls: None,
                auth: None,
                idle_timeout: Duration::from_secs(1),
            },
            move |_peer| ClosingHandler {
                events: tx.clone(),
                close: false,
            },
        )
    });

    // Connected, but never sends anything (its first heartbeat ping is 10 s away).
    let mut transport = client(port);
    connect_when_up(&mut transport);

    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap(), "disconnected: no traffic for 1s");
}
