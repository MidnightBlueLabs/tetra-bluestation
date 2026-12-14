//! Runs the virtual base station binary against a Brew endpoint and checks that it announces its
//! virtual subscribers on connect, takes up calls from the backend, and withdraws the subscribers
//! on a graceful shutdown. Also checks that a netcom endpoint sees those subscribers and calls.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tetra_netcom::brew_server::{self, BrewFrame, BrewServerCfg};
use tetra_netcom::common::error::NetErrorType;
use tetra_netcom::hash_password;
use tetra_netcom::protocols::brew::codec::{self, parse_brew_message};
use tetra_netcom::protocols::brew::protocol::*;
use tetra_netcom::protocols::netcom::codec::NetcomMessage;
use tetra_netcom::protocols::netcom::node::{NodeCapabilities, NodeType};
use tetra_netcom::protocols::netcom::request::NetcomRequest;
use tetra_netcom::protocols::netcom::response::NetcomResponse;
use tetra_netcom::protocols::netcom::telemetry::{CallKind, TelemetryEvent, TelemetryEventType};
use tetra_netcom::ws_server::{self, ConnectionHandler, ServerCfg};
use uuid::Uuid;

/// Subscriber messages as (type, issi, sorted groups), in order of arrival
type Log = Arc<Mutex<Vec<(u8, u32, Vec<u32>)>>>;

/// Call control messages received from the base station, as (call state, session)
type Calls = Arc<Mutex<Vec<(u8, Uuid)>>>;

/// Messages queued for the endpoint to send to the base station
type Outbox = Arc<Mutex<Vec<Vec<u8>>>>;

/// The backend side of the test: records what the base station sends, sends what is queued
#[derive(Clone, Default)]
struct Endpoint {
    log: Log,
    calls: Calls,
    outbox: Outbox,
}

impl Endpoint {
    fn send(&self, data: Vec<u8>) {
        self.outbox.lock().unwrap().push(data);
    }
}

impl ConnectionHandler<BrewFrame> for Endpoint {
    fn on_message(&mut self, msg: BrewFrame, _out: &mut Vec<BrewFrame>) {
        match parse_brew_message(&msg.0) {
            Ok(BrewMessage::Subscriber(mut sub)) => {
                sub.groups.sort_unstable();
                self.log.lock().unwrap().push((sub.msg_type, sub.number, sub.groups));
            }
            Ok(BrewMessage::CallControl(cc)) => self.calls.lock().unwrap().push((cc.call_state, cc.identifier)),
            _ => {}
        }
    }

    fn poll(&mut self, out: &mut Vec<BrewFrame>) {
        out.extend(self.outbox.lock().unwrap().drain(..).map(BrewFrame));
    }
}

/// A netcom endpoint, such as the control service, that the base station connects to. Answers
/// the base station's capability check, sends what is queued and reports everything else.
#[derive(Clone)]
struct Dashboard {
    outbox: Arc<Mutex<Vec<NetcomMessage>>>,
    received: crossbeam_channel::Sender<NetcomMessage>,
}

impl ConnectionHandler for Dashboard {
    fn on_message(&mut self, msg: NetcomMessage, out: &mut Vec<NetcomMessage>) {
        if let NetcomMessage::Request(NetcomRequest::GetCapabilities { handle }) = msg {
            let capabilities = NodeCapabilities {
                node_type: NodeType::Control,
                version: String::new(),
                boot_id: 1,
                allowed_requests: Vec::new(),
                allowed_telemetry: Vec::new(),
            };
            out.push(NetcomMessage::Response(NetcomResponse::Capabilities { handle, capabilities }));
        } else {
            let _ = self.received.send(msg);
        }
    }

    fn poll(&mut self, out: &mut Vec<NetcomMessage>) {
        out.append(&mut self.outbox.lock().unwrap());
    }
}

/// The test side of a [`Dashboard`]
struct DashboardClient {
    outbox: Arc<Mutex<Vec<NetcomMessage>>>,
    received: crossbeam_channel::Receiver<NetcomMessage>,
}

impl DashboardClient {
    fn request(&self, request: NetcomRequest) -> NetcomResponse {
        let handle = request.get_handle();
        self.outbox.lock().unwrap().push(NetcomMessage::Request(request));
        match self.next(|msg| matches!(msg, NetcomMessage::Response(r) if r.get_handle() == handle)) {
            NetcomMessage::Response(response) => response,
            _ => unreachable!(),
        }
    }

    fn telemetry(&self) -> TelemetryEvent {
        match self.next(|msg| matches!(msg, NetcomMessage::Telemetry(_))) {
            NetcomMessage::Telemetry(event) => event,
            _ => unreachable!(),
        }
    }

    /// The next received message that matches, skipping the others
    fn next(&self, wanted: impl Fn(&NetcomMessage) -> bool) -> NetcomMessage {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let msg = self.received.recv_timeout(left).expect("dashboard received nothing in time");
            if wanted(&msg) {
                return msg;
            }
        }
    }
}

fn start_dashboard() -> (u16, DashboardClient) {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let (tx, rx) = crossbeam_channel::unbounded();
    let dashboard = Dashboard {
        outbox: Arc::default(),
        received: tx,
    };
    let client = DashboardClient {
        outbox: dashboard.outbox.clone(),
        received: rx,
    };
    std::thread::spawn(move || {
        ws_server::run(
            ServerCfg {
                listen: format!("127.0.0.1:{port}"),
                tls: None,
                auth: None,
                idle_timeout: ws_server::DEFAULT_IDLE_TIMEOUT,
            },
            move |_| dashboard.clone(),
        )
    });
    (port, client)
}

struct VirtualBs {
    child: Child,
    dir: std::path::PathBuf,
    /// Log output of the base station
    output: Arc<Mutex<String>>,
}

impl VirtualBs {
    fn wait_for_output(&self, needle: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.output.lock().unwrap().contains(needle) {
            assert!(
                Instant::now() < deadline,
                "no '{needle}' in output:\n{}",
                self.output.lock().unwrap()
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

impl Drop for VirtualBs {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn start_endpoint() -> (u16, Endpoint) {
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let endpoint = Endpoint::default();
    let auth = Arc::new([("1000001".to_string(), hash_password("pw"))].into());
    let handler = endpoint.clone();
    std::thread::spawn(move || {
        brew_server::run(
            BrewServerCfg {
                listen: format!("127.0.0.1:{port}"),
                tls: None,
                auth,
                idle_timeout: Duration::from_secs(30),
                dtmf_signalling: false,
            },
            move |_| handler.clone(),
        )
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "endpoint never came up");
        std::thread::sleep(Duration::from_millis(20));
    }
    (port, endpoint)
}

fn start_virtual_bs(port: u16) -> VirtualBs {
    start_virtual_bs_with(port, "")
}

/// Start the base station with extra config sections
fn start_virtual_bs_with(port: u16, extra_config: &str) -> VirtualBs {
    start_virtual_bs_configured(port, "", extra_config)
}

/// Start the base station with extra top-level keys and extra config sections
fn start_virtual_bs_configured(port: u16, top_level: &str, extra_config: &str) -> VirtualBs {
    let dir = std::env::temp_dir().join(format!("bs-virtual-e2e-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let config = dir.join("bs-virtual.toml");
    std::fs::write(
        &config,
        format!(
            "{top_level}subscribers = [[1000101, [92, 91]], [1000102, []]]\n\
             [brew]\nhost = \"127.0.0.1\"\nport = {port}\ntls = false\nusername = \"1000001\"\npassword = \"pw\"\n{extra_config}"
        ),
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_bluestation-bs-virtual"))
        .arg(&config)
        .stdout(Stdio::piped())
        .spawn()
        .expect("start virtual base station");
    let output = Arc::new(Mutex::new(String::new()));
    let sink = output.clone();
    let stdout = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            let mut out = sink.lock().unwrap();
            out.push_str(&line);
            out.push('\n');
        }
    });
    VirtualBs { child, dir, output }
}

fn announced() -> BTreeMap<u32, BTreeSet<(u8, Vec<u32>)>> {
    BTreeMap::from([
        (
            1000101,
            BTreeSet::from([(BREW_SUBSCRIBER_REGISTER, vec![]), (BREW_SUBSCRIBER_AFFILIATE, vec![91, 92])]),
        ),
        (1000102, BTreeSet::from([(BREW_SUBSCRIBER_REGISTER, vec![])])),
    ])
}

/// The distinct subscriber messages of the given types per ISSI, with their groups
fn summarize(log: &Log, msg_types: &[u8]) -> BTreeMap<u32, BTreeSet<(u8, Vec<u32>)>> {
    let mut out: BTreeMap<u32, BTreeSet<(u8, Vec<u32>)>> = BTreeMap::new();
    for (msg_type, issi, groups) in log.lock().unwrap().iter() {
        if msg_types.contains(msg_type) {
            out.entry(*issi).or_default().insert((*msg_type, groups.clone()));
        }
    }
    out
}

fn wait_for(log: &Log, msg_types: &[u8], expected: &BTreeMap<u32, BTreeSet<(u8, Vec<u32>)>>) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let seen = summarize(log, msg_types);
        if &seen == expected {
            return;
        }
        assert!(Instant::now() < deadline, "expected {expected:?}, got {seen:?}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(unix)]
#[test]
fn test_subscribers_are_announced_and_withdrawn() {
    let (port, endpoint) = start_endpoint();
    let log = &endpoint.log;
    let mut bs = start_virtual_bs(port);

    wait_for(log, &[BREW_SUBSCRIBER_REGISTER, BREW_SUBSCRIBER_AFFILIATE], &announced());

    // Ctrl+C shuts the stack down gracefully, withdrawing the subscribers
    let status = Command::new("kill").arg("-INT").arg(bs.child.id().to_string()).status().unwrap();
    assert!(status.success());
    let withdraw = [BREW_SUBSCRIBER_DEAFFILIATE, BREW_SUBSCRIBER_DEREGISTER];
    wait_for(
        log,
        &withdraw,
        &BTreeMap::from([
            (
                1000101,
                BTreeSet::from([(BREW_SUBSCRIBER_DEAFFILIATE, vec![91, 92]), (BREW_SUBSCRIBER_DEREGISTER, vec![])]),
            ),
            (1000102, BTreeSet::from([(BREW_SUBSCRIBER_DEREGISTER, vec![])])),
        ]),
    );

    let deadline = Instant::now() + Duration::from_secs(10);
    let exit = loop {
        if let Some(exit) = bs.child.try_wait().unwrap() {
            break exit;
        }
        assert!(Instant::now() < deadline, "virtual base station did not exit");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(exit.success(), "exit status {exit}");
}

#[cfg(unix)]
#[test]
fn test_calls_from_the_backend_are_taken_up() {
    let (port, endpoint) = start_endpoint();
    let bs = start_virtual_bs(port);
    wait_for(&endpoint.log, &[BREW_SUBSCRIBER_REGISTER, BREW_SUBSCRIBER_AFFILIATE], &announced());

    // A group call on a group with a virtual member becomes a call in the cell
    let group = Uuid::new_v4();
    endpoint.send(codec::build_group_tx(&group, 2000001, 91, 0, 0));
    for _ in 0..5 {
        endpoint.send(codec::build_voice_frame(&group, 288, &[0; 36]));
    }
    bs.wait_for_output("CMCE: starting NEW network call");
    endpoint.send(codec::build_group_idle(&group, 0));
    bs.wait_for_output("CMCE: network call ended");

    // An individual call to a virtual subscriber rings and is picked up at once by default
    let call = Uuid::new_v4();
    endpoint.send(codec::build_setup_request(&call, &individual_call(1000102, 1)));
    for state in [CALL_STATE_SETUP_ACCEPT, CALL_STATE_CALL_ALERT, CALL_STATE_CONNECT_REQUEST] {
        wait_for_call(&endpoint, state, call);
    }
    endpoint.send(codec::build_connect_confirm(&call, 0, 0));
    for _ in 0..5 {
        endpoint.send(codec::build_voice_frame(&call, 288, &[0; 36]));
    }
    bs.wait_for_output("terminated individual call_id=");
    endpoint.send(codec::build_call_release(&call, 1));
    bs.wait_for_output("virtual radio 1000102: released call_id=");

    let output = bs.output.lock().unwrap();
    assert!(
        !output.contains("not found for"),
        "a message went to an entity that is not loaded:\n{output}"
    );
}

/// A call from 2000001 to `destination`; `method` 1 is on/off hook, 0 direct set-up signalling
fn individual_call(destination: u32, method: u8) -> BrewCircularCall {
    BrewCircularCall {
        source: 2000001,
        destination,
        number: String::new(),
        priority: 0,
        service: 0,
        mode: 0,
        duplex: 1,
        method,
        communication: 0,
        grant: 0,
        permission: 0,
        timeout: 0,
        ownership: 1,
        queued: 0,
    }
}

/// Wait until the base station sent the call state on the session, returning when it was seen
fn wait_for_call(endpoint: &Endpoint, state: u8, session: Uuid) -> Instant {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !endpoint.calls.lock().unwrap().contains(&(state, session)) {
        assert!(
            Instant::now() < deadline,
            "no call state {state} for {session}, got {:?}",
            endpoint.calls.lock().unwrap()
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    Instant::now()
}

fn has_call(endpoint: &Endpoint, state: u8, session: Uuid) -> bool {
    endpoint.calls.lock().unwrap().contains(&(state, session))
}

#[cfg(unix)]
#[test]
fn test_individual_calls_are_picked_up_after_the_delay() {
    let (port, endpoint) = start_endpoint();
    let bs = start_virtual_bs_configured(port, "incoming_private_call_pickup_delay = 1.5\n", "");
    wait_for(&endpoint.log, &[BREW_SUBSCRIBER_REGISTER, BREW_SUBSCRIBER_AFFILIATE], &announced());

    // On/off hook: the radio rings at once and picks up after the delay
    let call = Uuid::new_v4();
    endpoint.send(codec::build_setup_request(&call, &individual_call(1000101, 1)));
    let ringing = wait_for_call(&endpoint, CALL_STATE_CALL_ALERT, call);
    let answered = wait_for_call(&endpoint, CALL_STATE_CONNECT_REQUEST, call);
    let rang = answered - ringing;
    assert!(rang >= Duration::from_millis(1300), "picked up after {rang:?}");
    endpoint.send(codec::build_connect_confirm(&call, 0, 0));
    endpoint.send(codec::build_call_release(&call, 1));

    // A call cleared while ringing is not picked up
    let cancelled = Uuid::new_v4();
    endpoint.send(codec::build_setup_request(&cancelled, &individual_call(1000102, 1)));
    wait_for_call(&endpoint, CALL_STATE_CALL_ALERT, cancelled);
    endpoint.send(codec::build_call_release(&cancelled, 1));
    bs.wait_for_output("cleared while ringing");
    std::thread::sleep(Duration::from_secs(2));
    assert!(!has_call(&endpoint, CALL_STATE_CONNECT_REQUEST, cancelled));

    // Direct set-up involves no user, so the radio connects at once without ringing
    let direct = Uuid::new_v4();
    let sent = Instant::now();
    endpoint.send(codec::build_setup_request(&direct, &individual_call(1000102, 0)));
    let answered = wait_for_call(&endpoint, CALL_STATE_CONNECT_REQUEST, direct);
    assert!(
        answered - sent < Duration::from_millis(1300),
        "answered after {:?}",
        answered - sent
    );
    assert!(!has_call(&endpoint, CALL_STATE_CALL_ALERT, direct));
    endpoint.send(codec::build_call_release(&direct, 1));
}

#[cfg(unix)]
#[test]
fn test_netcom_reports_subscribers_and_calls() {
    let (brew_port, endpoint) = start_endpoint();
    let (netcom_port, dashboard) = start_dashboard();
    let _bs = start_virtual_bs_with(
        brew_port,
        &format!(
            "[[netcom]]\nhost = \"127.0.0.1\"\nport = {netcom_port}\n\
             authorizations = [\"Telemetry\", \"ControlSendSds\"]\n"
        ),
    );
    wait_for(&endpoint.log, &[BREW_SUBSCRIBER_REGISTER, BREW_SUBSCRIBER_AFFILIATE], &announced());

    let subscribe = NetcomRequest::TelemetrySubscribe {
        handle: 1,
        kinds: vec![TelemetryEventType::CallState, TelemetryEventType::MsState],
    };
    assert!(matches!(dashboard.request(subscribe), NetcomResponse::Ok { handle: 1 }));

    // The configured subscribers are the registered radios
    let NetcomResponse::MsStates { mses, .. } = dashboard.request(NetcomRequest::GetMsStates { handle: 2 }) else {
        panic!("expected MsStates");
    };
    let mses: Vec<(u32, Vec<u32>)> = mses.into_iter().map(|ms| (ms.issi, ms.attached_groups)).collect();
    assert_eq!(mses, vec![(1000101, vec![91, 92]), (1000102, vec![])]);

    // SDS could not reach the subscribers without an air interface, so it is refused
    let sds = NetcomRequest::SendSds {
        handle: 3,
        source_ssi: 2000001,
        dest_ssi: 1000101,
        dest_is_group: false,
        len_bits: 8,
        payload: vec![0],
    };
    let response = dashboard.request(sds);
    assert!(
        matches!(
            response,
            NetcomResponse::Error {
                error: NetErrorType::InvalidCommand(_),
                ..
            }
        ),
        "{response:?}"
    );

    let NetcomResponse::CallStates { calls, .. } = dashboard.request(NetcomRequest::GetCallStates { handle: 4 }) else {
        panic!("expected CallStates");
    };
    assert!(calls.is_empty());

    // A group call from the backend is reported while it lasts
    let group = Uuid::new_v4();
    endpoint.send(codec::build_group_tx(&group, 2000001, 91, 0, 0));
    for _ in 0..5 {
        endpoint.send(codec::build_voice_frame(&group, 288, &[0; 36]));
    }
    let TelemetryEvent::CallStarted { call } = dashboard.telemetry() else {
        panic!("expected CallStarted");
    };
    assert_eq!((call.kind, call.callee), (CallKind::Group, 91));
    let NetcomResponse::CallStates { calls, .. } = dashboard.request(NetcomRequest::GetCallStates { handle: 5 }) else {
        panic!("expected CallStates");
    };
    assert_eq!(calls.iter().map(|c| c.call_id).collect::<Vec<_>>(), vec![call.call_id]);

    endpoint.send(codec::build_group_idle(&group, 0));
    loop {
        if let TelemetryEvent::CallEnded { call_id, .. } = dashboard.telemetry() {
            assert_eq!(call_id, call.call_id);
            break;
        }
    }
    let NetcomResponse::CallStates { calls, .. } = dashboard.request(NetcomRequest::GetCallStates { handle: 6 }) else {
        panic!("expected CallStates");
    };
    assert!(calls.is_empty());
}
