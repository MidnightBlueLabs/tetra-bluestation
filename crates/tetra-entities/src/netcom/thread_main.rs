//! Netcom broker thread: the single point of contact between the stack's
//! [`TetraEntity`]s and the networked control endpoints.
//!
//! The broker owns every entity channel, the aggregate [`TelemetrySource`],
//! and the two correlation tables. Each transport gets a [`TransportWorker`]
//! thread that does nothing but encode, decode and reconnect; all routing and
//! handle translation happens here.
//!
//! Traffic flows, all of which may share one connection:
//!
//! - **Command** — remote → worker → broker → one entity → broker → the one
//!   transport that issued it. The remote's [`ExtHandle`] is replaced by a
//!   fresh [`IntHandle`] on the way in and restored on the way out, so two
//!   endpoints that happen to pick the same handle can never steal each
//!   other's response. A custom request goes to the entity its kind is routed
//!   to in the [`CustomRoutes`]; one of another kind is refused.
//! - **Query** — entity → broker → the first connected transport configured
//!   for the query's service usage → broker → the requesting entity. No retries.
//!   The entity's [`IntHandle`] is replaced by a fresh [`ExtHandle`] for the wire.
//! - **Telemetry** — entity → broker → every connected transport, filtered
//!   against each transport's subscription set by its worker. The broker also
//!   emits periodic `SystemState` telemetry and the connectivity of its own
//!   transports itself. It keeps the connectivity table of all endpoints,
//!   learning about the Brew link from the Brew entity's telemetry, and
//!   answers `GetConnectivity` from it.
//!
//! Every command and every query is answered exactly once: if no answer
//! arrives before the correlation entry expires, the broker synthesizes a
//! [`NetErrorType::Timeout`] reply itself.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Select, Sender, bounded, unbounded};
use tetra_config::bluestation_bs::SharedProvisioningVersion;
use tetra_core::SharedTdmaTime;
use tetra_core::tetra_entities::TetraEntity;

use tetra_netcom::common::error::NetErrorType;
use tetra_netcom::protocols::netcom::codec::NetcomMessage;
use tetra_netcom::protocols::netcom::node::NodeProfile;
use tetra_netcom::protocols::netcom::request::NetcomRequestType;
use tetra_netcom::protocols::netcom::telemetry::{EndpointKind, EndpointState, EndpointStatus, TelemetryEvent, TelemetryEventType};
use tetra_netcom::protocols::netcom::{NetcomAuthorization, NetcomServiceUsage};
use tetra_netcom::protocols::netcom::{request::NetcomRequest, response::NetcomResponse};
use tetra_netcom::transports::NetworkTransport;

use tetra_netcom::client::NetcomShutdown;
use tetra_netcom::client::connectivity;

use crate::netcom::entity::NetcomEntityLinkCollection;
use crate::netcom::handles::{ExtHandle, HandleAllocator, IntHandle, PendingMap};
use crate::netcom::telemetry::{SystemStateTimer, TelemetrySource};
use crate::netcom::{PENDING_CAPACITY, PENDING_TTL, TELEMETRY_QUEUE_CAPACITY, TELEMETRY_SYSINFO_INTERVAL};
use crate::netcom::{TransportId, TransportWorker, WorkerEvent, WorkerInbound};

/// The entity that answers each custom request kind of a modified stack. The entity takes the
/// request from its [`NetcomEntityLink`](crate::netcom::entity::NetcomEntityLink) like any other
/// command, and must answer it.
pub type CustomRoutes = HashMap<String, TetraEntity>;

/// Where a command came from, so its response can be routed back to exactly
/// that endpoint with the handle it used.
#[derive(Debug, Clone, Copy)]
struct CmdOrigin {
    transport: TransportId,
    ext: ExtHandle,
    entity: TetraEntity,
}

/// Who is waiting for a query answer.
#[derive(Debug, Clone, Copy)]
enum QueryOrigin {
    /// An entity, under its own handle.
    Entity { entity: TetraEntity, int: IntHandle },
    /// The broker itself, checking the endpoint's capabilities after it connected.
    Capabilities { transport: TransportId },
    /// The broker itself, subscribing to the telemetry an entity needs from the endpoint.
    Subscription { transport: TransportId },
}

/// Broker-side view of one transport worker.
struct TransportCtx {
    authorizations: HashSet<NetcomAuthorization>,
    usage: HashSet<NetcomServiceUsage>,
    outbound_tx: Sender<NetcomMessage>,
    telemetry_tx: Sender<TelemetryEvent>,
    connected: bool,
    telemetry_dropped: u64,
    /// Connectivity report of this transport's endpoint
    status: EndpointStatus,
    /// Configured usages the endpoint does not allow, so its queries go elsewhere
    unserved_usage: HashSet<NetcomServiceUsage>,
}

impl TransportCtx {
    /// Configured for this usage, and not found lacking by the capability check.
    fn serves(&self, usage: NetcomServiceUsage) -> bool {
        self.usage.contains(&usage) && !self.unserved_usage.contains(&usage)
    }
}

/// A netcom transport plus the configuration the broker needs about its endpoint.
pub struct NetcomTransportSpec<T> {
    /// Username the base station authenticates with at the endpoint, if any
    pub username: Option<String>,
    pub tls: bool,
    pub transport: T,
    /// Commands the endpoint may issue
    pub authorizations: HashSet<NetcomAuthorization>,
    /// Queries the endpoint may be asked to answer
    pub usage: HashSet<NetcomServiceUsage>,
}

/// Holds all channels with TetraEntities, all transport workers, and the
/// handle translation state tying the two together.
pub struct NetcomControlThread {
    cmd_senders: HashMap<TetraEntity, Sender<NetcomRequest>>,
    cmd_resp_receivers: HashMap<TetraEntity, Receiver<NetcomResponse>>,
    query_receivers: HashMap<TetraEntity, Receiver<NetcomRequest>>,
    query_resp_senders: HashMap<TetraEntity, Sender<NetcomResponse>>,
    telemetry_source: TelemetrySource,
    remote_telemetry_senders: HashMap<TetraEntity, Sender<TelemetryEvent>>,

    transports: Vec<TransportCtx>,
    worker_rx: Receiver<WorkerInbound>,
    /// Kept alive so `worker_rx` stays open even with zero transports.
    _worker_tx: Sender<WorkerInbound>,

    int_handles: HandleAllocator,
    ext_handles: HandleAllocator,
    /// Commands dispatched to an entity, awaiting its response.
    pending_cmds: PendingMap<IntHandle, CmdOrigin>,
    /// Queries sent to a remote, awaiting its answer. Keyed per connection so
    /// a stray answer on another transport cannot resolve them.
    pending_queries: PendingMap<(TransportId, ExtHandle), QueryOrigin>,

    /// Mirror of the stack's downlink time, reported in `SystemState`.
    dl_time: SharedTdmaTime,
    /// Mirror of the applied subscriber provisioning version, reported in `SystemState`.
    provisioning_version: SharedProvisioningVersion,
    system_state: SystemStateTimer,
    /// Last known state of the Brew link, None if Brew is not configured.
    brew: Option<EndpointStatus>,
    custom_routes: CustomRoutes,
}

/// One item picked out of the broker's `Select` set.
enum Picked {
    Telemetry(TelemetryEvent),
    Worker(WorkerInbound),
    CmdResponse(TetraEntity, NetcomResponse),
    Query(TetraEntity, NetcomRequest),
    CmdChannelClosed(TetraEntity),
    QueryChannelClosed(TetraEntity),
    TelemetryClosed,
    Idle,
}

impl NetcomControlThread {
    /// Drive the broker loop until the telemetry source closes.
    pub fn run(mut self) {
        tracing::debug!("Netcom broker started with {} transport(s)", self.transports.len());

        // Fixed iteration order so a `Select` index maps back to an entity.
        let mut cmd_entities: Vec<TetraEntity> = self.cmd_resp_receivers.keys().copied().collect();
        let mut query_entities: Vec<TetraEntity> = self.query_receivers.keys().copied().collect();

        loop {
            let timeout = PENDING_SWEEP_INTERVAL.min(self.system_state.time_until_due(Instant::now()));
            match self.select_one(&cmd_entities, &query_entities, timeout) {
                Picked::Telemetry(event) => {
                    self.track_brew_connectivity(&event);
                    self.fan_out_telemetry(event);
                }
                Picked::Worker(inbound) => self.handle_worker_inbound(inbound),
                Picked::CmdResponse(entity, resp) => self.handle_entity_cmd_response(entity, resp),
                Picked::Query(entity, query) => self.handle_entity_query(entity, query),
                Picked::CmdChannelClosed(entity) => {
                    tracing::debug!("command-response channel for {:?} closed, unregistering", entity);
                    cmd_entities.retain(|e| *e != entity);
                }
                Picked::QueryChannelClosed(entity) => {
                    tracing::debug!("query channel for {:?} closed, unregistering", entity);
                    query_entities.retain(|e| *e != entity);
                }
                Picked::TelemetryClosed => {
                    tracing::debug!("Telemetry source closed, broker exiting");
                    return;
                }
                Picked::Idle => {}
            }

            self.expire_pending();
            self.maybe_emit_system_state();
        }
    }

    /// Block until one of the telemetry, worker, command-response or query
    /// sources is ready, and return what it produced.
    fn select_one(&self, cmd_entities: &[TetraEntity], query_entities: &[TetraEntity], timeout: Duration) -> Picked {
        let mut sel = Select::new();
        let tele_idx = sel.recv(self.telemetry_source.receiver());
        let worker_idx = sel.recv(&self.worker_rx);

        let mut cmd_indices = Vec::with_capacity(cmd_entities.len());
        for entity in cmd_entities {
            cmd_indices.push(sel.recv(&self.cmd_resp_receivers[entity]));
        }
        let mut query_indices = Vec::with_capacity(query_entities.len());
        for entity in query_entities {
            query_indices.push(sel.recv(&self.query_receivers[entity]));
        }

        let Ok(op) = sel.select_timeout(timeout) else {
            return Picked::Idle;
        };
        let idx = op.index();

        if idx == tele_idx {
            return match op.recv(self.telemetry_source.receiver()) {
                Ok(event) => Picked::Telemetry(event),
                Err(_) => Picked::TelemetryClosed,
            };
        }
        if idx == worker_idx {
            return match op.recv(&self.worker_rx) {
                Ok(inbound) => Picked::Worker(inbound),
                // Cannot happen: the broker holds a sender clone.
                Err(_) => Picked::Idle,
            };
        }
        if let Some(pos) = cmd_indices.iter().position(|i| *i == idx) {
            let entity = cmd_entities[pos];
            return match op.recv(&self.cmd_resp_receivers[&entity]) {
                Ok(resp) => Picked::CmdResponse(entity, resp),
                Err(_) => Picked::CmdChannelClosed(entity),
            };
        }
        if let Some(pos) = query_indices.iter().position(|i| *i == idx) {
            let entity = query_entities[pos];
            return match op.recv(&self.query_receivers[&entity]) {
                Ok(query) => Picked::Query(entity, query),
                Err(_) => Picked::QueryChannelClosed(entity),
            };
        }

        tracing::error!("Select returned unknown index {}", idx);
        Picked::Idle
    }

    // -----------------------------------------------------------------------
    // Telemetry: entity -> every connected transport
    // -----------------------------------------------------------------------

    fn fan_out_telemetry(&mut self, event: TelemetryEvent) {
        self.fan_out_telemetry_except(event, None);
    }

    fn fan_out_telemetry_except(&mut self, event: TelemetryEvent, except: Option<TransportId>) {
        for (id, ctx) in self.transports.iter_mut().enumerate() {
            if !ctx.connected || except == Some(id) {
                continue;
            }
            if ctx.telemetry_tx.try_send(event.clone()).is_err() {
                ctx.telemetry_dropped += 1;
                // The queue is bounded on purpose: a stalled endpoint must not
                // back-pressure the stack. Log sparsely to avoid a log storm.
                if ctx.telemetry_dropped.is_power_of_two() {
                    tracing::warn!(
                        "{}: telemetry queue full, dropped {} event(s) (worker {})",
                        connectivity::endpoint_label(ctx.status.kind, &ctx.status.address),
                        ctx.telemetry_dropped,
                        id
                    );
                }
            }
        }
    }

    /// Emit a `SystemState` sample once per [`TELEMETRY_SYSINFO_INTERVAL`], if
    /// any transport subscribes to it.
    fn maybe_emit_system_state(&mut self) {
        if !self.system_state.poll_due(Instant::now()) {
            return;
        }
        if self.telemetry_source.registry().has_subscribers(TelemetryEventType::SystemState) {
            let mut sample = self.system_state.sample(Some(self.dl_time.load()));
            sample.subscriber_provisioning = self.provisioning_version.load();
            self.fan_out_telemetry(TelemetryEvent::SystemState(sample));
        }
    }

    // -----------------------------------------------------------------------
    // Connectivity
    // -----------------------------------------------------------------------

    /// The Brew entity reports its link state changes regardless of subscriptions, so
    /// that the connectivity table stays current.
    fn track_brew_connectivity(&mut self, event: &TelemetryEvent) {
        if let TelemetryEvent::EndpointStateChanged { endpoint } = event
            && endpoint.kind == EndpointKind::Brew
        {
            self.brew = Some(endpoint.clone());
        }
    }

    /// Record a transport's new connection state and report it to every other endpoint.
    fn update_transport_connectivity(&mut self, transport: TransportId, state: EndpointState) {
        let Some(ctx) = self.transports.get_mut(transport) else {
            return;
        };
        let Some(endpoint) = connectivity::transition(&mut ctx.status, state) else {
            return;
        };

        if self.telemetry_source.registry().has_subscribers(TelemetryEventType::Connectivity) {
            self.fan_out_telemetry_except(TelemetryEvent::EndpointStateChanged { endpoint }, Some(transport));
        }
    }

    /// Answer `GetConnectivity` from the connectivity table.
    fn reply_connectivity(&mut self, transport: TransportId, handle: u32) {
        let netcom = connectivity::snapshot(self.transports.iter().map(|ctx| &ctx.status), transport);
        let resp = NetcomResponse::Connectivity {
            handle,
            brew: self.brew.clone(),
            netcom,
            // A base station runs no servers of its own.
            inbound: Vec::new(),
        };
        self.send_to_transport(transport, NetcomMessage::Response(resp));
    }

    // -----------------------------------------------------------------------
    // Commands: remote -> entity -> remote
    // -----------------------------------------------------------------------

    fn handle_remote_command(&mut self, transport: TransportId, mut cmd: NetcomRequest) {
        let ext = ExtHandle(cmd.get_handle());

        if let NetcomRequest::GetConnectivity { handle } = cmd {
            self.reply_connectivity(transport, handle);
            return;
        }

        let entity = match self.route_command(&cmd) {
            Some(entity) if self.cmd_senders.contains_key(&entity) => entity,
            Some(entity) => {
                let reason = format!("entity {:?} is not attached to the control plane", entity);
                self.reply_command_error(transport, ext, NetErrorType::Unavailable(reason));
                return;
            }
            None => {
                let error = match cmd.as_custom() {
                    Some((kind, _)) => NetErrorType::unknown_custom_kind(kind),
                    None => NetErrorType::InvalidCommand("command has no entity route".to_string()),
                };
                self.reply_command_error(transport, ext, error);
                return;
            }
        };

        let int = self.int_handles.next_int();
        if let Some((_, evicted)) = self.pending_cmds.insert(int, CmdOrigin { transport, ext, entity }) {
            tracing::warn!("command correlation table full, failing oldest entry");
            self.fail_command(evicted, NetErrorType::Timeout);
        }

        cmd.set_handle(int.0);
        tracing::debug!("{} ext {:?} -> {:?} int {:?}", self.label(transport), ext, entity, int);
        if self.cmd_senders[&entity].send(cmd).is_err() {
            self.pending_cmds.remove(&int);
            let reason = format!("entity {:?} is gone", entity);
            self.reply_command_error(transport, ext, NetErrorType::Unavailable(reason));
        }
    }

    fn handle_entity_cmd_response(&mut self, entity: TetraEntity, mut resp: NetcomResponse) {
        let int = IntHandle(resp.get_handle());
        let Some(origin) = self.pending_cmds.remove(&int) else {
            tracing::debug!("dropping {:?} response with unknown or expired handle {:?}", entity, int);
            return;
        };
        if origin.entity != entity {
            tracing::warn!("handle {:?} was issued to {:?} but answered by {:?}", int, origin.entity, entity);
        }
        resp.set_handle(origin.ext.0);
        self.send_to_transport(origin.transport, NetcomMessage::Response(resp));
    }

    fn reply_command_error(&mut self, transport: TransportId, ext: ExtHandle, error: NetErrorType) {
        tracing::warn!("{}: refused command {:?}: {}", self.label(transport), ext, error.description());
        let resp = NetcomResponse::Error { handle: ext.0, error };
        self.send_to_transport(transport, NetcomMessage::Response(resp));
    }

    fn fail_command(&mut self, origin: CmdOrigin, error: NetErrorType) {
        let resp = NetcomResponse::Error {
            handle: origin.ext.0,
            error,
        };
        self.send_to_transport(origin.transport, NetcomMessage::Response(resp));
    }

    /// Which entity owns a given request. Requests that terminate inside
    /// netcom itself never reach the broker, and the worker rejects requests the
    /// base station does not support.
    fn route_command(&self, command: &NetcomRequest) -> Option<TetraEntity> {
        match command {
            NetcomRequest::CustomRequest { kind, .. } => self.custom_routes.get(kind).copied(),
            NetcomRequest::SendSds { .. } | NetcomRequest::GetCallStates { .. } => Some(TetraEntity::Cmce),
            NetcomRequest::ControlLst { .. } => Some(TetraEntity::Brew),
            NetcomRequest::GetMsStates { .. } => Some(TetraEntity::Mm),
            NetcomRequest::GetCapabilities { .. }
            | NetcomRequest::GetConnectivity { .. }
            | NetcomRequest::TelemetrySubscribe { .. }
            | NetcomRequest::TelemetryUnsubscribe { .. }
            | NetcomRequest::TelemetryUnsubscribeAll { .. }
            | NetcomRequest::AuthAuthorizeMs { .. }
            | NetcomRequest::AuthVerifyMsResponse { .. }
            | NetcomRequest::GetSubscriberProvisioning { .. }
            | NetcomRequest::EditSubscriberProvisioning { .. }
            | NetcomRequest::GetCcks { .. }
            | NetcomRequest::ListCcks { .. }
            | NetcomRequest::GenerateCck { .. } => None,
        }
    }

    // -----------------------------------------------------------------------
    // Queries: entity -> remote -> entity
    // -----------------------------------------------------------------------

    fn handle_entity_query(&mut self, entity: TetraEntity, mut query: NetcomRequest) {
        let int = IntHandle(query.get_handle());

        let Some(transport) = self.pick_query_transport(query.usage()) else {
            tracing::debug!("no endpoint can answer {:?} from {:?}", query, entity);
            let reason = "no connected endpoint is authorized to answer this query".to_string();
            self.deliver_query_response(
                entity,
                NetcomResponse::Error {
                    handle: int.0,
                    error: NetErrorType::Unavailable(reason),
                },
            );
            return;
        };

        let ext = self.ext_handles.next_ext();
        if let Some((_, evicted)) = self.pending_queries.insert((transport, ext), QueryOrigin::Entity { entity, int }) {
            tracing::warn!("query correlation table full, failing oldest entry");
            self.fail_query(evicted, NetErrorType::Timeout);
        }

        query.set_handle(ext.0);
        tracing::debug!("{:?} int {:?} -> {} ext {:?}", entity, int, self.label(transport), ext);
        self.send_to_transport(transport, NetcomMessage::Request(query));
    }

    fn handle_remote_query_response(&mut self, transport: TransportId, mut resp: NetcomResponse) {
        let ext = ExtHandle(resp.get_handle());
        match self.pending_queries.remove(&(transport, ext)) {
            Some(QueryOrigin::Entity { entity, int }) => {
                resp.set_handle(int.0);
                self.deliver_query_response(entity, resp);
            }
            Some(QueryOrigin::Capabilities { .. }) => self.on_remote_capabilities(transport, resp),
            Some(QueryOrigin::Subscription { .. }) => {
                if let NetcomResponse::Error { error, .. } = resp {
                    tracing::error!("{}: telemetry subscription refused: {}", self.label(transport), error.description());
                }
            }
            None => tracing::warn!("{}: unsolicited query response (handle {:?})", self.label(transport), ext),
        }
    }

    /// First connected transport allowed to serve this query. No retries: if
    /// it fails to answer, the sweep turns the entry into a timeout.
    fn pick_query_transport(&self, required: Option<NetcomServiceUsage>) -> Option<TransportId> {
        self.transports
            .iter()
            .position(|ctx| ctx.connected && required.is_none_or(|usage| ctx.serves(usage)))
    }

    fn fail_query(&mut self, origin: QueryOrigin, error: NetErrorType) {
        match origin {
            QueryOrigin::Entity { entity, int } => {
                self.deliver_query_response(entity, NetcomResponse::Error { handle: int.0, error });
            }
            // A lost connection is reported by its worker; only a peer that never answers is news.
            QueryOrigin::Capabilities { transport } => {
                if error == NetErrorType::Timeout
                    && let Some(ctx) = self.transports.get(transport)
                {
                    let why = "no answer to GetCapabilities, using it as configured";
                    tracing::warn!("{}", connectivity::connected_line(&ctx.status, Err(why)));
                }
            }
            QueryOrigin::Subscription { transport } => {
                if error == NetErrorType::Timeout {
                    tracing::error!("{}: no answer to the telemetry subscription", self.label(transport));
                }
            }
        }
    }

    // -----------------------------------------------------------------------
    // Capability check: broker -> remote -> broker
    // -----------------------------------------------------------------------

    /// Ask a freshly connected endpoint what it is and what it allows us.
    fn request_capabilities(&mut self, transport: TransportId) {
        let ext = self.ext_handles.next_ext();
        if let Some((_, evicted)) = self
            .pending_queries
            .insert((transport, ext), QueryOrigin::Capabilities { transport })
        {
            tracing::warn!("query correlation table full, failing oldest entry");
            self.fail_query(evicted, NetErrorType::Timeout);
        }
        self.send_to_transport(transport, NetcomMessage::Request(NetcomRequest::GetCapabilities { handle: ext.0 }));
    }

    /// Stop routing a configured usage to an endpoint that does not allow the matching
    /// requests. Until the answer arrives, or if it never does, the configured usage applies.
    fn on_remote_capabilities(&mut self, transport: TransportId, resp: NetcomResponse) {
        let Some(ctx) = self.transports.get_mut(transport) else {
            return;
        };
        let caps = match resp {
            NetcomResponse::Capabilities { capabilities, .. } => capabilities,
            NetcomResponse::Error { error, .. } => {
                let why = format!("{}, using it as configured", error.description());
                tracing::warn!("{}", connectivity::connected_line(&ctx.status, Err(&why)));
                return;
            }
            other => {
                let why = format!("unexpected answer to GetCapabilities: {other:?}");
                tracing::warn!("{}", connectivity::connected_line(&ctx.status, Err(&why)));
                return;
            }
        };

        ctx.unserved_usage = ctx
            .usage
            .iter()
            .copied()
            .filter(|usage| {
                !NetcomRequestType::for_usage(*usage)
                    .iter()
                    .all(|r| caps.allowed_requests.contains(r))
            })
            .collect();
        let line = connectivity::connected_line(&ctx.status, Ok(&caps));
        if ctx.unserved_usage.is_empty() {
            tracing::info!("{line}");
        } else {
            let mut unserved: Vec<String> = ctx.unserved_usage.iter().map(|u| format!("{u:?}")).collect();
            unserved.sort();
            tracing::error!("{line}, but it does not allow {}, so it is not used for that", unserved.join(", "));
        }

        let kinds: Vec<TelemetryEventType> = SUBSCRIBED_TELEMETRY
            .iter()
            .filter(|(kind, usage)| ctx.serves(*usage) && caps.allowed_telemetry.contains(kind))
            .map(|(kind, _)| *kind)
            .collect();
        if !kinds.is_empty() {
            self.subscribe(transport, kinds);
        }
    }

    /// Subscribe to telemetry of the endpoint that an entity needs.
    fn subscribe(&mut self, transport: TransportId, kinds: Vec<TelemetryEventType>) {
        let ext = self.ext_handles.next_ext();
        if let Some((_, evicted)) = self
            .pending_queries
            .insert((transport, ext), QueryOrigin::Subscription { transport })
        {
            tracing::warn!("query correlation table full, failing oldest entry");
            self.fail_query(evicted, NetErrorType::Timeout);
        }
        let request = NetcomRequest::TelemetrySubscribe { handle: ext.0, kinds };
        self.send_to_transport(transport, NetcomMessage::Request(request));
    }

    /// Hand telemetry an endpoint pushed to the entity that subscribed to it. Only an endpoint
    /// configured for the matching usage may push it.
    fn handle_remote_telemetry(&mut self, transport: TransportId, event: TelemetryEvent) {
        let kind = event.get_type();
        let allowed = SUBSCRIBED_TELEMETRY
            .iter()
            .any(|(k, usage)| *k == kind && self.transports.get(transport).is_some_and(|ctx| ctx.serves(*usage)));
        let entity = match &event {
            TelemetryEvent::SubscriberProvisioning { .. } if allowed => TetraEntity::Mm,
            _ => {
                tracing::warn!("{}: ignoring unrequested {:?} telemetry", self.label(transport), kind);
                return;
            }
        };
        match self.remote_telemetry_senders.get(&entity) {
            Some(tx) => {
                let _ = tx.send(event);
            }
            None => tracing::warn!("{:?} is not attached, dropping {:?} telemetry", entity, kind),
        }
    }

    /// How log lines name a transport's endpoint: `netcom host:port`.
    fn label(&self, transport: TransportId) -> String {
        match self.transports.get(transport) {
            Some(ctx) => connectivity::endpoint_label(ctx.status.kind, &ctx.status.address),
            None => format!("netcom transport {transport}"),
        }
    }

    fn deliver_query_response(&self, entity: TetraEntity, resp: NetcomResponse) {
        match self.query_resp_senders.get(&entity) {
            Some(tx) => {
                let _ = tx.send(resp);
            }
            None => tracing::warn!("no query-response channel for {:?}, dropping {:?}", entity, resp),
        }
    }

    // -----------------------------------------------------------------------
    // Transport lifecycle and bookkeeping
    // -----------------------------------------------------------------------

    fn handle_worker_inbound(&mut self, inbound: WorkerInbound) {
        let WorkerInbound { transport, event } = inbound;
        match event {
            WorkerEvent::Connected => {
                self.set_connected(transport, true);
                self.purge_transport(transport);
                self.update_transport_connectivity(transport, EndpointState::Connected);
                self.request_capabilities(transport);
            }
            WorkerEvent::Disconnected => {
                self.set_connected(transport, false);
                self.purge_transport(transport);
                self.update_transport_connectivity(transport, EndpointState::Disconnected);
            }
            WorkerEvent::ProtocolMismatch => {
                self.update_transport_connectivity(transport, EndpointState::ProtocolMismatch);
            }
            WorkerEvent::Request(cmd) => self.handle_remote_command(transport, cmd),
            WorkerEvent::Response(resp) => self.handle_remote_query_response(transport, resp),
            WorkerEvent::Telemetry(event) => self.handle_remote_telemetry(transport, event),
        }
    }

    fn set_connected(&mut self, transport: TransportId, connected: bool) {
        match self.transports.get_mut(transport) {
            Some(ctx) => {
                ctx.connected = connected;
                ctx.telemetry_dropped = 0;
                ctx.unserved_usage.clear();
            }
            None => tracing::error!("event for unknown transport {}", transport),
        }
    }

    /// Forget everything tied to a connection that just came or went. Pending
    /// commands are dropped (their issuer is gone); pending queries are failed
    /// so the waiting entity is never left hanging.
    fn purge_transport(&mut self, transport: TransportId) {
        let dropped = self.pending_cmds.take_matching(|_, origin| origin.transport == transport);
        if !dropped.is_empty() {
            tracing::debug!("{}: discarded {} in-flight command(s)", self.label(transport), dropped.len());
        }

        let orphaned = self.pending_queries.take_matching(|(tid, _), _| *tid == transport);
        for (_, origin) in orphaned {
            let reason = "connection to the answering endpoint was lost".to_string();
            self.fail_query(origin, NetErrorType::Unavailable(reason));
        }
    }

    fn send_to_transport(&mut self, transport: TransportId, msg: NetcomMessage) {
        let Some(ctx) = self.transports.get(transport) else {
            tracing::error!("send to unknown transport {}", transport);
            return;
        };
        if !ctx.connected {
            tracing::debug!("{}: not connected, dropping {:?}", self.label(transport), msg);
            return;
        }
        if ctx.outbound_tx.send(msg).is_err() {
            tracing::error!("{}: worker {} is gone", self.label(transport), transport);
        }
    }

    /// Turn correlation entries that outlived their TTL into explicit errors,
    /// so every command and query is answered exactly once.
    fn expire_pending(&mut self) {
        for (int, origin) in self.pending_cmds.expire() {
            tracing::warn!("{:?} did not answer handle {:?} within {:?}", origin.entity, int, PENDING_TTL);
            self.fail_command(origin, NetErrorType::Timeout);
        }
        for ((transport, ext), origin) in self.pending_queries.expire() {
            if matches!(origin, QueryOrigin::Entity { .. }) {
                tracing::warn!("{}: no answer to query {:?} within {:?}", self.label(transport), ext, PENDING_TTL);
            }
            self.fail_query(origin, NetErrorType::Timeout);
        }
    }
}

/// Telemetry the broker subscribes to at endpoints configured for a usage, for the entities
const SUBSCRIBED_TELEMETRY: [(TelemetryEventType, NetcomServiceUsage); 1] =
    [(TelemetryEventType::SubscriberProvisioning, NetcomServiceUsage::SubscriberService)];

/// How long the broker waits in `select` before running the expiry sweep.
const PENDING_SWEEP_INTERVAL: Duration = Duration::from_millis(500);

/// Spawn one [`TransportWorker`] thread per transport plus the broker thread.
/// Returns the broker's `JoinHandle`; transport-worker threads are detached
/// (they run forever, reconnecting on failure).
///
/// Each transport is paired with an authorization set governing which
/// [`NetcomRequest`] variants it may issue and a service usage set governing
/// which [`NetcomRequest`] variants it may be asked to answer.
/// `profile` lists what the base station supports, and `custom_routes` the entity answering
/// each custom request kind. `brew` is the initial connectivity report of the Brew link, if one
/// is configured. The workers close their connections when `shutdown` is closed.
pub fn start_control_manager<T>(
    links: NetcomEntityLinkCollection,
    transports: Vec<NetcomTransportSpec<T>>,
    profile: NodeProfile,
    custom_routes: CustomRoutes,
    brew: Option<EndpointStatus>,
    shutdown: &NetcomShutdown,
) -> JoinHandle<()>
where
    T: NetworkTransport + 'static,
{
    let NetcomEntityLinkCollection {
        endpoints: _,
        cmd_senders,
        cmd_resp_receivers,
        query_receivers,
        query_resp_senders,
        telemetry_source,
        remote_telemetry_senders,
        dl_time,
        provisioning_version,
    } = links;

    let registry = telemetry_source.registry();
    let profile = Arc::new(profile);
    let (worker_tx, worker_rx) = unbounded::<WorkerInbound>();
    let mut contexts = Vec::with_capacity(transports.len());

    for (id, spec) in transports.into_iter().enumerate() {
        let NetcomTransportSpec {
            username,
            tls,
            transport,
            authorizations,
            usage,
        } = spec;
        let status = connectivity::initial_status(
            EndpointKind::Netcom,
            transport.get_endpoint_str(),
            username,
            tls,
            &usage,
            &authorizations,
        );
        let (outbound_tx, outbound_rx) = unbounded::<NetcomMessage>();
        let (telemetry_tx, telemetry_rx) = bounded::<TelemetryEvent>(TELEMETRY_QUEUE_CAPACITY);

        let inbound_tx = worker_tx.clone();
        let worker_auth = authorizations.clone();
        let registry = registry.clone();
        let profile = Arc::clone(&profile);
        let worker_shutdown = shutdown.clone();
        shutdown.add_worker(thread::spawn(move || {
            TransportWorker::new(id, transport, inbound_tx, outbound_rx, telemetry_rx, worker_auth, profile, registry)
                .with_shutdown(&worker_shutdown)
                .run();
        }));

        contexts.push(TransportCtx {
            authorizations,
            usage,
            outbound_tx,
            telemetry_tx,
            connected: false,
            telemetry_dropped: 0,
            status,
            unserved_usage: HashSet::new(),
        });
    }

    let broker = NetcomControlThread {
        cmd_senders,
        cmd_resp_receivers,
        query_receivers,
        query_resp_senders,
        telemetry_source,
        remote_telemetry_senders,
        transports: contexts,
        worker_rx,
        _worker_tx: worker_tx,
        int_handles: HandleAllocator::new(),
        ext_handles: HandleAllocator::new(),
        pending_cmds: PendingMap::new(PENDING_TTL, PENDING_CAPACITY),
        pending_queries: PendingMap::new(PENDING_TTL, PENDING_CAPACITY),
        dl_time,
        provisioning_version,
        system_state: SystemStateTimer::new(TELEMETRY_SYSINFO_INTERVAL),
        brew,
        custom_routes,
    };

    thread::spawn(move || broker.run())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::netcom::entity::NetcomEntityLink;
    use crate::netcom::helpers;
    use tetra_netcom::protocols::netcom::convert::ToWire;
    use tetra_netcom::protocols::netcom::telemetry::EndpointState;

    const T0: TransportId = 0;
    const T1: TransportId = 1;

    struct Fixture {
        broker: NetcomControlThread,
        endpoints: HashMap<TetraEntity, NetcomEntityLink>,
        outbound_rx: Vec<Receiver<NetcomMessage>>,
        telemetry_rx: Vec<Receiver<TelemetryEvent>>,
    }

    /// Build a broker wired to `n` fake transports, all fully authorized.
    fn fixture(n: usize) -> Fixture {
        let NetcomEntityLinkCollection {
            endpoints,
            cmd_senders,
            cmd_resp_receivers,
            query_receivers,
            query_resp_senders,
            telemetry_source,
            remote_telemetry_senders,
            dl_time,
            provisioning_version,
        } = helpers::build_all_links();
        let (worker_tx, worker_rx) = unbounded::<WorkerInbound>();

        let all_auth: HashSet<NetcomAuthorization> = [
            NetcomAuthorization::ControlSendSds,
            NetcomAuthorization::ControlLst,
            NetcomAuthorization::Telemetry,
            NetcomAuthorization::MsAuthQuery,
            NetcomAuthorization::SubscriberProvisioningQuery,
            NetcomAuthorization::CckQuery,
        ]
        .into_iter()
        .collect();

        let all_usage: HashSet<NetcomServiceUsage> = [NetcomServiceUsage::SubscriberService].into_iter().collect();

        let mut contexts = Vec::new();
        let mut outbound_rx = Vec::new();
        let mut telemetry_rx = Vec::new();
        for i in 0..n {
            let (out_tx, out_rx) = unbounded();
            let (tele_tx, tele_rx) = bounded(16);
            contexts.push(TransportCtx {
                authorizations: all_auth.clone(),
                usage: all_usage.clone(),
                outbound_tx: out_tx,
                telemetry_tx: tele_tx,
                connected: true,
                telemetry_dropped: 0,
                status: EndpointStatus {
                    kind: EndpointKind::Netcom,
                    address: format!("127.0.0.1:{}", 9000 + i),
                    username: Some(format!("user{i}")),
                    tls: false,
                    usage: Vec::new(),
                    authorizations: Vec::new(),
                    state: EndpointState::Connected,
                    since_unix_ms: 0,
                    is_requester: false,
                },
                unserved_usage: HashSet::new(),
            });
            outbound_rx.push(out_rx);
            telemetry_rx.push(tele_rx);
        }

        let broker = NetcomControlThread {
            cmd_senders,
            cmd_resp_receivers,
            query_receivers,
            query_resp_senders,
            telemetry_source,
            remote_telemetry_senders,
            transports: contexts,
            worker_rx,
            _worker_tx: worker_tx,
            int_handles: HandleAllocator::new(),
            ext_handles: HandleAllocator::new(),
            pending_cmds: PendingMap::new(PENDING_TTL, PENDING_CAPACITY),
            pending_queries: PendingMap::new(PENDING_TTL, PENDING_CAPACITY),
            dl_time,
            provisioning_version,
            system_state: SystemStateTimer::new(TELEMETRY_SYSINFO_INTERVAL),
            brew: None,
            custom_routes: CustomRoutes::from([("test.echo/1".to_string(), TetraEntity::Cmce)]),
        };

        Fixture {
            broker,
            endpoints,
            outbound_rx,
            telemetry_rx,
        }
    }

    fn sds(handle: u32) -> NetcomRequest {
        NetcomRequest::SendSds {
            handle,
            source_ssi: 1,
            dest_ssi: 2,
            dest_is_group: false,
            len_bits: 0,
            payload: vec![],
        }
    }

    #[test]
    fn test_command_handle_is_translated_in_both_directions() {
        let mut f = fixture(1);
        let cmce_rx = &f.endpoints[&TetraEntity::Cmce];

        f.broker.handle_remote_command(T0, sds(42));

        let dispatched = cmce_rx.try_recv().expect("Cmce should receive the command");
        let int = dispatched.get_handle();
        assert_ne!(int, 42, "the external handle must not leak into the stack");

        f.broker.handle_entity_cmd_response(
            TetraEntity::Cmce,
            NetcomResponse::SendSdsResponse {
                handle: int,
                success: true,
            },
        );

        match f.outbound_rx[0].try_recv().unwrap() {
            NetcomMessage::Response(NetcomResponse::SendSdsResponse { handle, success }) => {
                assert_eq!(handle, 42, "the originator's handle must be restored");
                assert!(success);
            }
            other => panic!("unexpected {:?}", other),
        }
    }

    #[test]
    fn test_identical_external_handles_from_two_endpoints_do_not_collide() {
        let mut f = fixture(2);
        let cmce_rx = &f.endpoints[&TetraEntity::Cmce];

        // Both endpoints innocently pick handle 1.
        f.broker.handle_remote_command(T0, sds(1));
        f.broker.handle_remote_command(T1, sds(1));

        let int_a = cmce_rx.try_recv().unwrap().get_handle();
        let int_b = cmce_rx.try_recv().unwrap().get_handle();
        assert_ne!(int_a, int_b);

        f.broker
            .handle_entity_cmd_response(TetraEntity::Cmce, NetcomResponse::Ok { handle: int_b });

        assert!(
            f.outbound_rx[0].try_recv().is_err(),
            "transport 0 must not see transport 1's response"
        );
        assert!(matches!(
            f.outbound_rx[1].try_recv().unwrap(),
            NetcomMessage::Response(NetcomResponse::Ok { handle: 1 })
        ));
    }

    #[test]
    fn test_unroutable_command_is_answered_with_an_error() {
        let mut f = fixture(1);
        f.broker.handle_remote_command(T0, NetcomRequest::GetCapabilities { handle: 5 });

        match f.outbound_rx[0].try_recv().unwrap() {
            NetcomMessage::Response(NetcomResponse::Error { handle, error }) => {
                assert_eq!(handle, 5);
                assert!(matches!(error, NetErrorType::InvalidCommand(_)));
            }
            other => panic!("unexpected {:?}", other),
        }
    }

    #[test]
    fn test_custom_requests_are_routed_by_kind() {
        let mut f = fixture(1);
        let custom = |handle, kind: &str| NetcomRequest::CustomRequest {
            handle,
            kind: kind.into(),
            raw_data: "hi".into(),
        };

        f.broker.handle_remote_command(T0, custom(42, "test.echo/1"));
        let dispatched = f.endpoints[&TetraEntity::Cmce].try_recv().expect("routed to Cmce");
        let NetcomRequest::CustomRequest { handle, kind, raw_data } = dispatched else {
            panic!("unexpected {dispatched:?}");
        };
        assert_eq!((kind.as_str(), raw_data.as_str()), ("test.echo/1", "hi"));
        f.broker.handle_entity_cmd_response(
            TetraEntity::Cmce,
            NetcomResponse::CustomResponse {
                handle,
                kind,
                raw_data: "HI".into(),
            },
        );
        match f.outbound_rx[0].try_recv().unwrap() {
            NetcomMessage::Response(resp) => assert_eq!((resp.get_handle(), resp.as_custom()), (42, Some(("test.echo/1", "HI")))),
            other => panic!("unexpected {other:?}"),
        }

        f.broker.handle_remote_command(T0, custom(43, "test.other/1"));
        assert!(f.endpoints[&TetraEntity::Cmce].try_recv().is_none(), "no route for this kind");
        assert!(matches!(
            f.outbound_rx[0].try_recv().unwrap(),
            NetcomMessage::Response(NetcomResponse::Error {
                handle: 43,
                error: NetErrorType::InvalidArgument(_)
            })
        ));
    }

    #[test]
    fn test_stale_entity_response_is_dropped() {
        let mut f = fixture(1);
        f.broker
            .handle_entity_cmd_response(TetraEntity::Cmce, NetcomResponse::Ok { handle: 999 });
        assert!(f.outbound_rx[0].try_recv().is_err());
    }

    #[test]
    fn test_query_round_trip_translates_handles() {
        let mut f = fixture(1);
        let mm_resp_rx = &f.endpoints[&TetraEntity::Mm];

        f.broker
            .handle_entity_query(TetraEntity::Mm, NetcomRequest::AuthAuthorizeMs { handle: 11, issi: 777 });

        let ext = match f.outbound_rx[0].try_recv().unwrap() {
            NetcomMessage::Request(NetcomRequest::AuthAuthorizeMs { handle, issi }) => {
                assert_eq!(issi, 777);
                assert_ne!(handle, 11, "the entity handle must not leak onto the wire");
                handle
            }
            other => panic!("unexpected {:?}", other),
        };

        f.broker.handle_remote_query_response(
            T0,
            NetcomResponse::AuthAuthorizeMs {
                handle: ext,
                is_authorized: true,
                auth_data: None,
            },
        );

        assert!(matches!(
            mm_resp_rx.try_recv_query_response().unwrap(),
            NetcomResponse::AuthAuthorizeMs {
                handle: 11,
                is_authorized: true,
                auth_data: None,
            }
        ));
    }

    #[test]
    fn test_query_answer_on_the_wrong_transport_is_rejected() {
        let mut f = fixture(2);
        let mm = &f.endpoints[&TetraEntity::Mm];

        f.broker
            .handle_entity_query(TetraEntity::Mm, NetcomRequest::GetCapabilities { handle: 3 });
        let NetcomMessage::Request(q) = f.outbound_rx[0].try_recv().unwrap() else {
            panic!("expected a query on the first authorized transport");
        };

        f.broker
            .handle_remote_query_response(T1, NetcomResponse::Ok { handle: q.get_handle() });
        assert!(mm.try_recv_query_response().is_none());

        f.broker
            .handle_remote_query_response(T0, NetcomResponse::Ok { handle: q.get_handle() });
        assert!(mm.try_recv_query_response().is_some());
    }

    #[test]
    fn test_query_without_a_usable_endpoint_fails_immediately() {
        let mut f = fixture(1);
        f.broker.transports[0].connected = false;
        let mm = &f.endpoints[&TetraEntity::Mm];

        f.broker
            .handle_entity_query(TetraEntity::Mm, NetcomRequest::GetCapabilities { handle: 9 });

        match mm.try_recv_query_response().unwrap() {
            NetcomResponse::Error { handle, error } => {
                assert_eq!(handle, 9);
                assert!(matches!(error, NetErrorType::Unavailable(_)));
            }
            other => panic!("unexpected {:?}", other),
        }
    }

    #[test]
    fn test_query_is_only_offered_to_an_endpoint_with_matching_usage() {
        let mut f = fixture(2);
        // Incoming command permissions do not select outgoing query destinations.
        f.broker.transports[0].usage.remove(&NetcomServiceUsage::SubscriberService);
        f.broker.transports[1].authorizations.clear();

        f.broker
            .handle_entity_query(TetraEntity::Mm, NetcomRequest::AuthAuthorizeMs { handle: 1, issi: 1234 });

        assert!(f.outbound_rx[0].try_recv().is_err());
        assert!(matches!(
            f.outbound_rx[1].try_recv().unwrap(),
            NetcomMessage::Request(NetcomRequest::AuthAuthorizeMs { issi: 1234, .. })
        ));
    }

    #[test]
    fn test_disconnect_purges_state_and_fails_waiting_entities() {
        let mut f = fixture(1);
        let cmce = &f.endpoints[&TetraEntity::Cmce];
        let mm = &f.endpoints[&TetraEntity::Mm];

        f.broker.handle_remote_command(T0, sds(1));
        let int = cmce.try_recv().unwrap().get_handle();
        f.broker
            .handle_entity_query(TetraEntity::Mm, NetcomRequest::GetCapabilities { handle: 2 });
        let _ = f.outbound_rx[0].try_recv();

        f.broker.handle_worker_inbound(WorkerInbound {
            transport: T0,
            event: WorkerEvent::Disconnected,
        });

        assert!(f.broker.pending_cmds.is_empty());
        assert!(f.broker.pending_queries.is_empty());
        assert!(matches!(
            mm.try_recv_query_response().unwrap(),
            NetcomResponse::Error {
                handle: 2,
                error: NetErrorType::Unavailable(_)
            }
        ));

        // The late response has nowhere to go and must not panic or be sent.
        f.broker
            .handle_entity_cmd_response(TetraEntity::Cmce, NetcomResponse::Ok { handle: int });
        assert!(f.outbound_rx[0].try_recv().is_err());
    }

    #[test]
    fn test_expiry_answers_both_directions_exactly_once() {
        let mut f = fixture(1);
        f.broker.pending_cmds = PendingMap::new(Duration::ZERO, PENDING_CAPACITY);
        f.broker.pending_queries = PendingMap::new(Duration::ZERO, PENDING_CAPACITY);
        let mm = &f.endpoints[&TetraEntity::Mm];

        f.broker.handle_remote_command(T0, sds(70));
        f.broker
            .handle_entity_query(TetraEntity::Mm, NetcomRequest::GetCapabilities { handle: 71 });
        let _ = f.outbound_rx[0].try_recv(); // the outgoing query

        f.broker.expire_pending();

        assert!(matches!(
            f.outbound_rx[0].try_recv().unwrap(),
            NetcomMessage::Response(NetcomResponse::Error {
                handle: 70,
                error: NetErrorType::Timeout
            })
        ));
        assert!(matches!(
            mm.try_recv_query_response().unwrap(),
            NetcomResponse::Error {
                handle: 71,
                error: NetErrorType::Timeout
            }
        ));
        assert!(f.broker.pending_cmds.is_empty());
        assert!(f.broker.pending_queries.is_empty());
    }

    #[test]
    fn test_telemetry_reaches_connected_transports_only() {
        let mut f = fixture(2);
        f.broker.transports[1].connected = false;

        f.broker.fan_out_telemetry(TelemetryEvent::MsDeregistration { issi: 77 });

        assert!(matches!(
            f.telemetry_rx[0].try_recv().unwrap(),
            TelemetryEvent::MsDeregistration { issi: 77 }
        ));
        assert!(f.telemetry_rx[1].try_recv().is_err());
    }

    #[test]
    fn test_telemetry_overflow_is_dropped_not_blocked() {
        let mut f = fixture(1);
        for issi in 0..64 {
            f.broker.fan_out_telemetry(TelemetryEvent::MsDeregistration { issi });
        }
        assert_eq!(f.telemetry_rx[0].len(), 16, "queue stays at its bound");
        assert!(f.broker.transports[0].telemetry_dropped > 0);
    }

    #[test]
    fn test_system_state_emitted_only_when_due_and_subscribed() {
        let mut f = fixture(1);
        let now = tetra_core::TdmaTime { t: 3, f: 7, m: 12, h: 99 };
        f.broker.dl_time.store(now);

        // Due, but nobody subscribed.
        f.broker.system_state = SystemStateTimer::with_first_due(TELEMETRY_SYSINFO_INTERVAL, Instant::now());
        f.broker.maybe_emit_system_state();
        assert!(f.telemetry_rx[0].try_recv().is_err());

        let slot = f.broker.telemetry_source.registry().register();
        slot.store(TelemetryEventType::SystemState.bit(), std::sync::atomic::Ordering::Relaxed);
        f.broker.telemetry_source.registry().republish();

        // Subscribed, but not yet due.
        f.broker.maybe_emit_system_state();
        assert!(f.telemetry_rx[0].try_recv().is_err());

        f.broker.system_state = SystemStateTimer::with_first_due(TELEMETRY_SYSINFO_INTERVAL, Instant::now());
        f.broker.maybe_emit_system_state();
        match f.telemetry_rx[0].try_recv().unwrap() {
            TelemetryEvent::SystemState(state) => assert!(state.tdma_time == Some(now.to_wire())),
            other => panic!("unexpected {:?}", other),
        }
    }

    fn subscribe_connectivity(f: &Fixture) {
        let slot = f.broker.telemetry_source.registry().register();
        slot.store(TelemetryEventType::Connectivity.bit(), std::sync::atomic::Ordering::Relaxed);
        f.broker.telemetry_source.registry().republish();
    }

    fn connectivity_snapshot(f: &mut Fixture, transport: TransportId) -> (Option<EndpointStatus>, Vec<EndpointStatus>) {
        f.broker
            .handle_remote_command(transport, NetcomRequest::GetConnectivity { handle: 33 });
        match f.outbound_rx[transport].try_recv().unwrap() {
            NetcomMessage::Response(NetcomResponse::Connectivity { handle, brew, netcom, .. }) => {
                assert_eq!(handle, 33);
                (brew, netcom)
            }
            other => panic!("unexpected {:?}", other),
        }
    }

    #[test]
    fn test_transport_state_change_is_reported_to_other_endpoints() {
        let mut f = fixture(3);
        subscribe_connectivity(&f);

        f.broker.handle_worker_inbound(WorkerInbound {
            transport: 1,
            event: WorkerEvent::Disconnected,
        });
        // A repeated report of the same state is not an event.
        f.broker.handle_worker_inbound(WorkerInbound {
            transport: 1,
            event: WorkerEvent::Disconnected,
        });

        for t in [0, 2] {
            match f.telemetry_rx[t].try_recv().unwrap() {
                TelemetryEvent::EndpointStateChanged { endpoint } => {
                    assert_eq!(endpoint.address, "127.0.0.1:9001");
                    assert_eq!(endpoint.state, EndpointState::Disconnected);
                    assert!(!endpoint.is_requester);
                }
                other => panic!("unexpected {:?}", other),
            }
            assert!(f.telemetry_rx[t].try_recv().is_err());
        }
        assert!(f.telemetry_rx[1].try_recv().is_err());

        f.broker.handle_worker_inbound(WorkerInbound {
            transport: 1,
            event: WorkerEvent::Connected,
        });
        assert!(f.telemetry_rx[1].try_recv().is_err(), "an endpoint is not told about itself");
        assert!(matches!(
            f.telemetry_rx[0].try_recv().unwrap(),
            TelemetryEvent::EndpointStateChanged { endpoint } if endpoint.state == EndpointState::Connected
        ));
    }

    #[test]
    fn test_get_connectivity_is_answered_by_the_broker() {
        let mut f = fixture(2);
        f.broker.handle_worker_inbound(WorkerInbound {
            transport: 0,
            event: WorkerEvent::Disconnected,
        });

        let (brew, netcom) = connectivity_snapshot(&mut f, 1);
        assert!(brew.is_none());
        let summary: Vec<(String, EndpointState, bool)> = netcom.into_iter().map(|e| (e.address, e.state, e.is_requester)).collect();
        assert_eq!(
            summary,
            vec![
                ("127.0.0.1:9000".to_string(), EndpointState::Disconnected, false),
                ("127.0.0.1:9001".to_string(), EndpointState::Connected, true),
            ]
        );
        assert!(f.endpoints[&TetraEntity::Cmce].try_recv().is_none(), "must not reach the stack");
    }

    #[test]
    fn test_brew_link_state_is_tracked_from_telemetry() {
        let mut f = fixture(1);
        let brew = |state| EndpointStatus {
            kind: EndpointKind::Brew,
            address: "core:4000".to_string(),
            username: Some("1000001".to_string()),
            tls: true,
            usage: Vec::new(),
            authorizations: Vec::new(),
            state,
            since_unix_ms: 0,
            is_requester: false,
        };
        f.broker.brew = Some(brew(EndpointState::Disconnected));

        f.broker.track_brew_connectivity(&TelemetryEvent::EndpointStateChanged {
            endpoint: brew(EndpointState::Suspended),
        });

        let (snapshot, _) = connectivity_snapshot(&mut f, 0);
        assert_eq!(snapshot, Some(brew(EndpointState::Suspended)));
    }

    /// Connect transport `t` and return the handle of the capability check sent to it.
    fn connect_and_take_capability_request(f: &mut Fixture, t: TransportId) -> u32 {
        f.broker.transports[t].connected = false;
        f.broker.handle_worker_inbound(WorkerInbound {
            transport: t,
            event: WorkerEvent::Connected,
        });
        match f.outbound_rx[t].try_recv().unwrap() {
            NetcomMessage::Request(NetcomRequest::GetCapabilities { handle }) => handle,
            other => panic!("unexpected {:?}", other),
        }
    }

    fn capabilities(handle: u32, allowed_requests: Vec<NetcomRequestType>) -> NetcomResponse {
        NetcomResponse::Capabilities {
            handle,
            capabilities: tetra_netcom::protocols::netcom::node::NodeCapabilities {
                node_type: tetra_netcom::protocols::netcom::node::NodeType::Control,
                version: "test".to_string(),
                boot_id: 1,
                allowed_requests,
                allowed_telemetry: Vec::new(),
            },
        }
    }

    fn query_lands_on(f: &mut Fixture) -> Option<TransportId> {
        f.broker
            .handle_entity_query(TetraEntity::Mm, NetcomRequest::AuthAuthorizeMs { handle: 1, issi: 7 });
        (0..f.outbound_rx.len()).find(|t| f.outbound_rx[*t].try_recv().is_ok())
    }

    #[test]
    fn test_queries_avoid_an_endpoint_lacking_the_configured_usage() {
        let mut f = fixture(2);
        let h0 = connect_and_take_capability_request(&mut f, 0);
        let h1 = connect_and_take_capability_request(&mut f, 1);

        // Until the endpoints answer, the configured usage applies.
        assert_eq!(query_lands_on(&mut f), Some(0));

        f.broker
            .handle_remote_query_response(0, capabilities(h0, vec![NetcomRequestType::GetCapabilities]));
        f.broker.handle_remote_query_response(
            1,
            capabilities(
                h1,
                vec![
                    NetcomRequestType::AuthAuthorizeMs,
                    NetcomRequestType::AuthVerifyMsResponse,
                    NetcomRequestType::GetSubscriberProvisioning,
                ],
            ),
        );
        assert_eq!(query_lands_on(&mut f), Some(1));

        // A reconnect forgets the verdict until the endpoint answers again.
        connect_and_take_capability_request(&mut f, 0);
        assert_eq!(query_lands_on(&mut f), Some(0));
    }

    #[test]
    fn test_failed_capability_check_keeps_the_configured_usage() {
        let mut f = fixture(1);
        let h = connect_and_take_capability_request(&mut f, 0);
        f.broker.handle_remote_query_response(
            0,
            NetcomResponse::Error {
                handle: h,
                error: NetErrorType::InvalidCommand("old peer".into()),
            },
        );
        assert!(
            f.endpoints[&TetraEntity::Mm].try_recv_query_response().is_none(),
            "no entity is waiting for the capability check"
        );
        assert_eq!(query_lands_on(&mut f), Some(0));
    }

    #[test]
    fn test_broker_exits_when_the_telemetry_source_closes() {
        let f = fixture(1);
        let broker = f.broker;
        drop(f.endpoints);
        let handle = thread::spawn(move || broker.run());
        handle.join().expect("broker should exit cleanly");
    }

    #[test]
    fn test_subscriber_service_updates_are_subscribed_and_reach_mm() {
        use tetra_netcom::protocols::netcom::subscriber_provisioning::SubscriberProvisioningVersion;
        let mut f = fixture(2);
        f.broker.transports[1].usage.clear();
        let update = TelemetryEvent::SubscriberProvisioning {
            version: SubscriberProvisioningVersion {
                generation: 1,
                revision: 2,
            },
            change: None,
        };
        for t in [0, 1] {
            let handle = connect_and_take_capability_request(&mut f, t);
            let allowed = NetcomRequestType::for_usage(NetcomServiceUsage::SubscriberService).to_vec();
            let NetcomResponse::Capabilities { mut capabilities, .. } = capabilities(handle, allowed) else {
                unreachable!()
            };
            capabilities.allowed_telemetry = vec![TelemetryEventType::SubscriberProvisioning];
            f.broker
                .handle_remote_query_response(t, NetcomResponse::Capabilities { handle, capabilities });
            f.broker.handle_worker_inbound(WorkerInbound {
                transport: t,
                event: WorkerEvent::Telemetry(update.clone()),
            });
        }

        // Only the endpoint configured as the subscriber service is subscribed to and heard
        assert!(matches!(
            f.outbound_rx[0].try_recv().unwrap(),
            NetcomMessage::Request(NetcomRequest::TelemetrySubscribe { kinds, .. })
                if kinds == vec![TelemetryEventType::SubscriberProvisioning]
        ));
        assert!(f.outbound_rx[1].try_recv().is_err());
        let mm = &f.endpoints[&TetraEntity::Mm];
        assert!(matches!(
            mm.try_recv_remote_telemetry(),
            Some(TelemetryEvent::SubscriberProvisioning { .. })
        ));
        assert!(mm.try_recv_remote_telemetry().is_none());
    }
}
