//! Per-transport worker thread.
//!
//! A worker is a pure I/O pump for one [`NetworkTransport`]. It owns only
//! connection-local state — the authorization set and the telemetry
//! subscription set — and never talks to a `TetraEntity` directly; all entity
//! traffic is handed to the broker, which owns the entity channels and the
//! handle translation tables.
//!
//! Inbound: decode [`NetcomMessage`]s. Requests are checked against the peer's
//! authorizations and the node's supported set; the netcom-local ones
//! (`GetCapabilities`, `Telemetry*`) terminate here and everything else goes to
//! the broker as a [`WorkerInbound`], as do responses to the broker's requests.
//!
//! Outbound: send whatever the broker addressed to this worker, plus the
//! telemetry events matching the current subscription set.
//!
//! On every (re)connect the worker clears its connection-local state and tells
//! the broker to purge the correlation entries belonging to this transport, so
//! a reconnect never resurrects stale handles.

use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Select, Sender};

use crate::common::error::NetErrorType;
use crate::protocols::netcom::codec::{ControlCodecBitcode, NetcomMessage};
use crate::protocols::netcom::node::NodeProfile;
use crate::protocols::netcom::telemetry::{EndpointKind, TelemetryEvent, TelemetryEventType};
use crate::protocols::netcom::{NETCOM_SUBPROTOCOL, NetcomAuthorization, request::NetcomRequest, response::NetcomResponse};
use crate::transports::{NetworkError, NetworkTransport};

use crate::client::connectivity::endpoint_label;
use crate::client::telemetry::SubscriptionRegistry;
use crate::client::{NetcomShutdown, format_duration};

const POLL_TIMEOUT: Duration = Duration::from_millis(100);
const RECONNECT_DELAY: Duration = Duration::from_secs(15);

/// Index of a transport within the broker's transport table.
pub type TransportId = usize;

/// Something a worker needs the broker to act on.
#[derive(Debug)]
pub enum WorkerEvent {
    /// The transport (re)connected. Any correlation state for this transport
    /// is stale and must be purged.
    Connected,
    /// The transport lost its connection. Same purge, plus the broker stops
    /// selecting this transport for outbound queries. Also sent when an endpoint that
    /// refused our protocol version becomes unreachable altogether.
    Disconnected,
    /// The endpoint refused our protocol version. Sent again only when the endpoint's
    /// version changes. The worker keeps retrying.
    ProtocolMismatch,
    /// A request from the peer, for the broker to route.
    Request(NetcomRequest),
    /// An answer to a request the broker issued on this transport.
    Response(NetcomResponse),
    /// Telemetry the peer pushed, for the broker to route.
    Telemetry(TelemetryEvent),
}

/// A [`WorkerEvent`] tagged with its originating transport.
#[derive(Debug)]
pub struct WorkerInbound {
    pub transport: TransportId,
    pub event: WorkerEvent,
}

pub struct TransportWorker<T: NetworkTransport> {
    id: TransportId,
    transport: T,

    /// Shared with every other worker; the broker is the single consumer.
    inbound_tx: Sender<WorkerInbound>,
    /// Messages the broker addressed specifically to this transport.
    outbound_rx: Receiver<NetcomMessage>,
    /// Telemetry fan-out. Bounded: the broker drops rather than blocks.
    tele_rx: Receiver<TelemetryEvent>,

    /// What the peer is authorized for
    authorizations: HashSet<NetcomAuthorization>,
    /// What this node supports
    profile: Arc<NodeProfile>,
    subscriptions: HashSet<TelemetryEventType>,
    /// Per-worker slot in the shared [`SubscriptionRegistry`]. Republished
    /// whenever `subscriptions` changes so entity-side producers can query a
    /// lock-free aggregated subscriber bitmap.
    sub_slot: Arc<AtomicU64>,
    sub_registry: Arc<SubscriptionRegistry>,

    /// `netcom host:port`, prefixing every log line about this connection
    label: String,
    connected: bool,
    connected_at: Option<Instant>,
    last_connect_attempt: Option<Instant>,
    /// The connection failure last reported, while connecting keeps failing
    last_failure: Option<NetworkError>,
    /// Tells the worker to close its connection and end
    shutdown: NetcomShutdown,
}

impl<T: NetworkTransport> TransportWorker<T> {
    pub fn new(
        id: TransportId,
        transport: T,
        inbound_tx: Sender<WorkerInbound>,
        outbound_rx: Receiver<NetcomMessage>,
        tele_rx: Receiver<TelemetryEvent>,
        authorizations: HashSet<NetcomAuthorization>,
        profile: Arc<NodeProfile>,
        sub_registry: Arc<SubscriptionRegistry>,
    ) -> Self {
        let sub_slot = sub_registry.register();
        let label = endpoint_label(EndpointKind::Netcom, &transport.get_endpoint_str());
        Self {
            id,
            transport,
            inbound_tx,
            outbound_rx,
            tele_rx,
            authorizations,
            profile,
            subscriptions: HashSet::new(),
            sub_slot,
            sub_registry,
            label,
            connected: false,
            connected_at: None,
            last_connect_attempt: None,
            last_failure: None,
            shutdown: NetcomShutdown::default(),
        }
    }

    /// Close the connection and end when `shutdown` is closed.
    pub fn with_shutdown(mut self, shutdown: &NetcomShutdown) -> Self {
        self.shutdown = shutdown.clone();
        self
    }

    pub fn run(&mut self) {
        tracing::debug!("{}: worker {} started", self.label, self.id);
        self.try_connect();

        loop {
            if self.shutdown.is_requested() {
                self.close();
                return;
            }
            if self.connected {
                self.poll_network();
                self.pump_outbound();
            } else {
                std::thread::sleep(POLL_TIMEOUT);
            }

            if self.connected && !self.transport.is_connected() {
                let reason = self.transport.take_disconnect_reason();
                self.mark_disconnected(reason.as_deref().unwrap_or("connection lost"));
            }

            if !self.connected && self.last_connect_attempt.is_none_or(|last| last.elapsed() >= RECONNECT_DELAY) {
                self.try_connect();
            }
        }
    }

    /// Wait briefly for one outbound item and send it. Returns on timeout so
    /// the caller can re-check the connection.
    fn pump_outbound(&mut self) {
        enum Picked {
            Outbound(NetcomMessage),
            Telemetry(TelemetryEvent),
        }

        let picked = {
            let mut sel = Select::new();
            let out_idx = sel.recv(&self.outbound_rx);
            let tele_idx = sel.recv(&self.tele_rx);
            match sel.select_timeout(POLL_TIMEOUT) {
                Ok(op) => {
                    let idx = op.index();
                    if idx == out_idx {
                        op.recv(&self.outbound_rx).ok().map(Picked::Outbound)
                    } else if idx == tele_idx {
                        op.recv(&self.tele_rx).ok().map(Picked::Telemetry)
                    } else {
                        None
                    }
                }
                Err(_timeout) => None,
            }
        };

        match picked {
            Some(Picked::Outbound(msg)) => self.send_outbound(msg),
            Some(Picked::Telemetry(ev)) => self.maybe_send_telemetry(ev),
            None => {}
        }
    }

    fn poll_network(&mut self) {
        let codec = ControlCodecBitcode;
        for frame in self.transport.receive() {
            match codec.decode(&frame) {
                Ok(NetcomMessage::Request(req)) => self.handle_inbound_request(req),
                Ok(NetcomMessage::Response(resp)) => self.emit(WorkerEvent::Response(resp)),
                // Both ends agreed on the protocol version, so this is a bug: drop the link.
                Err(e) => {
                    tracing::error!("{}: undecodable frame ({} bytes): {}", self.label, frame.len(), e);
                    self.mark_disconnected("undecodable frame");
                    return;
                }
                Ok(NetcomMessage::Telemetry(event)) => self.emit(WorkerEvent::Telemetry(event)),
            }
        }
    }

    fn handle_inbound_request(&mut self, req: NetcomRequest) {
        let handle = req.get_handle();
        tracing::debug!("{}: request {:?}", self.label, req);

        if let Some(required) = req.authorization()
            && !self.authorizations.contains(&required)
        {
            tracing::warn!("{}: refused {:?}: the peer lacks {:?}", self.label, req.get_type(), required);
            self.reply_error(handle, NetErrorType::Unauthorized);
            return;
        }
        if !self.profile.supports(req.get_type()) {
            tracing::warn!("{}: refused {:?}: not supported by this node", self.label, req.get_type());
            let reason = format!("{:?} is not supported by this node", req.get_type());
            self.reply_error(handle, NetErrorType::InvalidCommand(reason));
            return;
        }

        match req {
            NetcomRequest::GetCapabilities { handle } => {
                let capabilities = self.profile.capabilities_for(&self.authorizations);
                self.send_outbound(NetcomMessage::Response(NetcomResponse::Capabilities { handle, capabilities }));
            }
            NetcomRequest::TelemetrySubscribe { handle, kinds } => {
                if let Some(kind) = kinds.iter().find(|k| !self.profile.supports_telemetry(**k)) {
                    let reason = format!("telemetry {:?} is not supported by this node", kind);
                    self.reply_error(handle, NetErrorType::InvalidArgument(reason));
                    return;
                }
                if let Some(kind) = kinds.iter().find(|k| !self.authorizations.contains(&k.authorization())) {
                    tracing::warn!(
                        "{}: refused {:?} telemetry: the peer lacks {:?}",
                        self.label,
                        kind,
                        kind.authorization()
                    );
                    self.reply_error(handle, NetErrorType::Unauthorized);
                    return;
                }
                self.subscriptions.extend(kinds);
                self.republish_subscriptions();
                self.send_outbound(NetcomMessage::Response(NetcomResponse::Ok { handle }));
            }
            NetcomRequest::TelemetryUnsubscribe { handle, kinds } => {
                for k in &kinds {
                    self.subscriptions.remove(k);
                }
                self.republish_subscriptions();
                self.send_outbound(NetcomMessage::Response(NetcomResponse::Ok { handle }));
            }
            NetcomRequest::TelemetryUnsubscribeAll { handle } => {
                self.subscriptions.clear();
                self.republish_subscriptions();
                self.send_outbound(NetcomMessage::Response(NetcomResponse::Ok { handle }));
            }
            routed => self.emit(WorkerEvent::Request(routed)),
        }
    }

    fn reply_error(&mut self, handle: u32, error: NetErrorType) {
        self.send_outbound(NetcomMessage::Response(NetcomResponse::Error { handle, error }));
    }

    fn emit(&self, event: WorkerEvent) {
        if self.inbound_tx.send(WorkerInbound { transport: self.id, event }).is_err() {
            tracing::error!("{}: broker channel closed, worker {} is orphaned", self.label, self.id);
        }
    }

    /// Publish the worker's current subscription set into the shared registry
    /// so entity-side producers can cheaply skip event construction when no
    /// transport is listening.
    fn republish_subscriptions(&self) {
        let bits = self.subscriptions.iter().fold(0u64, |acc, kind| acc | kind.bit());
        self.sub_slot.store(bits, Ordering::Relaxed);
        self.sub_registry.republish();
        tracing::debug!("{}: peer subscribed to {:?}", self.label, self.subscriptions);
    }

    fn maybe_send_telemetry(&mut self, event: TelemetryEvent) {
        if !self.subscriptions.contains(&event.get_type()) {
            return;
        }
        self.send_outbound(NetcomMessage::Telemetry(event.for_peer(&self.authorizations)));
    }

    fn send_outbound(&mut self, msg: NetcomMessage) {
        if !self.connected {
            return;
        }
        let payload = ControlCodecBitcode.encode(&msg);
        if let Err(e) = self.transport.send(&payload) {
            self.mark_disconnected(&e.to_string());
        }
    }

    /// Close the connection at shutdown, so that the peer sees a WebSocket close.
    fn close(&mut self) {
        if !self.connected {
            return;
        }
        self.transport.disconnect();
        self.connected = false;
        let up = self.connected_at.take().map(|at| format_duration(at.elapsed()));
        tracing::info!("{}: closed after {}, shutting down", self.label, up.as_deref().unwrap_or("?"));
    }

    /// Close what is left of the connection and report its loss, in the one line about it.
    fn mark_disconnected(&mut self, reason: &str) {
        self.transport.disconnect();
        let up = self.connected_at.take().map(|at| format_duration(at.elapsed()));
        tracing::warn!(
            "{}: disconnected after {}: {}; reconnecting every {}",
            self.label,
            up.as_deref().unwrap_or("?"),
            reason,
            format_duration(RECONNECT_DELAY)
        );
        self.connected = false;
        self.reset_connection_state();
        self.emit(WorkerEvent::Disconnected);
    }

    /// Drop everything that only made sense for the connection that just
    /// ended: subscriptions, queued telemetry and queued outbound messages.
    fn reset_connection_state(&mut self) {
        self.subscriptions.clear();
        self.republish_subscriptions();
        while self.tele_rx.try_recv().is_ok() {}
        while self.outbound_rx.try_recv().is_ok() {}
    }

    fn try_connect(&mut self) {
        self.last_connect_attempt = Some(Instant::now());
        let error = match self.transport.connect() {
            // The broker reports the connection once it knows what the peer is.
            Ok(()) => {
                tracing::debug!("{}: connected", self.label);
                self.reset_connection_state();
                self.connected = true;
                self.connected_at = Some(Instant::now());
                self.last_failure = None;
                self.emit(WorkerEvent::Connected);
                return;
            }
            Err(error) => error,
        };
        if self.last_failure.as_ref() == Some(&error) {
            tracing::debug!("{}: still failing: {}", self.label, error);
            return;
        }
        let retry = format_duration(RECONNECT_DELAY);
        if let NetworkError::SubprotocolMismatch { remote } = &error {
            tracing::warn!(
                "{}: refused, it speaks {} and this node {}; retrying every {} until they match",
                self.label,
                remote.as_deref().unwrap_or("an unknown protocol"),
                NETCOM_SUBPROTOCOL,
                retry
            );
            self.emit(WorkerEvent::ProtocolMismatch);
        } else {
            tracing::warn!("{}: unreachable: {}; retrying every {}", self.label, error, retry);
            if matches!(self.last_failure, Some(NetworkError::SubprotocolMismatch { .. })) {
                self.emit(WorkerEvent::Disconnected);
            }
        }
        self.last_failure = Some(error);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::transports::mock::MockTransport;
    use crossbeam_channel::{bounded, unbounded};

    fn all_authorizations() -> HashSet<NetcomAuthorization> {
        [
            NetcomAuthorization::ControlSendSds,
            NetcomAuthorization::ControlLst,
            NetcomAuthorization::Telemetry,
            NetcomAuthorization::MsAuthQuery,
            NetcomAuthorization::SubscriberProvisioningQuery,
            NetcomAuthorization::CckQuery,
        ]
        .into_iter()
        .collect()
    }

    struct Harness {
        worker: TransportWorker<MockTransport>,
        inbound_rx: Receiver<WorkerInbound>,
        outbound_tx: Sender<NetcomMessage>,
        tele_tx: Sender<TelemetryEvent>,
    }

    fn build(authorizations: HashSet<NetcomAuthorization>) -> Harness {
        build_with_profile(authorizations, test_profile())
    }

    /// A base station-like node.
    fn test_profile() -> NodeProfile {
        use crate::protocols::netcom::node::NodeType;
        use crate::protocols::netcom::request::NetcomRequestType;
        NodeProfile {
            node_type: NodeType::BaseStation,
            supported_requests: vec![
                NetcomRequestType::GetCapabilities,
                NetcomRequestType::TelemetrySubscribe,
                NetcomRequestType::TelemetryUnsubscribe,
                NetcomRequestType::TelemetryUnsubscribeAll,
                NetcomRequestType::SendSds,
                NetcomRequestType::ControlLst,
                NetcomRequestType::GetCallStates,
            ],
            supported_telemetry: vec![TelemetryEventType::MsState, TelemetryEventType::CallState],
        }
    }

    fn build_with_profile(authorizations: HashSet<NetcomAuthorization>, profile: NodeProfile) -> Harness {
        let (inbound_tx, inbound_rx) = unbounded::<WorkerInbound>();
        let (outbound_tx, outbound_rx) = unbounded::<NetcomMessage>();
        let (tele_tx, tele_rx) = bounded::<TelemetryEvent>(64);
        let worker = TransportWorker::new(
            7,
            MockTransport::new(),
            inbound_tx,
            outbound_rx,
            tele_rx,
            authorizations,
            Arc::new(profile),
            Arc::new(SubscriptionRegistry::new()),
        );
        Harness {
            worker,
            inbound_rx,
            outbound_tx,
            tele_tx,
        }
    }

    fn push(worker: &mut TransportWorker<MockTransport>, msg: NetcomMessage) {
        worker.transport.push_inbound(ControlCodecBitcode.encode(&msg));
    }

    fn sent(worker: &TransportWorker<MockTransport>) -> Vec<NetcomMessage> {
        worker
            .transport
            .sent_payloads()
            .iter()
            .map(|p| ControlCodecBitcode.decode(p).unwrap())
            .collect()
    }

    #[test]
    fn test_subscribe_filters_telemetry_by_kind() {
        let mut h = build(all_authorizations());
        h.worker.try_connect();

        push(
            &mut h.worker,
            NetcomMessage::Request(NetcomRequest::TelemetrySubscribe {
                handle: 1,
                kinds: vec![TelemetryEventType::MsState],
            }),
        );
        h.worker.poll_network();

        assert!(h.worker.sub_registry.has_subscribers(TelemetryEventType::MsState));
        assert!(!h.worker.sub_registry.has_subscribers(TelemetryEventType::CallState));
        assert!(matches!(
            sent(&h.worker)[0],
            NetcomMessage::Response(NetcomResponse::Ok { handle: 1 })
        ));

        h.worker.maybe_send_telemetry(TelemetryEvent::MsDeregistration { issi: 42 });
        assert_eq!(h.worker.transport.sent_payloads().len(), 2);
        h.worker.maybe_send_telemetry(TelemetryEvent::CallEnded {
            call_id: 42,
            duration_ms: 0,
        });
        assert_eq!(h.worker.transport.sent_payloads().len(), 2, "unsubscribed kind must not be sent");
    }

    #[test]
    fn test_entity_bound_command_is_handed_to_broker_untouched() {
        let mut h = build(all_authorizations());
        h.worker.try_connect();
        assert!(matches!(h.inbound_rx.try_recv().unwrap().event, WorkerEvent::Connected));

        push(
            &mut h.worker,
            NetcomMessage::Request(NetcomRequest::ControlLst {
                handle: 7,
                enter_lst: true,
            }),
        );
        h.worker.poll_network();

        let got = h.inbound_rx.try_recv().expect("broker should receive the command");
        assert_eq!(got.transport, 7);
        match got.event {
            WorkerEvent::Request(NetcomRequest::ControlLst { handle, enter_lst }) => {
                assert_eq!(handle, 7, "worker must not rewrite handles");
                assert!(enter_lst);
            }
            other => panic!("unexpected event {:?}", other),
        }
        assert!(h.worker.transport.sent_payloads().is_empty(), "no local reply expected");
    }

    #[test]
    fn test_query_response_is_handed_to_broker() {
        let mut h = build(all_authorizations());
        h.worker.try_connect();
        let _ = h.inbound_rx.try_recv();

        push(
            &mut h.worker,
            NetcomMessage::Response(NetcomResponse::AuthAuthorizeMs {
                handle: 3,
                is_authorized: true,
                auth_data: None,
            }),
        );
        h.worker.poll_network();

        assert!(matches!(
            h.inbound_rx.try_recv().unwrap().event,
            WorkerEvent::Response(NetcomResponse::AuthAuthorizeMs {
                handle: 3,
                is_authorized: true,
                auth_data: None,
            })
        ));
    }

    #[test]
    fn test_unauthorized_command_is_rejected_locally() {
        let mut h = build([NetcomAuthorization::ControlSendSds].into_iter().collect());
        h.worker.try_connect();
        let _ = h.inbound_rx.try_recv();

        push(
            &mut h.worker,
            NetcomMessage::Request(NetcomRequest::ControlLst {
                handle: 55,
                enter_lst: false,
            }),
        );
        h.worker.poll_network();

        assert!(h.inbound_rx.try_recv().is_err(), "unauthorized command must not reach the broker");
        match &sent(&h.worker)[0] {
            NetcomMessage::Response(NetcomResponse::Error { handle, error }) => {
                assert_eq!(*handle, 55);
                assert_eq!(*error, NetErrorType::Unauthorized);
            }
            other => panic!("expected Error response, got {:?}", other),
        }
    }

    #[test]
    fn test_undecodable_frame_disconnects() {
        let mut h = build(all_authorizations());
        h.worker.try_connect();
        let _ = h.inbound_rx.try_recv();
        h.worker.transport.push_inbound(b"not a netcom frame".to_vec());
        h.worker.poll_network();
        assert!(!h.worker.connected);
        assert!(!h.worker.transport.is_connected());
        assert!(matches!(h.inbound_rx.try_recv().unwrap().event, WorkerEvent::Disconnected));
    }

    #[test]
    fn test_protocol_mismatch_is_reported_once_per_remote_version() {
        let mut h = build(all_authorizations());
        let refuse = |h: &mut Harness, remote: &str| {
            let remote = Some(remote.to_string());
            h.worker.transport.fail_next_connect(NetworkError::SubprotocolMismatch { remote });
            h.worker.try_connect();
        };
        let mismatch_reported = |h: &Harness| matches!(h.inbound_rx.try_recv().map(|i| i.event), Ok(WorkerEvent::ProtocolMismatch));

        refuse(&mut h, "v9");
        assert!(mismatch_reported(&h));
        refuse(&mut h, "v9");
        assert!(h.inbound_rx.try_recv().is_err(), "unchanged mismatch reported again");
        refuse(&mut h, "v10");
        assert!(mismatch_reported(&h));

        // The endpoint going away altogether ends the mismatch
        let unreachable = NetworkError::ConnectionFailed("refused".into());
        h.worker.transport.fail_next_connect(unreachable);
        h.worker.try_connect();
        assert!(matches!(h.inbound_rx.try_recv().unwrap().event, WorkerEvent::Disconnected));

        // Once the remote runs our version, the connection recovers
        refuse(&mut h, "v10");
        assert!(mismatch_reported(&h));
        h.worker.try_connect();
        assert!(h.worker.connected);
        assert!(matches!(h.inbound_rx.try_recv().unwrap().event, WorkerEvent::Connected));
    }

    #[test]
    fn test_reconnect_purges_connection_state_and_notifies_broker() {
        let mut h = build(all_authorizations());
        h.worker.try_connect();
        let _ = h.inbound_rx.try_recv();

        push(
            &mut h.worker,
            NetcomMessage::Request(NetcomRequest::TelemetrySubscribe {
                handle: 1,
                kinds: vec![TelemetryEventType::MsState],
            }),
        );
        h.worker.poll_network();
        h.tele_tx.send(TelemetryEvent::MsDeregistration { issi: 1 }).unwrap();
        h.outbound_tx
            .send(NetcomMessage::Response(NetcomResponse::Ok { handle: 1 }))
            .unwrap();

        h.worker.transport.disconnect();
        h.worker.mark_disconnected("test");

        assert!(matches!(h.inbound_rx.try_recv().unwrap().event, WorkerEvent::Disconnected));
        assert!(h.worker.subscriptions.is_empty());
        assert!(!h.worker.sub_registry.has_subscribers(TelemetryEventType::MsState));
        assert!(h.worker.tele_rx.try_recv().is_err(), "stale telemetry must be dropped");
        assert!(h.worker.outbound_rx.try_recv().is_err(), "stale outbound must be dropped");

        h.worker.try_connect();
        assert!(matches!(h.inbound_rx.try_recv().unwrap().event, WorkerEvent::Connected));
    }

    #[test]
    fn test_send_while_disconnected_is_a_noop() {
        let mut h = build(all_authorizations());
        h.worker.send_outbound(NetcomMessage::Response(NetcomResponse::Ok { handle: 1 }));
        assert!(h.worker.transport.sent_payloads().is_empty());
    }

    fn request(h: &mut Harness, req: NetcomRequest) -> NetcomMessage {
        let before = h.worker.transport.sent_payloads().len();
        push(&mut h.worker, NetcomMessage::Request(req));
        h.worker.poll_network();
        let sent = sent(&h.worker);
        assert_eq!(sent.len(), before + 1, "exactly one answer");
        sent.into_iter().last().unwrap()
    }

    #[test]
    fn test_get_capabilities_reports_supported_and_authorized() {
        use crate::protocols::netcom::node::NodeType;
        use crate::protocols::netcom::request::NetcomRequestType;

        let mut h = build_with_profile([NetcomAuthorization::Telemetry].into_iter().collect(), test_profile());
        h.worker.try_connect();
        assert!(matches!(h.inbound_rx.try_recv().unwrap().event, WorkerEvent::Connected));

        match request(&mut h, NetcomRequest::GetCapabilities { handle: 4 }) {
            NetcomMessage::Response(NetcomResponse::Capabilities { handle, capabilities }) => {
                assert_eq!(handle, 4);
                assert_eq!(capabilities.node_type, NodeType::BaseStation);
                assert!(capabilities.allowed_requests.contains(&NetcomRequestType::GetCallStates));
                assert!(
                    !capabilities.allowed_requests.contains(&NetcomRequestType::SendSds),
                    "not authorized"
                );
                assert!(
                    !capabilities.allowed_requests.contains(&NetcomRequestType::ControlLst),
                    "not authorized"
                );
                assert!(capabilities.allowed_telemetry.contains(&TelemetryEventType::CallState));
            }
            other => panic!("unexpected {:?}", other),
        }
        assert!(h.inbound_rx.try_recv().is_err(), "answered by the worker");
    }

    #[test]
    fn test_unsupported_requests_and_telemetry_are_rejected() {
        let profile = NodeProfile {
            node_type: crate::protocols::netcom::node::NodeType::SubscriberService,
            supported_requests: vec![crate::protocols::netcom::request::NetcomRequestType::TelemetrySubscribe],
            supported_telemetry: vec![TelemetryEventType::SystemState],
        };
        let mut h = build_with_profile(all_authorizations(), profile);
        h.worker.try_connect();
        assert!(matches!(h.inbound_rx.try_recv().unwrap().event, WorkerEvent::Connected));

        assert!(matches!(
            request(&mut h, NetcomRequest::GetCallStates { handle: 1 }),
            NetcomMessage::Response(NetcomResponse::Error {
                handle: 1,
                error: NetErrorType::InvalidCommand(_)
            })
        ));
        assert!(matches!(
            request(
                &mut h,
                NetcomRequest::TelemetrySubscribe {
                    handle: 2,
                    kinds: vec![TelemetryEventType::SystemState, TelemetryEventType::CallState],
                }
            ),
            NetcomMessage::Response(NetcomResponse::Error {
                handle: 2,
                error: NetErrorType::InvalidArgument(_)
            })
        ));
        assert!(h.worker.subscriptions.is_empty(), "a rejected subscribe changes nothing");
        assert!(h.inbound_rx.try_recv().is_err());
    }

    #[test]
    fn test_subscriber_provisioning_telemetry_needs_its_authorization_and_hides_teis() {
        use crate::protocols::netcom::subscriber_provisioning::{Ms, SubscriberProvisioningChange, SubscriberProvisioningVersion};
        let profile = NodeProfile {
            node_type: crate::protocols::netcom::node::NodeType::SubscriberService,
            supported_requests: vec![crate::protocols::netcom::request::NetcomRequestType::TelemetrySubscribe],
            supported_telemetry: vec![TelemetryEventType::SubscriberProvisioning],
        };
        let subscribe = NetcomRequest::TelemetrySubscribe {
            handle: 1,
            kinds: vec![TelemetryEventType::SubscriberProvisioning],
        };
        let mut h = build_with_profile([NetcomAuthorization::Telemetry].into(), profile.clone());
        h.worker.try_connect();
        assert!(matches!(
            request(&mut h, subscribe.clone()),
            NetcomMessage::Response(NetcomResponse::Error {
                error: NetErrorType::Unauthorized,
                ..
            })
        ));

        let event = TelemetryEvent::SubscriberProvisioning {
            version: SubscriberProvisioningVersion {
                generation: 1,
                revision: 2,
            },
            change: Some(SubscriberProvisioningChange::PutMs(Ms {
                issi: 1,
                label: None,
                tei: Some(42),
                enabled: true,
                has_key: false,
                profiles: vec![1],
                aie_alg: None,
            })),
        };
        let tei_sent = |authorization| {
            let mut h = build_with_profile(
                [NetcomAuthorization::SubscriberProvisioningQuery, authorization].into(),
                profile.clone(),
            );
            h.worker.try_connect();
            assert!(matches!(
                request(&mut h, subscribe.clone()),
                NetcomMessage::Response(NetcomResponse::Ok { .. })
            ));
            h.worker.maybe_send_telemetry(event.clone());
            match sent(&h.worker).pop() {
                Some(NetcomMessage::Telemetry(TelemetryEvent::SubscriberProvisioning {
                    change: Some(SubscriberProvisioningChange::PutMs(ms)),
                    ..
                })) => ms.tei,
                other => panic!("unexpected {other:?}"),
            }
        };
        assert_eq!(tei_sent(NetcomAuthorization::Telemetry), None);
        assert_eq!(tei_sent(NetcomAuthorization::SubscriberProvisioningManage), Some(42));
    }
}
