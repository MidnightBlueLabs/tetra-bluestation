//! Netcom runtime for nodes without a radio stack, such as the subscriber service.
//!
//! [`NetcomClient::start`] connects to every configured `[[netcom]]` endpoint
//! through its own [`TransportWorker`], and runs a small loop that:
//! - fans telemetry out to the connected endpoints, both the periodic
//!   `SystemState` and whatever the node pushes into [`NetcomClient::telemetry`];
//! - keeps the connectivity table of its endpoints, answers `GetConnectivity`
//!   from it (together with the node's [`InboundSessions`]) and reports
//!   connection changes as `EndpointStateChanged` telemetry;
//! - answers the requests that reach it. The workers answer `GetCapabilities`
//!   and the subscription requests themselves and reject requests the node does
//!   not support or the peer is not authorized for. The runtime answers the rest
//!   with the node's [`RequestHandler`]s, such as its [`CustomHandlers`], and
//!   refuses anything they don't answer.
//!
//! Telemetry the peers push is not used by such nodes and is dropped.

use std::collections::HashSet;
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::common::error::NetErrorType;
use crate::protocols::netcom::NetcomAuthorization;
use crate::protocols::netcom::codec::NetcomMessage;
use crate::protocols::netcom::custom::CustomHandlers;
use crate::protocols::netcom::node::{NodeProfile, NodeType};
use crate::protocols::netcom::request::NetcomRequest;
use crate::protocols::netcom::request::NetcomRequestType;
use crate::protocols::netcom::response::NetcomResponse;
use crate::protocols::netcom::telemetry::{EndpointKind, EndpointState, EndpointStatus, TelemetryEvent, TelemetryEventType};
use crate::transports::NetworkTransport;
use crate::transports::websocket::WebSocketTransport;
use crossbeam_channel::{Receiver, Select, Sender, bounded, unbounded};

use crate::client::config::{CfgNetcom, build_control_ws_config};
use crate::client::connectivity;
use crate::client::inbound::InboundSessions;
use crate::client::system_state::SystemStateTimer;
use crate::client::telemetry::{TelemetrySink, TelemetrySource, telemetry_channel};
use crate::client::worker::{TransportId, TransportWorker, WorkerEvent, WorkerInbound};
use crate::client::{NetcomShutdown, TELEMETRY_QUEUE_CAPACITY, TELEMETRY_SYSINFO_INTERVAL};

/// Upper bound on how long the loop waits before re-checking the timer.
const IDLE_WAIT: Duration = Duration::from_millis(500);

/// Handle to a running netcom client.
pub struct NetcomClient {
    telemetry: TelemetrySink,
    inbound: InboundSessions,
    thread: JoinHandle<()>,
    shutdown: NetcomShutdown,
}

/// Answers requests a node handles itself on its [`NetcomClient`] connections. Runs on the
/// client's thread, so it must answer without blocking for long.
pub trait RequestHandler: Send + Sync {
    /// Requests this handler answers, added to the node's profile.
    fn supported_requests(&self) -> Vec<NetcomRequestType>;

    /// Telemetry the node pushes into [`NetcomClient::telemetry`] for this handler, added to
    /// the node's profile.
    fn supported_telemetry(&self) -> Vec<TelemetryEventType> {
        Vec::new()
    }

    /// The answer to `request` from a peer granted `authorizations`, or None if this handler
    /// does not answer it. The peer's authorization for the request was already checked.
    fn answer(&self, request: &NetcomRequest, authorizations: &HashSet<NetcomAuthorization>) -> Option<NetcomResponse>;
}

impl RequestHandler for CustomHandlers {
    fn supported_requests(&self) -> Vec<NetcomRequestType> {
        match self.is_empty() {
            true => Vec::new(),
            false => vec![NetcomRequestType::CustomRequest],
        }
    }

    fn answer(&self, request: &NetcomRequest, _authorizations: &HashSet<NetcomAuthorization>) -> Option<NetcomResponse> {
        CustomHandlers::answer(self, request)
    }
}

/// Profile of a node whose netcom connections only serve capabilities, connectivity,
/// `SystemState` and the node's custom telemetry. The client adds what its
/// [`RequestHandler`]s support.
pub fn service_profile(node_type: NodeType) -> NodeProfile {
    NodeProfile {
        node_type,
        supported_requests: vec![
            NetcomRequestType::GetCapabilities,
            NetcomRequestType::TelemetrySubscribe,
            NetcomRequestType::TelemetryUnsubscribe,
            NetcomRequestType::TelemetryUnsubscribeAll,
            NetcomRequestType::GetConnectivity,
        ],
        supported_telemetry: vec![
            TelemetryEventType::SystemState,
            TelemetryEventType::Connectivity,
            TelemetryEventType::Custom,
        ],
    }
}

/// One endpoint of a [`NetcomClient`]: its transport, and what the client reports about it.
pub struct ClientEndpoint<T> {
    /// Username the client authenticates with, if any
    pub username: Option<String>,
    pub tls: bool,
    pub transport: T,
    /// Authorizations granted to the peer
    pub authorizations: HashSet<NetcomAuthorization>,
}

impl NetcomClient {
    /// Start a client with [`service_profile`] for a service's `[[netcom]]` endpoints, or None
    /// if there are none. Such a service sends no queries, so a configured `usage` is ignored.
    /// `handlers` answer the requests of peers authorized for them, e.g. the service's
    /// [`CustomHandlers`]; pass none if the service has none.
    pub fn start_service(endpoints: &[CfgNetcom], node_type: NodeType, handlers: Vec<Arc<dyn RequestHandler>>) -> Option<Self> {
        if endpoints.is_empty() {
            return None;
        }
        for ep in endpoints.iter().filter(|ep| !ep.usage.is_empty()) {
            tracing::warn!(
                "netcom {}:{}: `usage` has no effect on a {:?}, ignoring",
                ep.host,
                ep.port,
                node_type
            );
        }
        let addresses: Vec<String> = endpoints.iter().map(|ep| format!("{}:{}", ep.host, ep.port)).collect();
        tracing::info!("netcom: connecting to {}", addresses.join(", "));
        Some(Self::start(endpoints, service_profile(node_type), handlers))
    }

    /// Connect to the given endpoints on behalf of a node with the given profile, extended with
    /// what `handlers` support, answering requests with `handlers`.
    pub fn start(endpoints: &[CfgNetcom], profile: NodeProfile, handlers: Vec<Arc<dyn RequestHandler>>) -> Self {
        let transports = endpoints
            .iter()
            .map(|ep| ClientEndpoint {
                username: ep.username(),
                tls: ep.use_tls,
                transport: WebSocketTransport::new(build_control_ws_config(ep)),
                authorizations: ep.authorizations.clone(),
            })
            .collect();
        Self::start_with_transports(transports, profile, handlers)
    }

    /// Like [`Self::start`], with the given transports.
    pub fn start_with_transports<T>(
        transports: Vec<ClientEndpoint<T>>,
        mut profile: NodeProfile,
        handlers: Vec<Arc<dyn RequestHandler>>,
    ) -> Self
    where
        T: NetworkTransport + 'static,
    {
        for handler in &handlers {
            for request in handler.supported_requests() {
                if !profile.supports(request) {
                    profile.supported_requests.push(request);
                }
            }
            for kind in handler.supported_telemetry() {
                if !profile.supports_telemetry(kind) {
                    profile.supported_telemetry.push(kind);
                }
            }
        }
        let (telemetry, telemetry_source) = telemetry_channel();
        let registry = telemetry_source.registry();
        let profile = Arc::new(profile);
        let (worker_tx, worker_rx) = unbounded::<WorkerInbound>();
        let shutdown = NetcomShutdown::default();

        let mut contexts = Vec::with_capacity(transports.len());
        for (id, endpoint) in transports.into_iter().enumerate() {
            let ClientEndpoint {
                username,
                tls,
                transport,
                authorizations,
            } = endpoint;
            // Services do not route queries by usage, so they report none.
            let status = connectivity::initial_status(
                EndpointKind::Netcom,
                transport.get_endpoint_str(),
                username,
                tls,
                &HashSet::new(),
                &authorizations,
            );
            let peer_authorizations = authorizations.clone();
            let (outbound_tx, outbound_rx) = unbounded::<NetcomMessage>();
            let (telemetry_tx, telemetry_rx) = bounded::<TelemetryEvent>(TELEMETRY_QUEUE_CAPACITY);
            let inbound_tx = worker_tx.clone();
            let profile = Arc::clone(&profile);
            let registry = Arc::clone(&registry);
            let worker_shutdown = shutdown.clone();
            shutdown.add_worker(thread::spawn(move || {
                TransportWorker::new(
                    id,
                    transport,
                    inbound_tx,
                    outbound_rx,
                    telemetry_rx,
                    authorizations,
                    profile,
                    registry,
                )
                .with_shutdown(&worker_shutdown)
                .run();
            }));
            contexts.push(PeerCtx {
                authorizations: peer_authorizations,
                outbound_tx,
                telemetry_tx,
                connected: false,
                status,
                capabilities_request: None,
            });
        }

        let inbound = InboundSessions::new(telemetry.clone());
        let runtime = ClientRuntime {
            peers: contexts,
            worker_rx,
            _worker_tx: worker_tx,
            telemetry_source,
            system_state: SystemStateTimer::new(TELEMETRY_SYSINFO_INTERVAL),
            inbound: inbound.clone(),
            handlers,
        };
        let thread = thread::spawn(move || runtime.run());
        Self {
            telemetry,
            inbound,
            thread,
            shutdown,
        }
    }

    /// Closes the endpoint connections, e.g. at shutdown; see [`NetcomShutdown`].
    pub fn shutdown(&self) -> NetcomShutdown {
        self.shutdown.clone()
    }

    /// Sink for the node's own telemetry events.
    pub fn telemetry(&self) -> TelemetrySink {
        self.telemetry.clone()
    }

    /// Where the node's servers record the peers connected to them.
    pub fn inbound(&self) -> InboundSessions {
        self.inbound.clone()
    }

    pub fn is_running(&self) -> bool {
        !self.thread.is_finished()
    }
}

/// Runtime-side view of one transport worker.
struct PeerCtx {
    /// What the peer is authorized for
    authorizations: HashSet<NetcomAuthorization>,
    outbound_tx: Sender<NetcomMessage>,
    telemetry_tx: Sender<TelemetryEvent>,
    connected: bool,
    /// Connectivity report of this endpoint
    status: EndpointStatus,
    /// When the `GetCapabilities` the connection is reported on was sent, until answered
    capabilities_request: Option<Instant>,
}

struct ClientRuntime {
    peers: Vec<PeerCtx>,
    worker_rx: Receiver<WorkerInbound>,
    /// Kept alive so `worker_rx` stays open even with zero transports.
    _worker_tx: Sender<WorkerInbound>,
    telemetry_source: TelemetrySource,
    system_state: SystemStateTimer,
    inbound: InboundSessions,
    handlers: Vec<Arc<dyn RequestHandler>>,
}

/// How long a new connection waits for the peer's capabilities before it is reported without.
const CAPABILITIES_TIMEOUT: Duration = Duration::from_secs(10);

/// Handle of the `GetCapabilities` request, the only request the runtime sends on a connection
const CAPABILITIES_HANDLE: u32 = 1;

impl ClientRuntime {
    fn run(mut self) {
        tracing::debug!("netcom client started with {} endpoint(s)", self.peers.len());
        loop {
            let timeout = IDLE_WAIT.min(self.system_state.time_until_due(Instant::now()));
            let (inbound, event) = {
                let mut sel = Select::new();
                let worker_idx = sel.recv(&self.worker_rx);
                sel.recv(self.telemetry_source.receiver());
                match sel.select_timeout(timeout) {
                    Ok(op) if op.index() == worker_idx => (op.recv(&self.worker_rx).ok(), None),
                    // The node's sink lives in `NetcomClient`; it never closes while the node runs.
                    Ok(op) => (None, op.recv(self.telemetry_source.receiver()).ok()),
                    Err(_) => (None, None),
                }
            };
            if let Some(inbound) = inbound {
                self.handle_worker(inbound);
            }
            if let Some(event) = event {
                self.fan_out_telemetry(event);
            }
            self.maybe_emit_system_state();
            self.expire_capability_requests();
        }
    }

    /// Ask a freshly connected peer what it is, to report the connection with it.
    fn request_capabilities(&mut self, transport: TransportId) {
        if let Some(peer) = self.peers.get_mut(transport) {
            peer.capabilities_request = Some(Instant::now());
        }
        let handle = CAPABILITIES_HANDLE;
        self.send_to(transport, NetcomMessage::Request(NetcomRequest::GetCapabilities { handle }));
    }

    fn expire_capability_requests(&mut self) {
        for peer in &mut self.peers {
            if peer.capabilities_request.is_some_and(|sent| sent.elapsed() >= CAPABILITIES_TIMEOUT) {
                peer.capabilities_request = None;
                tracing::warn!(
                    "{}",
                    connectivity::connected_line(&peer.status, Err("no answer to GetCapabilities"))
                );
            }
        }
    }

    fn handle_worker(&mut self, inbound: WorkerInbound) {
        let WorkerInbound { transport, event } = inbound;
        match event {
            WorkerEvent::Connected => {
                self.set_state(transport, EndpointState::Connected);
                self.request_capabilities(transport);
            }
            WorkerEvent::Disconnected => self.set_state(transport, EndpointState::Disconnected),
            WorkerEvent::ProtocolMismatch => self.set_state(transport, EndpointState::ProtocolMismatch),
            WorkerEvent::Request(NetcomRequest::GetConnectivity { handle }) => {
                let netcom = connectivity::snapshot(self.peers.iter().map(|p| &p.status), transport);
                let resp = NetcomResponse::Connectivity {
                    handle,
                    brew: None,
                    netcom,
                    inbound: self.inbound.snapshot(),
                };
                self.send_to(transport, NetcomMessage::Response(resp));
            }
            WorkerEvent::Request(req) => {
                let authorizations = self.peers.get(transport).map(|p| &p.authorizations);
                let answer = authorizations.and_then(|a| self.handlers.iter().find_map(|h| h.answer(&req, a)));
                if let Some(resp) = answer {
                    self.send_to(transport, NetcomMessage::Response(resp));
                    return;
                }
                tracing::warn!(
                    "{}: refused {:?}: not supported by this node",
                    self.label(transport),
                    req.get_type()
                );
                let resp = NetcomResponse::Error {
                    handle: req.get_handle(),
                    error: NetErrorType::InvalidCommand(format!("{:?} is not supported by this node", req.get_type())),
                };
                self.send_to(transport, NetcomMessage::Response(resp));
            }
            WorkerEvent::Response(resp) => self.on_response(transport, resp),
            WorkerEvent::Telemetry(event) => {
                tracing::debug!("{}: ignoring {:?} telemetry", self.label(transport), event.get_type());
            }
        }
    }

    fn on_response(&mut self, transport: TransportId, resp: NetcomResponse) {
        let Some(peer) = self.peers.get_mut(transport) else {
            return;
        };
        if peer.capabilities_request.is_none() || resp.get_handle() != CAPABILITIES_HANDLE {
            tracing::warn!("{}: unsolicited response {:?}", self.label(transport), resp);
            return;
        }
        peer.capabilities_request = None;
        match resp {
            NetcomResponse::Capabilities { capabilities, .. } => {
                tracing::info!("{}", connectivity::connected_line(&peer.status, Ok(&capabilities)));
            }
            NetcomResponse::Error { error, .. } => {
                tracing::warn!("{}", connectivity::connected_line(&peer.status, Err(&error.description())));
            }
            other => {
                let why = format!("unexpected answer to GetCapabilities: {other:?}");
                tracing::warn!("{}", connectivity::connected_line(&peer.status, Err(&why)));
            }
        }
    }

    fn label(&self, transport: TransportId) -> String {
        self.peers
            .get(transport)
            .map(|p| connectivity::endpoint_label(p.status.kind, &p.status.address))
            .unwrap_or_else(|| format!("netcom endpoint {transport}"))
    }

    /// Record a transport's new connection state and report it to every other endpoint.
    fn set_state(&mut self, transport: TransportId, state: EndpointState) {
        let Some(peer) = self.peers.get_mut(transport) else {
            return;
        };
        peer.connected = state == EndpointState::Connected;
        if !peer.connected {
            peer.capabilities_request = None;
        }
        let Some(endpoint) = connectivity::transition(&mut peer.status, state) else {
            return;
        };
        if self.telemetry_source.registry().has_subscribers(TelemetryEventType::Connectivity) {
            let event = TelemetryEvent::EndpointStateChanged { endpoint };
            for (_, peer) in self.peers.iter().enumerate().filter(|(id, p)| *id != transport && p.connected) {
                if peer.telemetry_tx.try_send(event.clone()).is_err() {
                    tracing::debug!(
                        "{}: telemetry queue full, connectivity change dropped",
                        connectivity::endpoint_label(peer.status.kind, &peer.status.address)
                    );
                }
            }
        }
    }

    fn send_to(&self, transport: TransportId, msg: NetcomMessage) {
        if let Some(peer) = self.peers.get(transport)
            && peer.connected
        {
            let _ = peer.outbound_tx.send(msg);
        }
    }

    fn fan_out_telemetry(&self, event: TelemetryEvent) {
        for peer in self.peers.iter().filter(|p| p.connected) {
            // Bounded on purpose: a stalled endpoint must not back-pressure the node.
            let _ = peer.telemetry_tx.try_send(event.clone());
        }
    }

    fn maybe_emit_system_state(&mut self) {
        if !self.system_state.poll_due(Instant::now()) {
            return;
        }
        if self.telemetry_source.registry().has_subscribers(TelemetryEventType::SystemState) {
            let sample = self.system_state.sample(None);
            self.fan_out_telemetry(TelemetryEvent::SystemState(sample));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;
    use crate::protocols::netcom::telemetry::EndpointState;

    struct Fixture {
        runtime: ClientRuntime,
        outbound_rx: Receiver<NetcomMessage>,
        telemetry_rx: Receiver<TelemetryEvent>,
        others: Vec<(Receiver<NetcomMessage>, Receiver<TelemetryEvent>)>,
    }

    fn peer(label: &str) -> (PeerCtx, Receiver<NetcomMessage>, Receiver<TelemetryEvent>) {
        let (outbound_tx, outbound_rx) = unbounded();
        let (telemetry_tx, telemetry_rx) = bounded(16);
        let mut status = connectivity::initial_status(
            EndpointKind::Netcom,
            format!("{label}:1"),
            None,
            false,
            &HashSet::new(),
            &HashSet::new(),
        );
        connectivity::transition(&mut status, EndpointState::Connected);
        let ctx = PeerCtx {
            authorizations: HashSet::new(),
            outbound_tx,
            telemetry_tx,
            connected: true,
            status,
            capabilities_request: None,
        };
        (ctx, outbound_rx, telemetry_rx)
    }

    /// A runtime with connected peer `a`, plus the given others.
    fn fixture_with(others: &[&str]) -> Fixture {
        let (telemetry, telemetry_source) = telemetry_channel();
        let (worker_tx, worker_rx) = unbounded();
        let (first, outbound_rx, telemetry_rx) = peer("a");
        let mut peers = vec![first];
        let mut other_rx = Vec::new();
        for label in others {
            let (ctx, out, tel) = peer(label);
            peers.push(ctx);
            other_rx.push((out, tel));
        }
        Fixture {
            runtime: ClientRuntime {
                peers,
                worker_rx,
                _worker_tx: worker_tx,
                telemetry_source,
                system_state: SystemStateTimer::new(TELEMETRY_SYSINFO_INTERVAL),
                inbound: InboundSessions::new(telemetry),
                handlers: Vec::new(),
            },
            outbound_rx,
            telemetry_rx,
            others: other_rx,
        }
    }

    fn fixture() -> Fixture {
        fixture_with(&[])
    }

    fn subscribe(f: &Fixture, kind: TelemetryEventType) {
        let slot = f.runtime.telemetry_source.registry().register();
        slot.store(kind.bit(), Ordering::Relaxed);
        f.runtime.telemetry_source.registry().republish();
    }

    #[test]
    fn test_connectivity_is_answered_and_changes_are_reported() {
        let mut f = fixture_with(&["b"]);
        f.runtime.inbound.connected(EndpointKind::Brew, Some("1000001"), "10.0.0.9:4000");
        f.runtime.handle_worker(WorkerInbound {
            transport: 1,
            event: WorkerEvent::Request(NetcomRequest::GetConnectivity { handle: 4 }),
        });
        let (b_out, b_tel) = &f.others[0];
        match b_out.try_recv().unwrap() {
            NetcomMessage::Response(NetcomResponse::Connectivity {
                handle: 4,
                brew: None,
                netcom,
                inbound,
            }) => {
                let summary: Vec<_> = netcom.iter().map(|e| (e.address.as_str(), e.state, e.is_requester)).collect();
                assert_eq!(
                    summary,
                    vec![("a:1", EndpointState::Connected, false), ("b:1", EndpointState::Connected, true)]
                );
                assert_eq!(inbound.len(), 1);
                assert_eq!(inbound[0].username.as_deref(), Some("1000001"));
            }
            other => panic!("unexpected {other:?}"),
        }

        subscribe(&f, TelemetryEventType::Connectivity);
        f.runtime.handle_worker(WorkerInbound {
            transport: 0,
            event: WorkerEvent::Disconnected,
        });
        match b_tel.try_recv().unwrap() {
            TelemetryEvent::EndpointStateChanged { endpoint } => {
                assert_eq!((endpoint.address.as_str(), endpoint.state), ("a:1", EndpointState::Disconnected));
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(f.telemetry_rx.try_recv().is_err(), "not reported to the endpoint that changed");
    }

    #[test]
    fn test_service_profile_offers_connectivity() {
        let profile = service_profile(NodeType::NetworkCore);
        assert!(profile.supports(NetcomRequestType::GetConnectivity));
        assert!(profile.supports_telemetry(TelemetryEventType::Connectivity));
    }

    #[test]
    fn test_system_state_without_tdma_time_when_due_and_subscribed() {
        let mut f = fixture();
        f.runtime.system_state = SystemStateTimer::with_first_due(TELEMETRY_SYSINFO_INTERVAL, Instant::now());
        f.runtime.maybe_emit_system_state();
        assert!(f.telemetry_rx.try_recv().is_err(), "nobody subscribed");

        subscribe(&f, TelemetryEventType::SystemState);
        f.runtime.maybe_emit_system_state();
        assert!(f.telemetry_rx.try_recv().is_err(), "not due yet");

        f.runtime.system_state = SystemStateTimer::with_first_due(TELEMETRY_SYSINFO_INTERVAL, Instant::now());
        f.runtime.maybe_emit_system_state();
        match f.telemetry_rx.try_recv().unwrap() {
            TelemetryEvent::SystemState(state) => assert_eq!(state.tdma_time, None),
            other => panic!("unexpected {:?}", other),
        }
    }

    #[test]
    fn test_requests_reaching_the_runtime_are_refused() {
        let mut f = fixture();
        f.runtime.handle_worker(WorkerInbound {
            transport: 0,
            event: WorkerEvent::Request(NetcomRequest::GetCallStates { handle: 9 }),
        });
        assert!(matches!(
            f.outbound_rx.try_recv().unwrap(),
            NetcomMessage::Response(NetcomResponse::Error {
                handle: 9,
                error: NetErrorType::InvalidCommand(_)
            })
        ));
    }

    #[test]
    fn test_custom_requests_are_answered_by_the_handlers() {
        let mut f = fixture();
        let mut custom = CustomHandlers::new();
        custom.register_raw("test.echo/1", |raw_data| Ok(raw_data.to_uppercase()));
        f.runtime.handlers.push(Arc::new(custom));
        for (handle, kind) in [(3, "test.echo/1"), (4, "test.other/1")] {
            let req = NetcomRequest::CustomRequest {
                handle,
                kind: kind.into(),
                raw_data: "hi".into(),
            };
            f.runtime.handle_worker(WorkerInbound {
                transport: 0,
                event: WorkerEvent::Request(req),
            });
        }
        let NetcomMessage::Response(resp) = f.outbound_rx.try_recv().unwrap() else {
            panic!("expected a response");
        };
        assert_eq!((resp.get_handle(), resp.as_custom()), (3, Some(("test.echo/1", "HI"))));
        assert!(matches!(
            f.outbound_rx.try_recv().unwrap(),
            NetcomMessage::Response(NetcomResponse::Error {
                handle: 4,
                error: NetErrorType::InvalidArgument(_)
            })
        ));
    }

    #[test]
    fn test_telemetry_only_reaches_connected_endpoints() {
        let mut f = fixture();
        f.runtime.fan_out_telemetry(TelemetryEvent::MsDeregistration { issi: 1 });
        assert!(f.telemetry_rx.try_recv().is_ok());

        f.runtime.handle_worker(WorkerInbound {
            transport: 0,
            event: WorkerEvent::Disconnected,
        });
        f.runtime.fan_out_telemetry(TelemetryEvent::MsDeregistration { issi: 2 });
        assert!(f.telemetry_rx.try_recv().is_err());
    }
}
