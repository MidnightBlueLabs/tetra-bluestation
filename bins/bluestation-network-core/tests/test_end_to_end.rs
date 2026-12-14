//! Runs the network core binary and connects two base stations to it with the base station's
//! own Brew client transport, then exercises SDS, group call and individual call routing.

use std::net::TcpListener;
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use tetra_netcom::hash_password;
use tetra_netcom::protocols::brew::codec;
use tetra_netcom::protocols::brew::protocol::*;
use tetra_netcom::transports::NetworkTransport;
use tetra_netcom::transports::websocket::{WebSocketTransport, WebSocketTransportConfig};
use uuid::Uuid;

struct Core {
    child: Child,
    dir: std::path::PathBuf,
}

impl Drop for Core {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn start_core() -> (Core, u16) {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let dir = std::env::temp_dir().join(format!("network-core-e2e-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("core.toml");
    let clients = dir.join("clients.toml");
    std::fs::write(
        &config,
        format!("listen = \"127.0.0.1:{port}\"\nauthorized_clients_file = \"clients.toml\"\n"),
    )
    .unwrap();
    std::fs::write(
        &clients,
        format!(
            "[[client]]\nusername = \"1000001\"\npassword_hash = \"{}\"\nlabel = \"Site A\"\nnode_type = \"BaseStation\"\nauthorizations = [\"GroupCall\", \"IndividualCall\", \"Sds\"]\n\n\
             [[client]]\nusername = \"1000002\"\npassword_hash = \"{}\"\nlabel = \"Site B\"\nnode_type = \"BaseStation\"\nauthorizations = [\"GroupCall\", \"IndividualCall\", \"Sds\"]\n",
            hash_password("pw-a"),
            hash_password("pw-b")
        ),
    )
    .unwrap();

    let child = Command::new(env!("CARGO_BIN_EXE_bluestation-network-core"))
        .arg(&config)
        .spawn()
        .expect("start core");
    let core = Core { child, dir };

    let deadline = Instant::now() + Duration::from_secs(10);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "core never came up");
        std::thread::sleep(Duration::from_millis(50));
    }
    (core, port)
}

/// A base station's Brew link, configured like `net_brew::websocket_transport_config`.
fn connect(port: u16, user: &str, password: &str, transparent_dtmf: bool) -> Bs {
    let mut extra_headers = vec![
        ("X-Brew-Version".to_string(), "0".to_string()),
        ("X-Brew-Mode".to_string(), "Basestation".to_string()),
    ];
    if transparent_dtmf {
        extra_headers.push((DTMF_SIGNALLING_HEADER.to_string(), "1".to_string()));
    }
    let mut t = WebSocketTransport::new(WebSocketTransportConfig {
        host: "127.0.0.1".to_string(),
        port,
        use_tls: false,
        digest_auth_credentials: None,
        endpoint_path: BREW_ENDPOINT_PATH.to_string(),
        subprotocol: Some(BREW_SUBPROTOCOL.to_string()),
        user_agent: "e2e".to_string(),
        extra_headers,
        heartbeat_interval: Duration::from_secs(10),
        heartbeat_timeout: Duration::from_secs(30),
        custom_root_certs: None,
        basic_auth_credentials: Some((user.to_string(), password.to_string().into())),
    });
    t.connect().expect("Brew connect");
    let mut bs = Bs {
        link: t,
        queue: Default::default(),
    };
    if transparent_dtmf {
        let BrewMessage::Service(capability) = bs.recv() else {
            panic!("expected core capability offer")
        };
        assert!(codec::is_dtmf_capability(&capability).unwrap());
        bs.send(&codec::build_dtmf_capability());
    }
    bs
}

/// A connected base station with a queue for messages received in one batch.
struct Bs {
    link: WebSocketTransport,
    queue: std::collections::VecDeque<Vec<u8>>,
}

impl Bs {
    fn send(&mut self, data: &[u8]) {
        self.link.send(data).unwrap();
    }

    fn recv(&mut self) -> BrewMessage {
        let deadline = Instant::now() + Duration::from_secs(5);
        while self.queue.is_empty() {
            self.queue.extend(self.link.receive());
            assert!(Instant::now() < deadline, "nothing received");
            std::thread::sleep(Duration::from_millis(5));
        }
        codec::parse_brew_message(&self.queue.pop_front().unwrap()).unwrap()
    }

    fn call_control(&mut self) -> BrewCallControlMessage {
        match self.recv() {
            BrewMessage::CallControl(cc) => cc,
            other => panic!("expected call control, got {other:?}"),
        }
    }

    fn frame(&mut self) -> BrewFrameMessage {
        match self.recv() {
            BrewMessage::Frame(f) => f,
            other => panic!("expected frame, got {other:?}"),
        }
    }
}

#[test]
fn test_two_base_stations_through_the_core() {
    for transparent_dtmf in [false, true] {
        exercise_two_base_stations(transparent_dtmf);
    }
}

fn exercise_two_base_stations(transparent_dtmf: bool) {
    let (_core, port) = start_core();
    let mut a = connect(port, "1000001", "pw-a", transparent_dtmf);
    let mut b = connect(port, "1000002", "pw-b", transparent_dtmf);

    a.send(&codec::build_subscriber_register(2001, &[]));
    a.send(&codec::build_subscriber_affiliate(2001, &[91]));
    b.send(&codec::build_subscriber_register(2002, &[]));
    b.send(&codec::build_subscriber_affiliate(2002, &[91]));
    std::thread::sleep(Duration::from_millis(200));

    // SDS A -> B, report relayed back
    let sds = Uuid::new_v4();
    a.send(&codec::build_short_transfer(&sds, 2001, 2002));
    a.send(&codec::build_sds_frame(&sds, 24, &[1, 2, 3]));
    let header = b.call_control();
    assert!(matches!(
        header.payload,
        BrewCallPayload::ShortTransfer {
            source: 2001,
            destination: 2002
        }
    ));
    let payload = b.frame();
    assert_eq!(
        (payload.frame_type, payload.data.as_slice()),
        (FRAME_TYPE_SDS_TRANSFER, [1, 2, 3].as_slice())
    );
    b.send(&codec::build_sds_report(&payload.identifier, 0));
    let report = a.frame();
    assert_eq!(
        (report.frame_type, report.identifier, report.data[0]),
        (FRAME_TYPE_SDS_REPORT, sds, 0)
    );

    // Group call from A reaches B with voice
    let talk = Uuid::new_v4();
    a.send(&codec::build_group_tx(&talk, 2001, 91, 0, 0));
    let tx = b.call_control();
    assert_eq!(tx.call_state, CALL_STATE_GROUP_TX);
    a.send(&codec::build_voice_frame(&talk, 288, &[7; 36]));
    let voice = b.frame();
    assert_eq!((voice.identifier, voice.data.len()), (tx.identifier, 36));
    a.send(&codec::build_group_idle(&talk, 0));
    let idle = b.call_control();
    assert_eq!((idle.call_state, idle.identifier), (CALL_STATE_GROUP_IDLE, tx.identifier));

    // Individual call B -> A, then A's base station drops: B is released
    let call = Uuid::new_v4();
    let request = BrewCircularCall {
        source: 2002,
        destination: 2001,
        number: String::new(),
        priority: 0,
        service: 0,
        mode: 0,
        duplex: 1,
        method: 1,
        communication: 0,
        grant: 0,
        permission: 0,
        timeout: 0,
        ownership: 1,
        queued: 0,
    };
    b.send(&codec::build_setup_request(&call, &request));
    let offered = a.call_control();
    assert_eq!(offered.call_state, CALL_STATE_SETUP_REQUEST);
    a.send(&codec::build_call_alert(&offered.identifier));
    assert_eq!(b.call_control().call_state, CALL_STATE_CALL_ALERT);
    a.send(&codec::build_connect_request(&offered.identifier, &request));
    assert_eq!(b.call_control().call_state, CALL_STATE_CONNECT_REQUEST);
    b.send(&codec::build_connect_confirm(&call, 0, 0));
    assert_eq!(a.call_control().call_state, CALL_STATE_CONNECT_CONFIRM);

    b.send(&codec::build_dtmf_frame(&call, 8, b"5"));
    let digit = a.frame();
    assert_eq!(
        (digit.identifier, digit.frame_type, digit.length_bits, digit.data),
        (offered.identifier, FRAME_TYPE_DTMF_DATA, 8, b"5".to_vec())
    );
    a.send(&codec::build_dtmf_frame(&offered.identifier, 8, b"#"));
    let digit = b.frame();
    assert_eq!(
        (digit.identifier, digit.frame_type, digit.length_bits, digit.data),
        (call, FRAME_TYPE_DTMF_DATA, 8, b"#".to_vec())
    );
    if transparent_dtmf {
        for (from_a, signal) in [
            (false, DtmfSignal::Start(b"55#".to_vec())),
            (false, DtmfSignal::End),
            (true, DtmfSignal::NotSupported),
            (true, DtmfSignal::Start(b"12".to_vec())),
            (true, DtmfSignal::End),
            (false, DtmfSignal::NotSubscribed),
        ] {
            let (frame, expected_session) = if from_a {
                a.send(&codec::build_dtmf_signalling(&offered.identifier, &signal).unwrap());
                (b.frame(), call)
            } else {
                b.send(&codec::build_dtmf_signalling(&call, &signal).unwrap());
                (a.frame(), offered.identifier)
            };
            assert_eq!(frame.identifier, expected_session);
            assert_eq!(codec::parse_dtmf_signalling(&frame).unwrap(), signal);
        }
    }

    a.link.disconnect();
    let released = b.call_control();
    assert_eq!((released.call_state, released.identifier), (CALL_STATE_CALL_RELEASE, call));
}
