//! End-to-end check of the client runtime against the shared endpoint server: a node started
//! with `NetcomClient` answers `GetCapabilities`, accepts a telemetry subscription, answers a
//! custom request and delivers only the subscribed telemetry over a real WebSocket.

use std::collections::HashSet;
use std::net::{TcpListener, TcpStream};
use std::time::{Duration, Instant};

use crossbeam_channel::{Sender, unbounded};
use tetra_netcom::client::config::CfgNetcom;
use tetra_netcom::client::runtime::NetcomClient;
use tetra_netcom::protocols::netcom::NetcomAuthorization;
use tetra_netcom::protocols::netcom::codec::NetcomMessage;
use tetra_netcom::protocols::netcom::custom::CustomHandlers;
use tetra_netcom::protocols::netcom::node::{NodeCapabilities, NodeProfile, NodeType};
use tetra_netcom::protocols::netcom::request::{NetcomRequest, NetcomRequestType};
use tetra_netcom::protocols::netcom::response::NetcomResponse;
use tetra_netcom::protocols::netcom::telemetry::{SystemState, TelemetryEvent, TelemetryEventType};
use tetra_netcom::ws_server::{self, ConnectionHandler, ServerCfg};

#[derive(Debug)]
enum Seen {
    Capabilities(NodeCapabilities),
    Subscribed,
    Custom(NetcomResponse),
    Telemetry(TelemetryEvent),
}

/// Plays the dashboard: asks for capabilities, subscribes to `SystemState`, then sends a
/// custom request.
struct Dashboard {
    report: Sender<Seen>,
    asked: bool,
}

impl ConnectionHandler for Dashboard {
    fn poll(&mut self, out: &mut Vec<NetcomMessage>) {
        if !self.asked {
            self.asked = true;
            out.push(NetcomMessage::Request(NetcomRequest::GetCapabilities { handle: 1 }));
        }
    }

    fn on_message(&mut self, msg: NetcomMessage, out: &mut Vec<NetcomMessage>) {
        let seen = match msg {
            // The client asks what we are, to report the connection
            NetcomMessage::Request(NetcomRequest::GetCapabilities { handle }) => {
                let capabilities = NodeProfile {
                    node_type: NodeType::Control,
                    supported_requests: vec![NetcomRequestType::GetCapabilities],
                    supported_telemetry: Vec::new(),
                }
                .capabilities_for(&HashSet::new());
                out.push(NetcomMessage::Response(NetcomResponse::Capabilities { handle, capabilities }));
                return;
            }
            NetcomMessage::Response(NetcomResponse::Capabilities { capabilities, .. }) => {
                out.push(NetcomMessage::Request(NetcomRequest::TelemetrySubscribe {
                    handle: 2,
                    kinds: vec![TelemetryEventType::SystemState],
                }));
                Seen::Capabilities(capabilities)
            }
            NetcomMessage::Response(NetcomResponse::Ok { handle: 2 }) => {
                out.push(NetcomMessage::Request(NetcomRequest::CustomRequest {
                    handle: 3,
                    kind: "test.echo/1".into(),
                    raw_data: "hello".into(),
                }));
                Seen::Subscribed
            }
            NetcomMessage::Response(resp) if resp.get_handle() == 3 => Seen::Custom(resp),
            NetcomMessage::Telemetry(event) => Seen::Telemetry(event),
            other => panic!("unexpected {other:?}"),
        };
        let _ = self.report.send(seen);
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn system_state() -> SystemState {
    SystemState {
        ts_unix_ms: 1,
        tdma_time: None,
        interval_ms: 5000,
        uptime_s: 1,
        proc_cpu_pct: 0.0,
        sys_cpu_pct: 0.0,
        load_avg: [0.0; 3],
        proc_rss_bytes: 0,
        mem_total_bytes: 0,
        mem_available_bytes: 0,
        subscriber_provisioning: None,
    }
}

#[test]
fn test_client_runtime_serves_capabilities_and_subscribed_telemetry() {
    let port = free_port();
    let (report_tx, report_rx) = unbounded();
    std::thread::spawn(move || {
        ws_server::run(
            ServerCfg {
                listen: format!("127.0.0.1:{port}"),
                tls: None,
                auth: None,
                idle_timeout: ws_server::DEFAULT_IDLE_TIMEOUT,
            },
            move |_peer| Dashboard {
                report: report_tx.clone(),
                asked: false,
            },
        )
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "server never came up");
        std::thread::sleep(Duration::from_millis(20));
    }

    let endpoint = CfgNetcom {
        host: "127.0.0.1".to_string(),
        port,
        use_tls: false,
        ca_cert: None,
        credentials: None,
        usage: HashSet::new(),
        authorizations: HashSet::from([NetcomAuthorization::Telemetry, NetcomAuthorization::CustomRequest]),
    };
    let profile = NodeProfile {
        node_type: NodeType::SubscriberService,
        supported_requests: vec![NetcomRequestType::GetCapabilities, NetcomRequestType::TelemetrySubscribe],
        supported_telemetry: vec![TelemetryEventType::SystemState],
    };
    let mut custom = CustomHandlers::new();
    custom.register_raw("test.echo/1", |raw_data| Ok(raw_data.to_uppercase()));
    let client = NetcomClient::start(&[endpoint], profile, vec![std::sync::Arc::new(custom)]);

    let next = || report_rx.recv_timeout(Duration::from_secs(5)).expect("dashboard saw nothing");
    match next() {
        Seen::Capabilities(caps) => {
            assert_eq!(caps.node_type, NodeType::SubscriberService);
            assert_eq!(caps.allowed_telemetry, vec![TelemetryEventType::SystemState]);
            assert!(
                caps.allowed_requests.contains(&NetcomRequestType::CustomRequest),
                "added for the handler"
            );
        }
        other => panic!("unexpected {other:?}"),
    }
    assert!(matches!(next(), Seen::Subscribed));
    match next() {
        Seen::Custom(resp) => assert_eq!(resp.as_custom(), Some(("test.echo/1", "HELLO"))),
        other => panic!("unexpected {other:?}"),
    }

    // Unsubscribed telemetry is filtered out; the subscribed kind gets through.
    client.telemetry().send(TelemetryEvent::CallEnded {
        call_id: 1,
        duration_ms: 0,
    });
    client.telemetry().send(TelemetryEvent::SystemState(system_state()));
    match next() {
        Seen::Telemetry(TelemetryEvent::SystemState(state)) => assert_eq!(state.tdma_time, None),
        other => panic!("unexpected {other:?}"),
    }
    assert!(client.is_running());
}
