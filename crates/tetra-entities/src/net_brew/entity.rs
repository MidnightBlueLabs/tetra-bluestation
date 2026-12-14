//! Brew protocol entity bridging a remote network backend to UMAC/MLE
//!
//! Call state lives entirely in the global circuit store: a call this entity bridges carries
//! the Brew session uuid on its downlink, so a signal naming that session is enough to look
//! up everything else.
//!
//! Transport-agnostic: the concrete transport (WebSocket, QUIC, TCP, …) is
//! injected at construction time via [`BrewEntity::new`].

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use tetra_pdus::cmce::enums::transmission_grant::TransmissionGrant;
use tetra_saps::control::call_signal::{BrewEvent, CmceEvent};
use tetra_saps::control::enums::sds_user_data::SdsUserData;
use tetra_saps::control::sds::CmceSdsData;
use uuid::Uuid;

use tetra_config::bluestation_bs::{CfgBrew, CircuitStreamDest, NetworkCallRequest, SharedConfig, StackState, TetraCircuit};
use tetra_core::{TdmaTime, tetra_entities::TetraEntity};
use tetra_netcom::protocols::brew::protocol::BrewCircularCall;
use tetra_netcom::protocols::netcom::{request::NetcomRequest, response::NetcomResponse};
use tetra_netcom::transports::NetworkTransport;
use tetra_saps::control::subscriber::MmSubscriberEvent;
use tetra_saps::{Sap, SapMsg, SapMsgInner, tmd::TmdCircuitDataReq};

use super::components::jitter_buffer::VoiceJitterBuffer;
use super::worker::{BrewCommand, BrewEvent as WorkerEvent, BrewWorker};
use crate::netcom::entity::NetcomEntityLink;
use crate::netcom::helpers::brew_endpoint_status;
use crate::netcom::telemetry::TelemetrySink;
use crate::{MessageQueue, TetraEntityTrait};
use tetra_netcom::client::connectivity::endpoint_label;
use tetra_netcom::client::format_duration;
use tetra_netcom::protocols::netcom::telemetry::{EndpointKind, EndpointState, TelemetryEvent};

// ─── BrewEntity ───────────────────────────────────────────────────

/// The Brew entity. It forwards the registrations and group changes of MM, the call events and
/// SDS of CMCE, and the uplink speech from UMAC to the worker thread. In
/// [`tick_start`](TetraEntityTrait::tick_start), it turns the worker's events into call events
/// and SDS for CMCE, and plays the downlink speech out to UMAC through a jitter buffer. Over
/// Netcom, it answers `ControlLst`, which takes the cell into local site trunking by
/// disconnecting from the backend, or back out of it.
pub struct BrewEntity {
    config: SharedConfig,
    state: StackState,
    control: Option<NetcomEntityLink>,

    /// Also contained in the SharedConfig, but kept for fast, convenient access
    brew_config: CfgBrew,

    dltime: TdmaTime,

    /// Receive events from the worker thread
    event_receiver: Receiver<WorkerEvent>,
    /// Send commands to the worker thread
    command_sender: Sender<BrewCommand>,

    /// Per-session jitter/playout buffer for downlink voice from the backend.
    dl_jitter: HashMap<Uuid, VoiceJitterBuffer>,

    /// Worker thread handle for graceful shutdown
    worker_handle: Option<thread::JoinHandle<()>>,
    /// Tells the worker to stop, including while it waits to reconnect
    shutdown: Arc<AtomicBool>,

    /// Reports link state changes to the netcom broker
    telemetry: Option<TelemetrySink>,
    /// Last link state reported to the netcom broker
    link_state: EndpointState,
    /// `brew host:port`, prefixing every log line about the link
    label: String,
    /// When the link came up, while it is up
    connected_at: Option<Instant>,
    /// The last connection failure reported, while the server stays unreachable
    last_failure: Option<String>,
}

impl BrewEntity {
    /// Create a new BrewEntity with the given transport and optional control endpoint.
    ///
    /// The transport is moved into a worker thread. Any [`NetworkTransport`]
    /// implementation can be used (WebSocket, QUIC, TCP, …).
    pub fn new<T: NetworkTransport + 'static>(
        config: SharedConfig,
        state: StackState,
        control: Option<NetcomEntityLink>,
        transport: T,
    ) -> Self {
        // Create channels
        let (event_sender, event_receiver) = unbounded::<WorkerEvent>();
        let (command_sender, command_receiver) = unbounded::<BrewCommand>();

        // Spawn worker thread with the provided transport
        let brew_config = config.config().as_ref().brew.clone().unwrap(); // Never fails
        let worker_config = config.clone();
        let shutdown = Arc::new(AtomicBool::new(false));
        let worker_shutdown = shutdown.clone();
        let handle = thread::Builder::new()
            .name("brew-worker".to_string())
            .spawn(move || {
                let mut worker = BrewWorker::new(worker_config, event_sender, command_receiver, transport, worker_shutdown);
                worker.run();
            })
            .expect("failed to spawn BrewWorker thread");

        let telemetry = control.as_ref().map(|c| c.telemetry_sink());
        let label = endpoint_label(EndpointKind::Brew, &format!("{}:{}", brew_config.host, brew_config.port));
        Self {
            config,
            state,
            control,
            telemetry,
            link_state: EndpointState::Disconnected,
            label,
            connected_at: None,
            last_failure: None,
            brew_config,
            dltime: TdmaTime::default(),
            event_receiver,
            command_sender,
            dl_jitter: HashMap::new(),
            worker_handle: Some(handle),
            shutdown,
        }
    }

    /// Wait for the first connection before starting the stack. Call only on a newly
    /// constructed entity, before any ticks. A timeout leaves the worker retrying.
    /// Traffic after the first Connected event stays queued for normal tick processing.
    pub fn wait_for_initial_connection(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            match self.event_receiver.recv_deadline(deadline) {
                // No calls exist yet; reuse the normal link handling.
                Ok(WorkerEvent::Connected) => {
                    self.link_up(&mut MessageQueue::new());
                    return true;
                }
                Ok(WorkerEvent::Disconnected(reason)) => self.link_down(&mut MessageQueue::new(), reason),
                // The worker emits Connected before receiving any backend traffic.
                Ok(_) => unreachable!("Brew traffic before the initial connection"),
                Err(_) => return false,
            }
        }
        false
    }

    /// The circuit a Brew session is attached to, while the call exists.
    fn circuit_by_uuid(&self, uuid: Uuid) -> Option<TetraCircuit> {
        self.state.with_circuits(|c| c.get_circuit_by_uuid(uuid).cloned())
    }

    fn circuit_by_callid(&self, call_id: u16) -> Option<TetraCircuit> {
        self.state.with_circuits(|c| c.get_circuit_by_callid(call_id).cloned())
    }

    /// The call a Brew session belongs to, once CMCE has a circuit for it.
    fn callid_by_uuid(&self, uuid: Uuid) -> Option<u16> {
        self.state.with_circuits(|c| c.get_callid_by_uuid(uuid))
    }

    /// The call a backend event refers to. Nothing can be done for a session without a call:
    /// the setup that would create one is still with CMCE, or the call is long gone.
    fn resolve_call(&self, uuid: Uuid, what: &str) -> Option<u16> {
        let call_id = self.callid_by_uuid(uuid);
        if call_id.is_none() {
            tracing::debug!("BrewEntity: {} for uuid={} without a call", what, uuid);
        }
        call_id
    }

    /// The Brew session carrying a call: the one on its circuit, or, once the call is torn
    /// down, the one CMCE handed over at teardown.
    fn session_of(&self, call_id: u16) -> Option<Uuid> {
        self.state.with_circuits(|c| {
            let live = c
                .get_circuit_by_callid(call_id)
                .and_then(|circuit| circuit.brew_uuid().or(circuit.brew_origin_uuid));
            match live {
                Some(uuid) => Some(uuid),
                None => c.take_closing_session(call_id),
            }
        })
    }

    /// The circuit whose calling party transmits on this timeslot.
    fn circuit_by_ul_ts(&self, ts: u8) -> Option<TetraCircuit> {
        self.state.with_circuits(|c| {
            let call_id = c.get_callid_by_ul_ts(ts)?;
            c.get_circuit_by_callid(call_id).cloned()
        })
    }

    /// A session is known while its call exists, or while its parameters still await pickup
    /// by CMCE (setup in flight).
    fn is_known_session(&self, uuid: Uuid) -> bool {
        self.state.with_circuits(|c| c.is_known_session(uuid))
    }

    /// Deposit the parameters of a call for CMCE to pick up with the accompanying signal.
    fn put_network_request(&self, uuid: Uuid, request: NetworkCallRequest) {
        self.state.with_circuits(|c| c.put_network_request(uuid, request));
    }

    /// Collect the parameters CMCE deposited for a signalled call.
    fn take_network_request(&self, uuid: Uuid) -> Option<NetworkCallRequest> {
        self.state.with_circuits(|c| c.take_network_request(uuid))
    }

    /// Drop a call the backend tore down before CMCE picked it up: the deposited parameters
    /// are all there is of it, so the call never starts.
    fn cancel_pending_call(&self, uuid: Uuid, what: &str) {
        if self.take_network_request(uuid).is_some() {
            tracing::info!("BrewEntity: {} uuid={} cancels a call CMCE has not picked up yet", what, uuid);
        } else {
            tracing::debug!("BrewEntity: {} for unknown uuid={}", what, uuid);
        }
    }

    /// Detach the Brew session from its call, leaving the circuit purely local. Used once the
    /// upstream session is over while the call itself may live on (hangtime, new speaker).
    fn detach_session(&self, uuid: Uuid) {
        self.state.with_circuits(|c| c.detach_session(uuid));
    }

    /// Signal CMCE what the backend did to a call. The event names the call and nothing else:
    /// call parameters, where any exist, travel through the network call request store.
    fn signal_cmce(queue: &mut MessageQueue, event: BrewEvent) {
        queue.push_back(SapMsg {
            sap: Sap::Control,
            src: TetraEntity::Brew,
            dest: TetraEntity::Cmce,
            msg: SapMsgInner::BrewCallEvent(event),
        });
    }

    /// Playout buffer for a session, created on first use.
    fn jitter_buffer(&mut self, uuid: Uuid) -> &mut VoiceJitterBuffer {
        let latency = self.brew_config.jitter_initial_latency_frames as usize;
        self.dl_jitter
            .entry(uuid)
            .or_insert_with(|| VoiceJitterBuffer::with_initial_latency(latency))
    }

    /// Retrieves current connection status from global state
    fn state_is_connected(&self) -> bool {
        self.state.with_global_state(|x| x.network_connected)
    }

    /// Retrieves whether the SwMI has forced us in LST mode
    fn state_forced_in_lst(&self) -> bool {
        self.state.with_global_state(|x| x.swmi_override_to_lst)
    }

    /// The link came up: go online, unless the SwMI holds us in LST, and announce the
    /// subscribers. Reports the connection in one line.
    fn link_up(&mut self, _queue: &mut MessageQueue) {
        self.report_link_state(EndpointState::Connected);
        self.connected_at = Some(Instant::now());
        self.last_failure = None;
        let login = self
            .brew_config
            .username
            .as_deref()
            .map_or("anonymous".to_string(), |u| format!("as {u}"));
        let how = format!("{}, {login}", if self.brew_config.tls { "wss" } else { "ws" });

        let online = self.state.with_global_state(|x| {
            x.network_connected = !x.swmi_override_to_lst;
            x.network_connected
        });
        if !online {
            tracing::info!(
                "{}: connected ({how}), but the SwMI holds this base station in local site trunking",
                self.label
            );
            return;
        }
        let (subscribers, affiliations) = self.resync_subscribers();
        tracing::info!(
            "{}: connected ({how}); registered {subscribers} subscriber(s) with {affiliations} group affiliation(s)",
            self.label
        );
    }

    /// The link went down, or a connection attempt failed: go offline and release the calls
    /// that ride the backhaul. Reports a lost link in one line, and an unreachable server once
    /// per distinct failure.
    fn link_down(&mut self, queue: &mut MessageQueue, reason: String) {
        let suspended = self.state_forced_in_lst();
        self.report_link_state(if suspended {
            EndpointState::Suspended
        } else {
            EndpointState::Disconnected
        });
        self.state.with_global_state(|x| x.network_connected = false);
        let released = self.release_all_calls(queue);
        let released = match released {
            0 => String::new(),
            n => format!("; released {n} call(s)"),
        };
        let retry = format_duration(self.brew_config.reconnect_delay);

        if suspended {
            self.connected_at = None;
            tracing::info!(
                "{}: closed, the SwMI put this base station in local site trunking{released}",
                self.label
            );
        } else if let Some(up) = self.connected_at.take() {
            tracing::warn!(
                "{}: disconnected after {}: {reason}{released}; reconnecting every {retry}",
                self.label,
                format_duration(up.elapsed())
            );
        } else if self.last_failure.as_ref() != Some(&reason) {
            tracing::warn!("{}: unreachable: {reason}; retrying every {retry}", self.label);
            self.last_failure = Some(reason);
        } else {
            tracing::debug!("{}: still unreachable: {reason}", self.label);
        }
    }

    /// Report a change of the link state to the netcom broker. It keeps the connectivity table,
    /// so this is sent regardless of telemetry subscriptions. The worker repeats its
    /// disconnected event on every failed reconnect, which is only reported once.
    fn report_link_state(&mut self, state: EndpointState) {
        if self.link_state == state {
            return;
        }
        self.link_state = state;
        if let Some(sink) = &self.telemetry {
            sink.send(TelemetryEvent::EndpointStateChanged {
                endpoint: brew_endpoint_status(&self.brew_config, state),
            });
        }
    }

    /// Process all pending events from the worker thread
    fn process_events(&mut self, queue: &mut MessageQueue) {
        while let Ok(event) = self.event_receiver.try_recv() {
            match event {
                WorkerEvent::Connected => {
                    self.link_up(queue);
                    return;
                }
                WorkerEvent::Disconnected(reason) => {
                    self.link_down(queue, reason);
                    return;
                }
                _ => {}
            }

            // All other events are handled below.
            // Check if we're forced in LST mode by the SwMI
            if self.state_forced_in_lst() {
                tracing::debug!("BrewEntity: WorkerEvent dropped as we're forced in LST: {:?}", event);
                continue;
            }

            // We can proceed processing the event
            match event {
                WorkerEvent::GroupCallStart {
                    uuid,
                    source_issi,
                    dest_gssi,
                    priority,
                    service,
                } => {
                    tracing::info!("BrewEntity: GROUP_TX service={} (0=TETRA ACELP, expect 0)", service);
                    self.handle_group_call_start(queue, uuid, source_issi, dest_gssi, priority);
                }
                WorkerEvent::GroupCallEnd { uuid, cause } => {
                    self.handle_group_call_end(queue, uuid, cause);
                }
                WorkerEvent::CircuitSetupRequest { uuid, call } => {
                    // A call the backend offers has no circuit yet, so it is named by session.
                    self.put_network_request(uuid, Self::brew_to_network_request(&call));
                    Self::signal_cmce(queue, BrewEvent::SetupRequest { brew_uuid: uuid });
                }
                WorkerEvent::CircuitSetupAccept { uuid } => {
                    if let Some(call_id) = self.resolve_call(uuid, "SETUP_ACCEPT") {
                        Self::signal_cmce(queue, BrewEvent::SetupAccept { call_id });
                    }
                }
                WorkerEvent::CircuitSetupReject { uuid, cause } => {
                    self.dl_jitter.remove(&uuid);
                    match self.callid_by_uuid(uuid) {
                        Some(call_id) => Self::signal_cmce(queue, BrewEvent::SetupReject { call_id, cause }),
                        None => self.cancel_pending_call(uuid, "SETUP_REJECT"),
                    }
                }
                WorkerEvent::CircuitAlert { uuid } => {
                    if let Some(call_id) = self.resolve_call(uuid, "CALL_ALERT") {
                        Self::signal_cmce(queue, BrewEvent::Alert { call_id });
                    }
                }
                WorkerEvent::CircuitConnectRequest { uuid, call } => {
                    if let Some(call_id) = self.resolve_call(uuid, "CONNECT_REQUEST") {
                        self.put_network_request(uuid, Self::brew_to_network_request(&call));
                        Self::signal_cmce(queue, BrewEvent::ConnectRequest { call_id });
                    }
                }
                WorkerEvent::CircuitConnectConfirm { uuid, .. } => {
                    if let Some(call_id) = self.resolve_call(uuid, "CONNECT_CONFIRM") {
                        Self::signal_cmce(queue, BrewEvent::ConnectConfirm { call_id });
                    }
                }
                WorkerEvent::CircuitSimplexGranted { uuid, .. } => {
                    if let Some(call_id) = self.resolve_call(uuid, "SIMPLEX_GRANTED") {
                        Self::signal_cmce(queue, BrewEvent::SimplexGranted { call_id });
                    }
                }
                WorkerEvent::CircuitSimplexIdle { uuid, .. } => {
                    if let Some(call_id) = self.resolve_call(uuid, "SIMPLEX_IDLE") {
                        Self::signal_cmce(queue, BrewEvent::SimplexIdle { call_id });
                    }
                }
                WorkerEvent::CircuitRelease { uuid, cause } => {
                    self.dl_jitter.remove(&uuid);
                    match self.callid_by_uuid(uuid) {
                        Some(call_id) => Self::signal_cmce(queue, BrewEvent::Release { call_id, cause }),
                        None => self.cancel_pending_call(uuid, "CALL_RELEASE"),
                    }
                }
                WorkerEvent::VoiceFrame { uuid, data, .. } => {
                    self.handle_voice_frame(uuid, data);
                }
                WorkerEvent::Dtmf { uuid, digit } => {
                    if let Some(call_id) = self.resolve_call(uuid, "DTMF") {
                        Self::signal_cmce(queue, BrewEvent::Dtmf { call_id, digit });
                    }
                }
                WorkerEvent::DtmfSignalling { uuid, signal } => {
                    if let Some(call_id) = self.resolve_call(uuid, "DTMF signalling") {
                        Self::signal_cmce(queue, BrewEvent::DtmfSignalling { call_id, signal });
                    }
                }
                WorkerEvent::SdsTransfer {
                    uuid,
                    source,
                    destination,
                    data,
                    length_bits,
                } => {
                    self.handle_sds_transfer(queue, uuid, source, destination, data, length_bits);
                }
                WorkerEvent::SdsReport { uuid, status } => {
                    tracing::debug!("BrewEntity: SDS report uuid={} status={}", uuid, status);
                }
                WorkerEvent::SubscriberEvent { msg_type, issi, groups } => {
                    tracing::debug!("BrewEntity: subscriber event type={} issi={} groups={:?}", msg_type, issi, groups);
                }
                WorkerEvent::ServerError { error_type, data } => {
                    tracing::error!("BrewEntity: server error type={} data={} bytes", error_type, data.len());
                }
                WorkerEvent::Connected | WorkerEvent::Disconnected(_) => {
                    unreachable!("already handled")
                }
            }
        }
    }

    /// MM owns the subscriber store; Brew only forwards the change upstream. A subscriber
    /// leaving is announced as a deaffiliation of its groups followed by a deregistration, so
    /// the backend sees DEAFFILIATE before DEREGISTER without Brew tracking any groups itself.
    fn rx_subscriber_event(&mut self, event: MmSubscriberEvent) {
        let (issi, command) = match event {
            MmSubscriberEvent::Register { issi } => (issi, BrewCommand::RegisterSubscriber { issi }),
            MmSubscriberEvent::Deregister { issi } => (issi, BrewCommand::DeregisterSubscriber { issi }),
            MmSubscriberEvent::Affiliate { issi, groups } => (issi, BrewCommand::AffiliateGroups { issi, groups }),
            MmSubscriberEvent::Deaffiliate { issi, groups } => (issi, BrewCommand::DeaffiliateGroups { issi, groups }),
        };

        if !super::is_brew_issi_routable(&self.config, issi) {
            tracing::debug!("BrewEntity: subscriber event {:?} (filtered, not sent to Brew)", command);
            return;
        }

        tracing::info!("BrewEntity: subscriber event → {:?}", command);
        let _ = self.command_sender.send(command);
    }

    /// Announce every registered subscriber and its group affiliations to the backend. Returns
    /// how many subscribers and affiliations were announced.
    fn resync_subscribers(&self) -> (usize, usize) {
        let subscribers: Vec<(u32, Vec<u32>)> = self.state.with_subscribers(|s| {
            s.get_subscribers()
                .values()
                .map(|sub| (sub.issi, sub.attached_groups.iter().copied().collect()))
                .collect()
        });

        let (mut registered, mut affiliations) = (0, 0);
        for (issi, groups) in subscribers {
            if !super::is_brew_issi_routable(&self.config, issi) {
                tracing::debug!("BrewEntity: resync skipping issi={} (filtered)", issi);
                continue;
            }
            let _ = self.command_sender.send(BrewCommand::RegisterSubscriber { issi });
            registered += 1;
            tracing::debug!("BrewEntity: resync issi={} groups={:?}", issi, groups);
            if !groups.is_empty() {
                affiliations += groups.len();
                let _ = self.command_sender.send(BrewCommand::AffiliateGroups { issi, groups });
            }
        }
        (registered, affiliations)
    }

    /// Handle a transmission started by the backend: a new group call, or a new speaker on an
    /// existing one. CMCE owns circuit allocation and reuse, so only the parties are handed over.
    fn handle_group_call_start(&mut self, queue: &mut MessageQueue, uuid: Uuid, source_issi: u32, dest_gssi: u32, priority: u8) {
        // Repeated GROUP_TX for a session that already holds the floor: nothing changed.
        if let Some(circuit) = self.circuit_by_uuid(uuid)
            && circuit.is_tx()
            && circuit.floor == Some(source_issi)
        {
            tracing::trace!("BrewEntity: repeated GROUP_TX on uuid={} speaker={}", uuid, source_issi);
            return;
        }

        tracing::info!(
            "BrewEntity: network transmission uuid={} src={} gssi={}",
            uuid,
            source_issi,
            dest_gssi
        );

        self.put_network_request(
            uuid,
            NetworkCallRequest {
                source: source_issi,
                destination: dest_gssi,
                priority,
                ..Default::default()
            },
        );
        Self::signal_cmce(queue, BrewEvent::TxStart { brew_uuid: uuid });

        // Buffer downlink voice from here on: the backend streams while CMCE still sets up.
        self.jitter_buffer(uuid);
    }

    /// Handle GROUP_IDLE: the backend transmission is over. CMCE decides whether the call
    /// enters hangtime or is released.
    fn handle_group_call_end(&mut self, queue: &mut MessageQueue, uuid: Uuid, cause: u8) {
        self.dl_jitter.remove(&uuid);

        let Some(call_id) = self.callid_by_uuid(uuid) else {
            // The transmission ended before CMCE turned it into a call.
            self.cancel_pending_call(uuid, "GROUP_IDLE");
            return;
        };

        tracing::info!(
            "BrewEntity: network transmission ended uuid={} call_id={} cause={}",
            uuid,
            call_id,
            cause
        );
        Self::signal_cmce(queue, BrewEvent::TxEnd { call_id });
    }

    /// Handle a voice frame from Brew — buffer it for downlink playout
    fn handle_voice_frame(&mut self, uuid: Uuid, data: Vec<u8>) {
        if !self.is_known_session(uuid) {
            // Might arrive before the call is set up or after it was torn down.
            tracing::trace!("BrewEntity: voice frame for unknown uuid={} ({} bytes)", uuid, data.len());
            return;
        }

        // STE format: byte 0 = header (control bits), bytes 1-35 = 274 ACELP bits for TCH/S.
        // Strip the STE header and buffer only the ACELP payload.
        if data.len() < 36 {
            tracing::warn!("BrewEntity: voice frame too short ({} bytes, expected 36 STE bytes)", data.len());
            return;
        }
        let acelp_data = data[1..].to_vec(); // 35 bytes = 280 bits, of which 274 are ACELP

        self.jitter_buffer(uuid).push(acelp_data);
    }

    /// Feed one buffered frame to every traffic slot whose call is fed from the backend.
    fn drain_jitter_playout(&mut self, queue: &mut MessageQueue) {
        if self.dltime.f == 18 || self.dl_jitter.is_empty() {
            return;
        }
        let ts = self.dltime.t;

        // The circuit view decides which session plays out where, and which are gone for good.
        let (playing, stale): (Vec<Uuid>, Vec<Uuid>) = self.state.with_circuits(|c| {
            let mut playing = Vec::new();
            let mut stale = Vec::new();
            for uuid in self.dl_jitter.keys().copied() {
                match c.get_circuit_by_uuid(uuid) {
                    Some(circuit) if circuit.dl_ts() == ts => playing.push(uuid),
                    Some(_) => {}
                    // No call yet: a setup is still in flight, keep buffering.
                    None if c.has_network_request(uuid) => {}
                    None => stale.push(uuid),
                }
            }
            (playing, stale)
        });

        for uuid in stale {
            tracing::debug!("BrewEntity: dropping playout buffer of gone session uuid={}", uuid);
            self.dl_jitter.remove(&uuid);
        }

        for uuid in playing {
            let Some(jitter) = self.dl_jitter.get_mut(&uuid) else {
                continue;
            };
            jitter.maybe_warn_unhealthy(uuid);
            let target_frames = jitter.target_frames();
            let Some(frame) = jitter.pop_ready() else {
                continue;
            };

            tracing::trace!(
                "BrewEntity: playout uuid={} ts={} rx_seq={} age_ms={} target_frames={}",
                uuid,
                ts,
                frame.rx_seq,
                frame.rx_at.elapsed().as_millis(),
                target_frames
            );
            queue.push_back(SapMsg {
                sap: Sap::TmdSap,
                src: TetraEntity::Brew,
                dest: TetraEntity::Umac,
                msg: SapMsgInner::TmdCircuitDataReq(TmdCircuitDataReq {
                    ts,
                    data: frame.acelp_data,
                }),
            });
        }
    }

    /// Tear down every call that rides the backhaul (on disconnect). Returns how many.
    fn release_all_calls(&mut self, queue: &mut MessageQueue) -> usize {
        let sessions: Vec<(u16, Uuid, bool, bool)> = self.state.with_circuits(|c| {
            c.get_circuits()
                .values()
                .filter_map(|circuit| {
                    circuit
                        .brew_uuid()
                        .map(|uuid| (circuit.call_id, uuid, circuit.is_group_call(), circuit.ul1_source.is_local()))
                })
                .collect()
        });

        let count = sessions.len();
        for (call_id, uuid, is_group, local_speaker) in sessions {
            if !is_group {
                // An individual/PBX call has no leg left without the backhaul.
                Self::signal_cmce(queue, BrewEvent::Release { call_id, cause: 0 });
            } else if local_speaker {
                // The group call is carried on air by a local speaker: only forwarding stops.
                self.detach_session(uuid);
            } else {
                // The backend fed this group call, nothing more will arrive.
                Self::signal_cmce(queue, BrewEvent::TxEnd { call_id });
            }
        }

        self.dl_jitter.clear();
        count
    }
}

// ─── TetraEntityTrait implementation ──────────────────────────────

impl TetraEntityTrait for BrewEntity {
    fn entity(&self) -> TetraEntity {
        TetraEntity::Brew
    }

    fn set_config(&mut self, config: SharedConfig) {
        self.config = config;
    }

    fn tick_start(&mut self, queue: &mut MessageQueue) {
        self.dltime = self.state.get_dl_time();

        // See if any SwMI commands came in
        if let Some(cep) = &self.control {
            while let Some(cmd) = cep.try_recv() {
                match cmd {
                    NetcomRequest::ControlLst { handle, enter_lst } => {
                        let was_forced = self
                            .state
                            .with_global_state(|gs| std::mem::replace(&mut gs.swmi_override_to_lst, enter_lst));
                        if was_forced != enter_lst {
                            if !enter_lst {
                                tracing::info!("{}: the SwMI ended local site trunking, reconnecting", self.label);
                            }
                            let cmd = if enter_lst { BrewCommand::Suspend } else { BrewCommand::Resume };
                            let _ = self.command_sender.send(cmd);
                        }
                        cep.put_response(NetcomResponse::Ok { handle });
                    }
                    _ => {
                        panic!("Unsupported command {:?}", cmd);
                    }
                }
            }
        }

        // Process all pending events from the worker thread
        self.process_events(queue);
        // Feed one buffered frame at each traffic playout opportunity.
        self.drain_jitter_playout(queue);
    }

    fn rx_prim(&mut self, _queue: &mut MessageQueue, message: SapMsg) {
        if self.state_forced_in_lst() {
            tracing::debug!("BrewEntity: rx_prim dropped as we're forced in LST");
            return;
        }

        match message.msg {
            // UL voice from UMAC — forward to the backend if this timeslot is being forwarded
            SapMsgInner::TmdCircuitDataInd(prim) => {
                self.handle_ul_voice(prim.ts, prim.data);
            }
            // Call lifecycle notifications from CMCE
            SapMsgInner::CmceCallEvent(event) => {
                self.rx_cmce_event(event);
            }
            SapMsgInner::MmSubscriberEvent(event) => {
                self.rx_subscriber_event(event);
            }
            SapMsgInner::CmceSdsData(sds) => {
                self.handle_sds_send(sds);
            }
            _ => {
                tracing::debug!("BrewEntity: unexpected rx_prim from {:?} on {:?}", message.src, message.sap);
            }
        }
    }
}

// ─── Call events from CMCE ────────────────────────────────────────

impl BrewEntity {
    fn rx_cmce_event(&mut self, event: CmceEvent) {
        match event {
            // A call the backend offered that never became one: it is named by its session.
            CmceEvent::SetupReject { brew_uuid, cause } => {
                self.dl_jitter.remove(&brew_uuid);
                let _ = self.command_sender.send(BrewCommand::SendSetupReject { uuid: brew_uuid, cause });
                return;
            }
            // A local party taking the floor is what opens a session in the first place.
            CmceEvent::TxStart { call_id } => {
                self.handle_local_tx_start(call_id);
                return;
            }
            _ => {}
        }

        let call_id = event.get_call_id().expect("only the reject names no call");
        let Some(uuid) = self.session_of(call_id) else {
            tracing::warn!("BrewEntity: {:?} for a call without a Brew session", event);
            return;
        };

        match event {
            CmceEvent::TxStart { .. } | CmceEvent::SetupReject { .. } => unreachable!("handled above"),
            CmceEvent::TxEnd { .. } => {
                self.handle_local_tx_end(uuid);
            }
            CmceEvent::SetupRequest { .. } | CmceEvent::ConnectRequest { .. } => {
                let Some(request) = self.take_network_request(uuid) else {
                    tracing::warn!("BrewEntity: {:?} without call parameters", event);
                    return;
                };
                let call = Self::network_request_to_brew(&request);
                let _ = if matches!(event, CmceEvent::SetupRequest { .. }) {
                    self.command_sender.send(BrewCommand::SendSetupRequest { uuid, call })
                } else {
                    self.command_sender.send(BrewCommand::SendConnectRequest { uuid, call })
                };
            }
            CmceEvent::SetupAccept { .. } => {
                let _ = self.command_sender.send(BrewCommand::SendSetupAccept { uuid });
            }
            CmceEvent::Alert { .. } => {
                let _ = self.command_sender.send(BrewCommand::SendCallAlert { uuid });
            }
            CmceEvent::ConnectConfirm { .. } => {
                let _ = self.command_sender.send(BrewCommand::SendConnectConfirm {
                    uuid,
                    grant: TransmissionGrant::Granted.into_raw() as u8,
                    // ETSI Table 14.81: 0 = allowed to request transmission.
                    permission: 0,
                });
            }
            CmceEvent::Release { cause, .. } => {
                self.dl_jitter.remove(&uuid);
                let _ = self.command_sender.send(BrewCommand::SendCallRelease { uuid, cause });
            }
            CmceEvent::Dtmf { digit, .. } => {
                let active = self
                    .circuit_by_callid(call_id)
                    .is_some_and(|call| call.is_individual_call() && call.is_over_brew() && !call.is_alerting() && !call.is_releasing());
                if !self.state_is_connected() || !active {
                    tracing::warn!("BrewEntity: dropping DTMF for disconnected or inactive call_id={call_id}");
                    return;
                }
                if self
                    .command_sender
                    .send(BrewCommand::SendDtmf {
                        uuid,
                        length_bits: 8,
                        data: vec![digit],
                    })
                    .is_err()
                {
                    tracing::warn!("BrewEntity: DTMF worker closed for call_id={call_id}");
                }
            }
            CmceEvent::DtmfSignalling { signal, .. } => {
                let active = self
                    .circuit_by_callid(call_id)
                    .is_some_and(|call| call.is_individual_call() && call.is_over_brew() && !call.is_alerting() && !call.is_releasing());
                if !self.state_is_connected() || !active {
                    tracing::warn!("BrewEntity: dropping DTMF signalling for disconnected or inactive call_id={call_id}");
                    return;
                }
                if self.command_sender.send(BrewCommand::SendDtmfSignalling { uuid, signal }).is_err() {
                    tracing::warn!("BrewEntity: DTMF worker closed for call_id={call_id}");
                }
            }
        }
    }
}

// ─── UL call forwarding to the backend ────────────────────────────

impl BrewEntity {
    /// Handle notification that a local party started transmitting. If the party is routable,
    /// open (or reuse) a Brew session on the call and forward the transmission upstream.
    fn handle_local_tx_start(&mut self, call_id: u16) {
        if !self.state_is_connected() {
            tracing::trace!("BrewEntity: not connected, ignoring local transmission start");
            return;
        }
        let Some(circuit) = self.circuit_by_callid(call_id) else {
            tracing::warn!("BrewEntity: transmission start for unknown call_id={}", call_id);
            return;
        };

        let source_issi = circuit.floor.unwrap_or(circuit.caller);
        let dest_gssi = circuit.callee;
        if !super::is_brew_issi_routable(&self.config, source_issi) {
            tracing::debug!(
                "BrewEntity: suppressing GROUP_TX for source_issi={} (filtered, not sent to Brew)",
                source_issi
            );
            return;
        }

        // Keep the session while we are the ones feeding it; a session fed by the backend
        // belongs to the previous speaker, so a talker change starts a fresh one.
        let uuid = match circuit.brew_uuid() {
            Some(uuid) if circuit.ul1_source.is_local() => uuid,
            _ => {
                let uuid = Uuid::new_v4();
                let ts = circuit.dl_ts();
                self.state.with_circuits(|c| {
                    c.update_circuit_with(call_id, |circ| {
                        circ.dl1_source = CircuitStreamDest::LocalAndRemote(Some(ts), Some(uuid))
                    })
                });
                uuid
            }
        };

        tracing::info!(
            "BrewEntity: forwarding local transmission call_id={} src={} dest={} uuid={}",
            call_id,
            source_issi,
            dest_gssi,
            uuid
        );
        let _ = self.command_sender.send(BrewCommand::SendGroupTx {
            uuid,
            source_issi,
            dest_gssi,
            priority: 0,
            service: 0, // TETRA encoded speech
        });
    }

    /// Handle notification that the transmission we forward has stopped. The call itself may
    /// live on (hangtime, new speaker), so only the upstream session is closed.
    fn handle_local_tx_end(&mut self, uuid: Uuid) {
        tracing::info!("BrewEntity: local transmission stopped, sending GROUP_IDLE uuid={}", uuid);
        let _ = self.command_sender.send(BrewCommand::SendGroupIdle {
            uuid,
            cause: 0, // Normal release
        });
        self.dl_jitter.remove(&uuid);
        self.detach_session(uuid);
    }

    /// Handle UL voice data from UMAC. If the call on this timeslot has a Brew session,
    /// convert to STE format and send.
    fn handle_ul_voice(&mut self, ts: u8, acelp_bits: Vec<u8>) {
        let Some(circuit) = self.circuit_by_ul_ts(ts) else {
            return; // No call transmitting on this timeslot
        };
        let Some(uuid) = circuit.brew_uuid() else {
            return; // Not forwarded to the backend
        };

        // Convert ACELP bits to STE format.
        // Supported inputs:
        //   - 274 bytes (1-bit-per-byte) → pack to 35 bytes + header
        //   - 35 bytes (already packed) → prepend header
        //   - 36 bytes (already STE with header) → send as-is
        let ste_data = if acelp_bits.len() == 36 {
            acelp_bits
        } else if acelp_bits.len() == 35 {
            let mut ste = Vec::with_capacity(36);
            ste.push(0x00); // STE header byte: normal speech frame
            ste.extend_from_slice(&acelp_bits);
            ste
        } else {
            if acelp_bits.len() < 274 {
                tracing::warn!("BrewEntity: UL voice too short: {} bits", acelp_bits.len());
                return;
            }

            // Pack 274 bits into bytes, MSB first, prepend STE header
            let mut ste = Vec::with_capacity(36);
            ste.push(0x00); // STE header byte: normal speech frame

            // Pack 274 bits (1-per-byte) into 35 bytes (280 bits, last 6 bits padded)
            for chunk_idx in 0..35 {
                let mut byte = 0u8;
                for bit in 0..8 {
                    let bit_idx = chunk_idx * 8 + bit;
                    if bit_idx < 274 {
                        byte |= (acelp_bits[bit_idx] & 1) << (7 - bit);
                    }
                }
                ste.push(byte);
            }
            ste
        };

        let _ = self.command_sender.send(BrewCommand::SendVoiceFrame {
            uuid,
            length_bits: (ste_data.len() * 8) as u16,
            data: ste_data,
        });
    }
}

// ─── SDS handling ─────────────────────────────────────────────────

impl BrewEntity {
    /// Handle incoming SDS transfer from Brew (network → local MS)
    fn handle_sds_transfer(
        &mut self,
        queue: &mut MessageQueue,
        uuid: Uuid,
        source: u32,
        destination: u32,
        data: Vec<u8>,
        length_bits: u16,
    ) {
        tracing::info!(
            "BrewEntity: SDS transfer uuid={} src={} dst={} {} bytes",
            uuid,
            source,
            destination,
            data.len()
        );

        // Only forward and acknowledge if destination ISSI is locally registered
        let is_local = self.state.with_subscribers(|s| s.is_registered(destination));
        if !is_local {
            tracing::warn!(
                "BrewEntity: SDS dest ISSI {} not registered, dropping (no report sent) uuid={}",
                destination,
                uuid
            );
            return;
        }

        // Brew protocol always delivers SDS as variable-length (Type 4). This means the
        // downlink D-SDS-DATA will use SDTI=3, even if the original uplink was a 16-bit
        // pre-coded status (SDTI=0 / Type 1). This is a Brew protocol constraint.
        let user_defined_data = SdsUserData::Type4(length_bits, data);

        // Forward to CMCE SDS subentity for downlink delivery
        // Set dltime to next ts1 to ensure it gets sent on MCCH
        queue.push_back(SapMsg {
            sap: Sap::Control,
            src: TetraEntity::Brew,
            dest: TetraEntity::Cmce,
            msg: SapMsgInner::CmceSdsData(CmceSdsData {
                source_issi: source,
                dest_issi: destination,
                user_defined_data,
            }),
        });

        // Send SDS_REPORT (status=0) back to Brew to release session resources.
        // Without this, sessions are killed by timeout instead of being released cleanly.
        // TODO: should be sent after the radio ACKs on the air interface (LLC BL-ACK),
        // currently sent immediately after queuing for delivery.
        let _ = self.command_sender.send(BrewCommand::SendSdsReport { uuid, status: 0 });
        tracing::info!("BrewEntity: SDS_REPORT uuid={} status=0 -> Brew", uuid);
    }

    /// Handle outgoing SDS from CMCE → Brew (local MS → network)
    fn handle_sds_send(&self, sds: CmceSdsData) {
        if !self.state_is_connected() {
            tracing::warn!(
                "BrewEntity: not connected, dropping outgoing SDS {} -> {}",
                sds.source_issi,
                sds.dest_issi
            );
            return;
        }

        let uuid = Uuid::new_v4();
        tracing::info!(
            "BrewEntity: sending SDS uuid={} src={} dst={} type={} {} bits",
            uuid,
            sds.source_issi,
            sds.dest_issi,
            sds.user_defined_data.type_identifier(),
            sds.user_defined_data.length_bits()
        );

        let _ = self.command_sender.send(BrewCommand::SendSds {
            uuid,
            source: sds.source_issi,
            destination: sds.dest_issi,
            data: sds.user_defined_data.to_arr(),
            length_bits: sds.user_defined_data.length_bits(),
        });
    }
}

impl Drop for BrewEntity {
    fn drop(&mut self) {
        // The worker deregisters the subscribers and closes the link in its own Drop
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(handle) = self.worker_handle.take() {
            let deadline = Instant::now() + Duration::from_secs(3);
            while !handle.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(50));
            }
            if !handle.is_finished() {
                tracing::warn!("BrewEntity: worker thread did not finish in time, abandoning");
            }
        }
    }
}

// Circuit (individual/PBX/phone) call helpers

impl BrewEntity {
    fn brew_to_network_request(c: &BrewCircularCall) -> NetworkCallRequest {
        NetworkCallRequest {
            source: c.source,
            destination: c.destination,
            number: c.number.clone(),
            priority: c.priority,
            service: c.service,
            mode: c.mode,
            is_duplex: c.duplex,
            method: c.method,
            communication: c.communication,
            grant: c.grant,
            permission: c.permission,
            timeout: c.timeout,
            ownership: c.ownership,
            queued: c.queued,
        }
    }

    fn network_request_to_brew(c: &NetworkCallRequest) -> BrewCircularCall {
        BrewCircularCall {
            source: c.source,
            destination: c.destination,
            number: c.number.clone(),
            priority: c.priority,
            service: c.service,
            mode: c.mode,
            duplex: c.is_duplex,
            method: c.method,
            communication: c.communication,
            grant: c.grant,
            permission: c.permission,
            timeout: c.timeout,
            ownership: c.ownership,
            queued: c.queued,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::netcom::helpers;
    use tetra_config::bluestation_bs::parsing::from_toml_str;
    use tetra_netcom::transports::NetworkError;
    use tetra_netcom::transports::mock::MockTransport;

    const CONFIG: &str = r#"
config_version = "0.7"
stack_mode = "Bs"
[phy_io]
backend = "None"
[net_info]
mcc = 204
mnc = 1337
[cell_info]
main_carrier = 1521
freq_band = 4
freq_offset = 0
duplex_spacing = 4
reverse_operation = false
location_area = 2
[brew]
host = "core.example"
port = 4000
tls = true
username = "123456700"
password = "test"
"#;

    fn reported(source: &crate::netcom::telemetry::TelemetrySource) -> Vec<EndpointState> {
        std::iter::from_fn(|| source.try_recv())
            .map(|ev| match ev {
                TelemetryEvent::EndpointStateChanged { endpoint } => {
                    assert_eq!(endpoint.kind, tetra_netcom::protocols::netcom::telemetry::EndpointKind::Brew);
                    assert_eq!(endpoint.username.as_deref(), Some("123456700"));
                    assert_eq!(endpoint.address, "core.example:4000");
                    endpoint.state
                }
                other => panic!("unexpected {:?}", other),
            })
            .collect()
    }

    /// Supply worker events directly so failure/retry ordering is deterministic.
    fn startup_entity() -> (BrewEntity, Sender<WorkerEvent>, crate::netcom::telemetry::TelemetrySource) {
        let mut links = helpers::build_all_links();
        let control = links.endpoints.remove(&TetraEntity::Brew);
        let config = SharedConfig::from_parts(from_toml_str(CONFIG).unwrap());
        let (events, event_receiver) = unbounded();
        let brew = BrewEntity {
            state: StackState::from_config(config.clone()),
            brew_config: config.config().brew.clone().unwrap(),
            config,
            telemetry: control.as_ref().map(|c| c.telemetry_sink()),
            control,
            dltime: TdmaTime::default(),
            event_receiver,
            command_sender: unbounded().0,
            dl_jitter: HashMap::new(),
            worker_handle: None,
            shutdown: Arc::new(AtomicBool::new(false)),
            link_state: EndpointState::Disconnected,
            label: "brew test:1".to_string(),
            connected_at: None,
            last_failure: None,
        };
        (brew, events, links.telemetry_source)
    }

    #[test]
    fn startup_wait_connects_without_ticks() {
        let config = SharedConfig::from_parts(from_toml_str(CONFIG).unwrap());
        let state = StackState::from_config(config.clone());
        let mut brew = BrewEntity::new(config, state.clone(), None, MockTransport::new());

        assert!(brew.wait_for_initial_connection(Duration::from_secs(1)));
        assert!(state.with_global_state(|s| s.network_connected));
        assert_eq!(state.get_dl_time(), TdmaTime::default());
    }

    #[test]
    fn startup_wait_retries_and_preserves_following_events() {
        let (mut brew, events, telemetry) = startup_entity();
        let uuid = Uuid::new_v4();
        events.send(WorkerEvent::Disconnected("connection refused".into())).unwrap();
        events.send(WorkerEvent::Connected).unwrap();
        events.send(WorkerEvent::GroupCallEnd { uuid, cause: 0 }).unwrap();
        events.send(WorkerEvent::Disconnected("connection lost".into())).unwrap();

        assert!(brew.wait_for_initial_connection(Duration::from_secs(1)));
        assert!(brew.state_is_connected());
        assert_eq!(reported(&telemetry), vec![EndpointState::Connected]);
        assert!(matches!(brew.event_receiver.try_recv(), Ok(WorkerEvent::GroupCallEnd { uuid: id, .. }) if id == uuid));

        // Normal ticks still handle a subsequent disconnect.
        brew.tick_start(&mut MessageQueue::new());
        assert!(!brew.state_is_connected());
        assert_eq!(reported(&telemetry), vec![EndpointState::Disconnected]);
    }

    #[test]
    fn startup_timeout_allows_connection_on_a_later_tick() {
        let (mut brew, events, telemetry) = startup_entity();
        events.send(WorkerEvent::Disconnected("connection refused".into())).unwrap();

        assert!(!brew.wait_for_initial_connection(Duration::from_millis(10)));
        assert!(!brew.state_is_connected());
        assert!(reported(&telemetry).is_empty());

        events.send(WorkerEvent::Connected).unwrap();
        brew.tick_start(&mut MessageQueue::new());
        assert!(brew.state_is_connected());
        assert_eq!(reported(&telemetry), vec![EndpointState::Connected]);
    }

    #[test]
    fn link_state_changes_are_reported_once_without_subscribers() {
        let mut links = helpers::build_all_links();
        let link = links.endpoints.remove(&TetraEntity::Brew);
        let config = SharedConfig::from_parts(from_toml_str(CONFIG).unwrap());
        let mut brew = BrewEntity::new(config, StackState::new(), link, MockTransport::new());

        // Repeated disconnects from failed reconnect attempts are not reported.
        brew.report_link_state(EndpointState::Disconnected);
        brew.report_link_state(EndpointState::Connected);
        brew.report_link_state(EndpointState::Connected);
        brew.report_link_state(EndpointState::Suspended);
        brew.report_link_state(EndpointState::Disconnected);
        brew.report_link_state(EndpointState::Disconnected);

        assert_eq!(
            reported(&links.telemetry_source),
            vec![EndpointState::Connected, EndpointState::Suspended, EndpointState::Disconnected]
        );
    }
    #[test]
    fn drop_does_not_wait_for_the_reconnect_delay() {
        let config = SharedConfig::from_parts(from_toml_str(CONFIG).unwrap());
        // Like a Brew server that went away
        let mut unreachable = MockTransport::new();
        unreachable.fail_next_connect(NetworkError::ConnectionFailed("refused".into()));
        let brew = BrewEntity::new(config, StackState::new(), None, unreachable);
        // Let the worker fail its first attempt and start waiting to retry (15 s by default).
        std::thread::sleep(Duration::from_millis(300));

        let start = Instant::now();
        drop(brew);
        assert!(
            start.elapsed() < Duration::from_secs(1),
            "worker kept sleeping: {:?}",
            start.elapsed()
        );
    }

    #[test]
    fn dtmf_maps_live_session_in_both_directions_and_drops_stale_calls() {
        use crate::cmce::components::circuit_mgr::{CircuitMgr, CircuitRequest};
        use tetra_config::bluestation_bs::CircuitState;
        use tetra_saps::control::enums::communication_type::CommunicationType;

        let (mut brew, events, _) = startup_entity();
        brew.state.with_global_state(|state| state.network_connected = true);
        let (commands, received) = unbounded();
        brew.command_sender = commands;
        let uuid = Uuid::new_v4();
        let mut circuits = CircuitMgr::new(brew.state.clone(), None);
        let call_id = circuits
            .allocate_circuit(CircuitRequest {
                caller: 1,
                callee: 2,
                comm_type: CommunicationType::P2p,
                state: CircuitState::new_tx(),
                is_duplex: true,
                second_channel: false,
                over_brew: true,
                hook_on_off: true,
                is_local_origin: true,
                is_mobile_terminated: false,
                origin_brew_uuid: Some(uuid),
                floor: None,
                aie: None,
                etee: false,
            })
            .unwrap();
        events.send(WorkerEvent::Dtmf { uuid, digit: b'#' }).unwrap();
        let mut queue = MessageQueue::new();
        brew.process_events(&mut queue);
        assert!(matches!(queue.pop_front().unwrap().msg,
            SapMsgInner::BrewCallEvent(BrewEvent::Dtmf { call_id: id, digit: b'#' }) if id == call_id));

        brew.rx_cmce_event(CmceEvent::Dtmf { call_id, digit: b'*' });
        assert!(matches!(received.try_recv(), Ok(BrewCommand::SendDtmf { uuid: id, length_bits: 8, data }) if id == uuid && data == b"*"));
        circuits.begin_release(call_id, vec![]);
        brew.rx_cmce_event(CmceEvent::Dtmf { call_id, digit: b'1' });
        assert!(received.try_recv().is_err());
        events
            .send(WorkerEvent::Dtmf {
                uuid: Uuid::new_v4(),
                digit: b'2',
            })
            .unwrap();
        brew.process_events(&mut queue);
        assert!(queue.pop_front().is_none());
    }
}
