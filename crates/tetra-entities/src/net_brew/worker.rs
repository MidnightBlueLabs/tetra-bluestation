//! Brew worker thread: transport-agnostic message loop for Brew protocol exchange
//!
//! Generic over any [`NetworkTransport`] implementation (WebSocket, QUIC, TCP, etc.).
//! The transport handles connection lifecycle and heartbeat; this worker handles
//! Brew protocol parsing, command dispatch, and event generation.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tetra_core::dtmf::DtmfSignal;

use crossbeam_channel::{Receiver, Sender};
use tetra_config::bluestation_bs::CfgBrew;
use tetra_config::bluestation_bs::SharedConfig;
use tetra_netcom::protocols::brew::codec;
use uuid::Uuid;

use crate::net_brew;
use tetra_netcom::client::connectivity::endpoint_label;
use tetra_netcom::protocols::netcom::telemetry::EndpointKind;
use tetra_netcom::transports::NetworkTransport;

use tetra_netcom::protocols::brew::protocol::*;

// ─── Events passed from worker to entity ─────────────────────────

/// Events the BrewWorker sends to the BrewEntity
#[derive(Debug)]
pub enum BrewEvent {
    /// Successfully connected to TetraPack server
    Connected,

    /// Disconnected (with reason)
    Disconnected(String),

    /// Group call started
    GroupCallStart {
        uuid: Uuid,
        source_issi: u32,
        dest_gssi: u32,
        priority: u8,
        service: u16,
    },

    /// Group call ended
    GroupCallEnd { uuid: Uuid, cause: u8 },

    /// Circuit/PBX/phone call setup request from network
    CircuitSetupRequest { uuid: Uuid, call: BrewCircularCall },
    /// Circuit/PBX/phone call setup accepted by network
    CircuitSetupAccept { uuid: Uuid },
    /// Circuit/PBX/phone call setup rejected by network
    CircuitSetupReject { uuid: Uuid, cause: u8 },
    /// Circuit/PBX/phone call alerting from network
    CircuitAlert { uuid: Uuid },
    /// Circuit/PBX/phone connect request from network
    CircuitConnectRequest { uuid: Uuid, call: BrewCircularCall },
    /// Circuit/PBX/phone connect confirmed by network
    CircuitConnectConfirm { uuid: Uuid, grant: u8, permission: u8 },
    /// Circuit/PBX/phone simplex floor granted by network
    CircuitSimplexGranted { uuid: Uuid, grant: u8, permission: u8 },
    /// Circuit/PBX/phone simplex floor released by network
    CircuitSimplexIdle { uuid: Uuid, grant: u8, permission: u8 },
    /// Circuit/PBX/phone call released by network
    CircuitRelease { uuid: Uuid, cause: u8 },

    /// Voice frame received (ACELP traffic)
    VoiceFrame { uuid: Uuid, length_bits: u16, data: Vec<u8> },
    /// One validated ASCII DTMF digit from the network.
    Dtmf { uuid: Uuid, digit: u8 },
    /// Full indication received after negotiating the BlueStation extension.
    DtmfSignalling { uuid: Uuid, signal: DtmfSignal },

    /// Subscriber event received
    SubscriberEvent { msg_type: u8, issi: u32, groups: Vec<u32> },

    /// SDS transfer received (SHORT_TRANSFER + SDS_TRANSFER combined)
    SdsTransfer {
        uuid: Uuid,
        source: u32,
        destination: u32,
        data: Vec<u8>,
        length_bits: u16,
    },

    /// SDS report received
    SdsReport { uuid: Uuid, status: u8 },

    /// Error from server
    ServerError { error_type: u8, data: Vec<u8> },
}

/// Commands the BrewEntity sends to the worker
#[derive(Debug)]
pub enum BrewCommand {
    /// Register a subscriber (ISSI)
    RegisterSubscriber {
        issi: u32,
    },

    /// Deregister a subscriber (ISSI)
    DeregisterSubscriber {
        issi: u32,
    },

    /// Affiliate subscriber to groups
    AffiliateGroups {
        issi: u32,
        groups: Vec<u32>,
    },

    /// Deaffiliate subscriber from groups
    DeaffiliateGroups {
        issi: u32,
        groups: Vec<u32>,
    },

    /// Send GROUP_TX to TetraPack (local radio started transmitting on subscribed group)
    SendGroupTx {
        uuid: Uuid,
        source_issi: u32,
        dest_gssi: u32,
        priority: u8,
        service: u16,
    },

    /// Send a voice frame to TetraPack (ACELP data from UL)
    SendVoiceFrame {
        uuid: Uuid,
        length_bits: u16,
        data: Vec<u8>,
    },

    /// Send DTMF data to TetraPack
    SendDtmf {
        uuid: Uuid,
        length_bits: u16,
        data: Vec<u8>,
    },
    SendDtmfSignalling {
        uuid: Uuid,
        signal: DtmfSignal,
    },

    /// Send GROUP_IDLE to TetraPack (transmission ended)
    SendGroupIdle {
        uuid: Uuid,
        cause: u8,
    },

    /// Circuit/PBX/phone call control to TetraPack
    SendSetupRequest {
        uuid: Uuid,
        call: BrewCircularCall,
    },
    SendSetupAccept {
        uuid: Uuid,
    },
    SendSetupReject {
        uuid: Uuid,
        cause: u8,
    },
    SendCallAlert {
        uuid: Uuid,
    },
    SendConnectRequest {
        uuid: Uuid,
        call: BrewCircularCall,
    },
    SendConnectConfirm {
        uuid: Uuid,
        grant: u8,
        permission: u8,
    },
    SendSimplexGranted {
        uuid: Uuid,
        grant: u8,
        permission: u8,
    },
    SendSimplexIdle {
        uuid: Uuid,
        grant: u8,
        permission: u8,
    },
    SendCallRelease {
        uuid: Uuid,
        cause: u8,
    },

    /// Send SDS to TetraPack (SHORT_TRANSFER + SDS_TRANSFER)
    SendSds {
        uuid: Uuid,
        source: u32,
        destination: u32,
        data: Vec<u8>,
        length_bits: u16,
    },

    /// Send SDS report to Brew (delivery acknowledgement)
    SendSdsReport {
        uuid: Uuid,
        status: u8,
    },

    /// Tear down the backhaul gracefully and stay offline until [`BrewCommand::Resume`]
    Suspend,

    /// Leave the suspended state and reconnect
    Resume,
}

/// Why the message loop ended without error
enum LoopExit {
    Shutdown,
    Suspended,
}

// ─── Worker ───────────────────────────────────────────────────────

/// Pending SDS header data (from CALL_STATE_SHORT_TRANSFER), awaiting matching FRAME_TYPE_SDS_TRANSFER
#[derive(Debug)]
struct PendingSds {
    source: u32,
    destination: u32,
    received_at: Instant,
}

/// Brew protocol worker, generic over the network transport.
///
/// Runs in a separate thread. Communicates with [`super::entity::BrewEntity`] via
/// crossbeam channels ([`BrewEvent`] and [`BrewCommand`]).
pub struct BrewWorker<T: NetworkTransport> {
    config: SharedConfig,
    brew_config: CfgBrew,
    /// Network transport (WebSocket, QUIC, TCP, …)
    transport: T,
    /// Send events to the BrewEntity
    event_sender: Sender<BrewEvent>,
    /// Receive commands from the BrewEntity
    command_receiver: Receiver<BrewCommand>,
    /// Registered subscribers and their affiliated groups (tracked from commands)
    subscriber_groups: HashMap<u32, HashSet<u32>>,
    /// Pending SDS transfers keyed by UUID, awaiting matching SDS_TRANSFER frame
    pending_sds: HashMap<Uuid, PendingSds>,
    /// Set by the entity when it is dropped: close the link and end
    shutdown: Arc<AtomicBool>,
    dtmf_signalling: bool,
}

impl<T: NetworkTransport> Drop for BrewWorker<T> {
    fn drop(&mut self) {
        self.graceful_teardown();
    }
}

impl<T: NetworkTransport> BrewWorker<T> {
    pub fn new(
        config: SharedConfig,
        event_sender: Sender<BrewEvent>,
        command_receiver: Receiver<BrewCommand>,
        transport: T,
        shutdown: Arc<AtomicBool>,
    ) -> Self {
        let brew_config = config.config().brew.clone().unwrap(); // Never fails
        Self {
            config,
            brew_config,
            transport,
            event_sender,
            command_receiver,
            subscriber_groups: HashMap::new(),
            pending_sds: HashMap::new(),
            shutdown,
            dtmf_signalling: false,
        }
    }

    /// Main worker entry point — runs until shutdown. The entity reports the link's state
    /// changes, so this only sends them.
    pub fn run(&mut self) {
        tracing::debug!("BrewWorker: starting");

        while !self.is_shutting_down() {
            // Attempt connection via transport
            match self.transport.connect() {
                Ok(()) => {
                    self.dtmf_signalling = false;
                    tracing::debug!("BrewWorker: connected");
                    let _ = self.event_sender.send(BrewEvent::Connected);
                }
                Err(e) => {
                    let _ = self.event_sender.send(BrewEvent::Disconnected(e.to_string()));
                    self.wait_to_reconnect();
                    continue;
                }
            }

            // Run the message loop until error or clean shutdown
            match self.message_loop() {
                Ok(LoopExit::Shutdown) => {
                    tracing::debug!("BrewWorker: shut down");
                    break;
                }
                Ok(LoopExit::Suspended) => {
                    tracing::debug!("BrewWorker: suspended");
                    let _ = self.event_sender.send(BrewEvent::Disconnected("suspended by the SwMI".to_string()));
                    if !self.wait_for_resume() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = self.event_sender.send(BrewEvent::Disconnected(e));
                    self.wait_to_reconnect();
                }
            }
        }
    }

    fn is_shutting_down(&self) -> bool {
        self.shutdown.load(Ordering::Relaxed)
    }

    /// Wait out the reconnect delay, ending early on shutdown.
    fn wait_to_reconnect(&self) {
        let deadline = Instant::now() + self.brew_config.reconnect_delay;
        while !self.is_shutting_down() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            std::thread::sleep(left.min(Duration::from_millis(50)));
        }
    }

    /// Blocks until `Resume`. Returns false if the worker should shut down instead.
    fn wait_for_resume(&mut self) -> bool {
        while !self.is_shutting_down() {
            match self.command_receiver.recv_timeout(Duration::from_millis(100)) {
                Ok(BrewCommand::Resume) => return true,
                Ok(_) => {}
                Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                Err(crossbeam_channel::RecvTimeoutError::Disconnected) => return false,
            }
        }
        false
    }

    /// Graceful teardown: DEAFFILIATE → DEREGISTER → transport disconnect
    fn graceful_teardown(&mut self) {
        if !self.transport.is_connected() {
            return;
        }
        for (issi, groups) in &self.subscriber_groups {
            if !groups.is_empty() {
                let mut group_list: Vec<u32> = groups.iter().copied().collect();
                group_list.sort_unstable();
                let deaff_msg = codec::build_subscriber_deaffiliate(*issi, &group_list);
                if let Err(e) = self.transport.send(&deaff_msg) {
                    tracing::error!("BrewWorker: failed to send deaffiliation: {}", e);
                } else {
                    tracing::debug!("BrewWorker: deaffiliated issi={} groups={:?}", issi, group_list);
                }
            }

            let dereg_msg = codec::build_subscriber_deregister(*issi);
            if let Err(e) = self.transport.send(&dereg_msg) {
                tracing::error!("BrewWorker: failed to send deregistration: {}", e);
            } else {
                tracing::debug!("BrewWorker: deregistered ISSI {}", issi);
            }
        }
        // A suspension is reported by the entity
        if self.is_shutting_down() {
            let label = endpoint_label(EndpointKind::Brew, &self.transport.get_endpoint_str());
            tracing::info!("{label}: closing, deregistered {} subscriber(s)", self.subscriber_groups.len());
        }
        self.transport.disconnect();
    }

    /// Main message processing loop (transport-agnostic)
    fn message_loop(&mut self) -> Result<LoopExit, String> {
        loop {
            if self.is_shutting_down() {
                return Ok(LoopExit::Shutdown);
            }
            let now = Instant::now();

            // Expire stale pending SDS entries (SHORT_TRANSFER without matching SDS_TRANSFER)
            self.pending_sds.retain(|uuid, pending| {
                let age = now.duration_since(pending.received_at);
                if age > Duration::from_secs(30) {
                    tracing::warn!("BrewWorker: expiring stale pending SDS uuid={}", uuid);
                    false
                } else {
                    true
                }
            });

            // ── Receive incoming messages from transport ──
            for frame in self.transport.receive() {
                self.handle_incoming_binary(&frame);
            }

            // Check if transport is still connected (may have been dropped during receive)
            if !self.transport.is_connected() {
                return Err(self
                    .transport
                    .take_disconnect_reason()
                    .unwrap_or_else(|| "connection lost".to_string()));
            }

            // ── Check for commands from the BrewEntity ──
            loop {
                let cmd = match self.command_receiver.try_recv() {
                    Ok(cmd) => cmd,
                    Err(crossbeam_channel::TryRecvError::Empty) => break,
                    Err(crossbeam_channel::TryRecvError::Disconnected) => {
                        tracing::debug!("BrewWorker: command channel closed, shutting down");
                        return Ok(LoopExit::Shutdown);
                    }
                };
                match cmd {
                    BrewCommand::RegisterSubscriber { issi } => {
                        let already_registered = self.subscriber_groups.contains_key(&issi);
                        self.subscriber_groups.entry(issi).or_default();
                        let msg = if already_registered {
                            codec::build_subscriber_reregister(issi)
                        } else {
                            codec::build_subscriber_register(issi, &[])
                        };
                        if let Err(e) = self.transport.send(&msg) {
                            tracing::error!("BrewWorker: failed to send registration: {}", e);
                        } else {
                            tracing::debug!(
                                "BrewWorker: sent {} issi={}",
                                if already_registered { "REREGISTER" } else { "REGISTER" },
                                issi
                            );
                        }
                    }
                    BrewCommand::DeregisterSubscriber { issi } => {
                        self.subscriber_groups.remove(&issi);
                        let msg = codec::build_subscriber_deregister(issi);
                        if let Err(e) = self.transport.send(&msg) {
                            tracing::error!("BrewWorker: failed to send deregistration: {}", e);
                        } else {
                            tracing::debug!("BrewWorker: sent DEREGISTER issi={}", issi);
                        }
                    }
                    BrewCommand::AffiliateGroups { issi, groups } => {
                        let entry = self.subscriber_groups.entry(issi).or_insert_with(HashSet::new);
                        for gssi in &groups {
                            entry.insert(*gssi);
                        }
                        let msg = codec::build_subscriber_affiliate(issi, &groups);
                        if let Err(e) = self.transport.send(&msg) {
                            tracing::error!("BrewWorker: failed to send affiliation: {}", e);
                        } else {
                            tracing::debug!("BrewWorker: sent AFFILIATE issi={} groups={:?}", issi, groups);
                        }
                    }
                    BrewCommand::DeaffiliateGroups { issi, groups } => {
                        if let Some(entry) = self.subscriber_groups.get_mut(&issi) {
                            for gssi in &groups {
                                entry.remove(gssi);
                            }
                        }
                        let msg = codec::build_subscriber_deaffiliate(issi, &groups);
                        if let Err(e) = self.transport.send(&msg) {
                            tracing::error!("BrewWorker: failed to send deaffiliation: {}", e);
                        } else {
                            tracing::debug!("BrewWorker: sent DEAFFILIATE issi={} groups={:?}", issi, groups);
                        }
                    }
                    BrewCommand::SendGroupTx {
                        uuid,
                        source_issi,
                        dest_gssi,
                        priority,
                        service,
                    } => {
                        let msg = codec::build_group_tx(&uuid, source_issi, dest_gssi, priority, service);
                        if let Err(e) = self.transport.send(&msg) {
                            tracing::error!("BrewWorker: failed to send GROUP_TX: {}", e);
                        } else {
                            tracing::debug!("BrewWorker: sent GROUP_TX uuid={} src={} dst={}", uuid, source_issi, dest_gssi);
                        }
                    }
                    BrewCommand::SendVoiceFrame { uuid, length_bits, data } => {
                        let msg = codec::build_voice_frame(&uuid, length_bits, &data);
                        if let Err(e) = self.transport.send(&msg) {
                            tracing::error!("BrewWorker: failed to send voice frame: {}", e);
                        }
                    }
                    BrewCommand::SendGroupIdle { uuid, cause } => {
                        let msg = codec::build_group_idle(&uuid, cause);
                        if let Err(e) = self.transport.send(&msg) {
                            tracing::error!("BrewWorker: failed to send GROUP_IDLE: {}", e);
                        } else {
                            tracing::debug!("BrewWorker: sent GROUP_IDLE uuid={} cause={}", uuid, cause);
                        }
                    }
                    BrewCommand::SendDtmf { uuid, length_bits, data } => {
                        let msg = codec::build_dtmf_frame(&uuid, length_bits, &data);
                        if let Err(e) = self.transport.send(&msg) {
                            tracing::error!("BrewWorker: failed to send DTMF frame: {}", e);
                        }
                    }
                    BrewCommand::SendDtmfSignalling { uuid, signal } => {
                        self.send_dtmf_signalling(uuid, signal);
                    }
                    BrewCommand::SendSetupRequest { uuid, call } => {
                        let msg = codec::build_setup_request(&uuid, &call);
                        if let Err(e) = self.transport.send(&msg) {
                            tracing::error!("BrewWorker: failed to send SETUP_REQUEST: {}", e);
                        } else {
                            tracing::debug!(
                                "BrewWorker: sent SETUP_REQUEST uuid={} number='{}' duplex={}",
                                uuid,
                                call.number,
                                call.duplex
                            );
                        }
                    }
                    BrewCommand::SendSetupAccept { uuid } => {
                        let msg = codec::build_setup_accept(&uuid);
                        if let Err(e) = self.transport.send(&msg) {
                            tracing::error!("BrewWorker: failed to send SETUP_ACCEPT: {}", e);
                        }
                    }
                    BrewCommand::SendSetupReject { uuid, cause } => {
                        let msg = codec::build_setup_reject(&uuid, cause);
                        if let Err(e) = self.transport.send(&msg) {
                            tracing::error!("BrewWorker: failed to send SETUP_REJECT: {}", e);
                        }
                    }
                    BrewCommand::SendCallAlert { uuid } => {
                        let msg = codec::build_call_alert(&uuid);
                        if let Err(e) = self.transport.send(&msg) {
                            tracing::error!("BrewWorker: failed to send CALL_ALERT: {}", e);
                        }
                    }
                    BrewCommand::SendConnectRequest { uuid, call } => {
                        let msg = codec::build_connect_request(&uuid, &call);
                        if let Err(e) = self.transport.send(&msg) {
                            tracing::error!("BrewWorker: failed to send CONNECT_REQUEST: {}", e);
                        }
                    }
                    BrewCommand::SendConnectConfirm { uuid, grant, permission } => {
                        let msg = codec::build_connect_confirm(&uuid, grant, permission);
                        if let Err(e) = self.transport.send(&msg) {
                            tracing::error!("BrewWorker: failed to send CONNECT_CONFIRM: {}", e);
                        }
                    }
                    BrewCommand::SendSimplexGranted { uuid, grant, permission } => {
                        let msg = codec::build_simplex_granted(&uuid, grant, permission);
                        if let Err(e) = self.transport.send(&msg) {
                            tracing::error!("BrewWorker: failed to send SIMPLEX_GRANTED: {}", e);
                        }
                    }
                    BrewCommand::SendSimplexIdle { uuid, grant, permission } => {
                        let msg = codec::build_simplex_idle(&uuid, grant, permission);
                        if let Err(e) = self.transport.send(&msg) {
                            tracing::error!("BrewWorker: failed to send SIMPLEX_IDLE: {}", e);
                        }
                    }
                    BrewCommand::SendCallRelease { uuid, cause } => {
                        let msg = codec::build_call_release(&uuid, cause);
                        if let Err(e) = self.transport.send(&msg) {
                            tracing::error!("BrewWorker: failed to send CALL_RELEASE: {}", e);
                        } else {
                            tracing::debug!("BrewWorker: sent CALL_RELEASE uuid={} cause={}", uuid, cause);
                        }
                    }
                    BrewCommand::SendSds {
                        uuid,
                        source,
                        destination,
                        data,
                        length_bits,
                    } => {
                        if !net_brew::feature_sds_enabled(&self.config) {
                            tracing::warn!("BrewWorker: ignoring SendSds command because SDS over Brew is disabled in config");
                            continue;
                        }

                        // Send SHORT_TRANSFER first (header with source/dest)
                        let short_msg = codec::build_short_transfer(&uuid, source, destination);
                        if let Err(e) = self.transport.send(&short_msg) {
                            tracing::error!("BrewWorker: failed to send SHORT_TRANSFER: {}", e);
                        } else {
                            tracing::debug!("BrewWorker: sent SHORT_TRANSFER uuid={} src={} dst={}", uuid, source, destination);
                            // Then send SDS_TRANSFER with the payload
                            let sds_msg = codec::build_sds_frame(&uuid, length_bits, &data);
                            if let Err(e) = self.transport.send(&sds_msg) {
                                tracing::error!("BrewWorker: failed to send SDS_TRANSFER: {}", e);
                            } else {
                                tracing::debug!("BrewWorker: sent SDS_TRANSFER uuid={} {} bytes", uuid, data.len());
                            }
                        }
                    }
                    BrewCommand::SendSdsReport { uuid, status } => {
                        if !net_brew::feature_sds_enabled(&self.config) {
                            tracing::warn!("BrewWorker: ignoring SendSdsReport command because SDS over Brew is disabled in config");
                            continue;
                        }

                        let msg = codec::build_sds_report(&uuid, status);
                        if let Err(e) = self.transport.send(&msg) {
                            tracing::warn!("BrewWorker: failed to send SDS_REPORT: {}", e);
                        } else {
                            tracing::debug!("BrewWorker: sent SDS_REPORT uuid={} status={}", uuid, status);
                        }
                    }
                    BrewCommand::Suspend => {
                        self.graceful_teardown();
                        // Re-registration after resume must be a fresh REGISTER
                        self.subscriber_groups.clear();
                        return Ok(LoopExit::Suspended);
                    }
                    BrewCommand::Resume => {}
                }
            }
        }
    }

    /// Parse an incoming binary Brew message and forward as event
    fn handle_incoming_binary(&mut self, data: &[u8]) {
        match codec::parse_brew_message(data) {
            Ok(msg) => match msg {
                BrewMessage::CallControl(cc) => self.handle_call_control(cc),
                BrewMessage::Frame(frame) => self.handle_frame(frame),
                BrewMessage::Subscriber(sub) => {
                    tracing::debug!("BrewWorker: subscriber event type={}", sub.msg_type);
                    // TODO FIXME we could check whether this call is indeed a brew ssi here
                    let _ = self.event_sender.send(BrewEvent::SubscriberEvent {
                        msg_type: sub.msg_type,
                        issi: sub.number,
                        groups: sub.groups,
                    });
                }
                BrewMessage::Error(err) => {
                    tracing::warn!("BrewWorker: server error type={}: {} bytes", err.error_type, err.data.len());
                    // TODO FIXME we could check whether this call is indeed a brew ssi here
                    let _ = self.event_sender.send(BrewEvent::ServerError {
                        error_type: err.error_type,
                        data: err.data,
                    });
                }
                BrewMessage::Service(svc) => match codec::is_dtmf_capability(&svc) {
                    Ok(true) => match self.transport.send(&codec::build_dtmf_capability()) {
                        Ok(()) => self.dtmf_signalling = true,
                        Err(error) => tracing::warn!("BrewWorker: DTMF capability acknowledgement failed: {error}"),
                    },
                    Ok(false) => tracing::debug!("BrewWorker: unsupported service type={}", svc.service_type),
                    Err(error) => tracing::warn!("BrewWorker: {error}"),
                },
            },
            Err(e) => {
                tracing::warn!("BrewWorker: failed to parse message ({} bytes): {}", data.len(), e);
            }
        }
    }

    /// Handle a parsed call control message
    fn handle_call_control(&mut self, cc: BrewCallControlMessage) {
        match cc.call_state {
            CALL_STATE_GROUP_TX => {
                if let BrewCallPayload::GroupTransmission(gt) = cc.payload {
                    tracing::info!(
                        "BrewWorker: GROUP_TX uuid={} src={} dst={} prio={} service={}",
                        cc.identifier,
                        gt.source,
                        gt.destination,
                        gt.priority,
                        gt.service
                    );
                    if !net_brew::is_brew_gssi_routable(&self.config, gt.destination) {
                        tracing::warn!("BrewWorker: dropping GROUP_TX to non-routable GSSI {}", gt.destination);
                        return;
                    };
                    let _ = self.event_sender.send(BrewEvent::GroupCallStart {
                        uuid: cc.identifier,
                        source_issi: gt.source,
                        dest_gssi: gt.destination,
                        priority: gt.priority,
                        service: gt.service,
                    });
                }
            }
            CALL_STATE_GROUP_IDLE => {
                let cause = if let BrewCallPayload::Cause(c) = cc.payload { c } else { 0 };
                tracing::info!("BrewWorker: GROUP_IDLE uuid={} cause={}", cc.identifier, cause);
                // TODO FIXME we could check whether this call is indeed a brew call here
                let _ = self.event_sender.send(BrewEvent::GroupCallEnd {
                    uuid: cc.identifier,
                    cause,
                });
            }
            CALL_STATE_CALL_RELEASE => {
                // CALL_RELEASE belongs to the General Circuit Call group (groups end via GROUP_IDLE).
                let cause = if let BrewCallPayload::Cause(c) = cc.payload { c } else { 0 };
                tracing::info!("BrewWorker: CALL_RELEASE uuid={} cause={}", cc.identifier, cause);
                let _ = self.event_sender.send(BrewEvent::CircuitRelease {
                    uuid: cc.identifier,
                    cause,
                });
            }
            CALL_STATE_SETUP_REQUEST => {
                if let BrewCallPayload::CircularCall(call) = cc.payload {
                    tracing::info!(
                        "BrewWorker: SETUP_REQUEST uuid={} number='{}' duplex={}",
                        cc.identifier,
                        call.number,
                        call.duplex
                    );
                    let _ = self.event_sender.send(BrewEvent::CircuitSetupRequest { uuid: cc.identifier, call });
                }
            }
            CALL_STATE_SETUP_ACCEPT => {
                tracing::info!("BrewWorker: SETUP_ACCEPT uuid={}", cc.identifier);
                let _ = self.event_sender.send(BrewEvent::CircuitSetupAccept { uuid: cc.identifier });
            }
            CALL_STATE_SETUP_REJECT => {
                let cause = if let BrewCallPayload::Cause(c) = cc.payload { c } else { 0 };
                tracing::info!("BrewWorker: SETUP_REJECT uuid={} cause={}", cc.identifier, cause);
                let _ = self.event_sender.send(BrewEvent::CircuitSetupReject {
                    uuid: cc.identifier,
                    cause,
                });
            }
            CALL_STATE_CALL_ALERT => {
                tracing::info!("BrewWorker: CALL_ALERT uuid={}", cc.identifier);
                let _ = self.event_sender.send(BrewEvent::CircuitAlert { uuid: cc.identifier });
            }
            CALL_STATE_CONNECT_REQUEST => {
                if let BrewCallPayload::CircularCall(call) = cc.payload {
                    tracing::info!(
                        "BrewWorker: CONNECT_REQUEST uuid={} grant={} perm={}",
                        cc.identifier,
                        call.grant,
                        call.permission
                    );
                    let _ = self
                        .event_sender
                        .send(BrewEvent::CircuitConnectRequest { uuid: cc.identifier, call });
                }
            }
            CALL_STATE_CONNECT_CONFIRM => {
                if let BrewCallPayload::CircularGrant(g) = cc.payload {
                    tracing::info!(
                        "BrewWorker: CONNECT_CONFIRM uuid={} grant={} perm={}",
                        cc.identifier,
                        g.grant,
                        g.permission
                    );
                    let _ = self.event_sender.send(BrewEvent::CircuitConnectConfirm {
                        uuid: cc.identifier,
                        grant: g.grant,
                        permission: g.permission,
                    });
                }
            }
            CALL_STATE_SIMPLEX_GRANTED => {
                if let BrewCallPayload::CircularGrant(g) = cc.payload {
                    let _ = self.event_sender.send(BrewEvent::CircuitSimplexGranted {
                        uuid: cc.identifier,
                        grant: g.grant,
                        permission: g.permission,
                    });
                }
            }
            CALL_STATE_SIMPLEX_IDLE => {
                if let BrewCallPayload::CircularGrant(g) = cc.payload {
                    let _ = self.event_sender.send(BrewEvent::CircuitSimplexIdle {
                        uuid: cc.identifier,
                        grant: g.grant,
                        permission: g.permission,
                    });
                }
            }
            CALL_STATE_SHORT_TRANSFER => {
                if let BrewCallPayload::ShortTransfer { source, destination } = cc.payload {
                    tracing::info!(
                        "BrewWorker: SHORT_TRANSFER uuid={} src={} dst={}",
                        cc.identifier,
                        source,
                        destination
                    );
                    // Stash for matching with upcoming SDS_TRANSFER frame
                    self.pending_sds.insert(
                        cc.identifier,
                        PendingSds {
                            source,
                            destination,
                            received_at: Instant::now(),
                        },
                    );
                }
            }
            state => {
                tracing::debug!("BrewWorker: unhandled call state {} uuid={}", state, cc.identifier);
            }
        }
    }

    /// Handle a parsed voice/data frame
    fn handle_frame(&mut self, frame: BrewFrameMessage) {
        match frame.frame_type {
            FRAME_TYPE_DTMF_SIGNALLING => {
                if !self.dtmf_signalling {
                    tracing::warn!("BrewWorker: DTMF extension received without negotiation");
                    return;
                }
                match codec::parse_dtmf_signalling(&frame) {
                    Ok(signal) => {
                        if self
                            .event_sender
                            .send(BrewEvent::DtmfSignalling {
                                uuid: frame.identifier,
                                signal,
                            })
                            .is_err()
                        {
                            tracing::warn!("BrewWorker: DTMF receiver closed");
                        }
                    }
                    Err(error) => tracing::warn!("BrewWorker: invalid DTMF signalling uuid={}: {error}", frame.identifier),
                }
            }
            FRAME_TYPE_DTMF_DATA => {
                let [digit] = frame.data.as_slice() else {
                    tracing::warn!("BrewWorker: DTMF uuid={} must contain one ASCII digit", frame.identifier);
                    return;
                };
                if frame.length_bits != 8 || !tetra_pdus::cmce::fields::dtmf::is_dtmf_digit(*digit) {
                    tracing::warn!(
                        "BrewWorker: invalid DTMF uuid={} length_bits={}",
                        frame.identifier,
                        frame.length_bits
                    );
                    return;
                }
                if self
                    .event_sender
                    .send(BrewEvent::Dtmf {
                        uuid: frame.identifier,
                        digit: *digit,
                    })
                    .is_err()
                {
                    tracing::warn!("BrewWorker: DTMF receiver closed");
                }
            }
            FRAME_TYPE_TRAFFIC_CHANNEL => {
                // Forward ACELP voice frame to entity
                // TODO FIXME we could check whether this call is indeed a brew call here
                let _ = self.event_sender.send(BrewEvent::VoiceFrame {
                    uuid: frame.identifier,
                    length_bits: frame.length_bits,
                    data: frame.data,
                });
            }
            FRAME_TYPE_SDS_TRANSFER => {
                if !net_brew::feature_sds_enabled(&self.config) {
                    tracing::warn!("BrewWorker: ignoring incoming SDS_TRANSFER because SDS over Brew is disabled in config");
                    return;
                }

                if frame.length_bits > 2047 {
                    // TODO FIXME we could split into multiple SDS messages here
                    tracing::warn!(
                        "BrewWorker: ignoring SDS_TRANSFER with excessive length_bits={} ({} bytes)",
                        frame.length_bits,
                        frame.data.len()
                    );
                    return;
                }

                // Match with pending SHORT_TRANSFER by UUID
                if let Some(pending) = self.pending_sds.remove(&frame.identifier) {
                    tracing::info!(
                        "BrewWorker: SDS_TRANSFER uuid={} src={} dst={} {} bytes",
                        frame.identifier,
                        pending.source,
                        pending.destination,
                        frame.data.len()
                    );
                    let _ = self.event_sender.send(BrewEvent::SdsTransfer {
                        uuid: frame.identifier,
                        source: pending.source,
                        destination: pending.destination,
                        data: frame.data,
                        length_bits: frame.length_bits,
                    });
                } else {
                    tracing::warn!(
                        "BrewWorker: SDS_TRANSFER uuid={} without matching SHORT_TRANSFER, {} bytes",
                        frame.identifier,
                        frame.data.len()
                    );
                }
            }
            FRAME_TYPE_SDS_REPORT => {
                let status = if frame.data.is_empty() { 0 } else { frame.data[0] };
                tracing::debug!("BrewWorker: SDS_REPORT uuid={} status={}", frame.identifier, status);
                let _ = self.event_sender.send(BrewEvent::SdsReport {
                    uuid: frame.identifier,
                    status,
                });
            }
            ft => {
                tracing::debug!("BrewWorker: unhandled frame type {} uuid={}", ft, frame.identifier);
            }
        }
    }
}

impl<T: NetworkTransport> BrewWorker<T> {
    fn send_dtmf_signalling(&mut self, uuid: Uuid, signal: DtmfSignal) {
        if !signal.is_valid() {
            tracing::warn!("BrewWorker: invalid outbound DTMF indication");
            return;
        }
        if self.dtmf_signalling {
            match codec::build_dtmf_signalling(&uuid, &signal) {
                Ok(frame) => {
                    if let Err(error) = self.transport.send(&frame) {
                        tracing::warn!("BrewWorker: DTMF signalling send failed: {error}");
                    }
                }
                Err(error) => tracing::warn!("BrewWorker: {error}"),
            }
        } else {
            match signal {
                DtmfSignal::Start(digits) | DtmfSignal::Legacy(digits) => {
                    for digit in digits {
                        if let Err(error) = self.transport.send(&codec::build_dtmf_frame(&uuid, 8, &[digit])) {
                            tracing::warn!("BrewWorker: legacy DTMF send failed: {error}");
                            break;
                        }
                    }
                }
                DtmfSignal::End => {}
                DtmfSignal::NotSupported | DtmfSignal::NotSubscribed => {
                    tracing::warn!("BrewWorker: legacy peer cannot carry a DTMF failure result");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetra_config::bluestation_bs::parsing::from_toml_str;
    use tetra_netcom::transports::mock::MockTransport;

    #[test]
    fn full_dtmf_requires_successful_negotiation_and_legacy_fallback_keeps_ascii() {
        let (mut worker, received) = test_worker();
        worker.transport.connect().unwrap();
        let uuid = Uuid::new_v4();
        let start = DtmfSignal::Start(b"55#".to_vec());
        worker.send_dtmf_signalling(uuid, start.clone());
        let sent = worker.transport.sent_payloads();
        assert_eq!(sent.len(), 3);
        for (frame, digit) in sent.iter().zip(b"55#") {
            let BrewMessage::Frame(frame) = codec::parse_brew_message(frame).unwrap() else {
                panic!()
            };
            assert_eq!(
                (frame.frame_type, frame.length_bits, frame.data),
                (FRAME_TYPE_DTMF_DATA, 8, vec![*digit])
            );
        }
        let rich = codec::build_dtmf_signalling(&uuid, &start).unwrap();
        worker.handle_incoming_binary(&rich);
        assert!(received.try_recv().is_err());
        worker.handle_incoming_binary(&codec::build_dtmf_capability());
        assert!(worker.dtmf_signalling);
        let acknowledgement = worker.transport.sent_payloads().last().unwrap();
        let BrewMessage::Service(acknowledgement) = codec::parse_brew_message(acknowledgement).unwrap() else {
            panic!()
        };
        assert!(codec::is_dtmf_capability(&acknowledgement).unwrap());
        for signal in [
            start,
            DtmfSignal::End,
            DtmfSignal::NotSupported,
            DtmfSignal::NotSubscribed,
            DtmfSignal::Legacy(b"12".to_vec()),
        ] {
            let before = worker.transport.sent_payloads().len();
            worker.send_dtmf_signalling(uuid, signal.clone());
            assert_eq!(worker.transport.sent_payloads().len(), before + 1);
            let frame = worker.transport.sent_payloads().last().unwrap().clone();
            worker.handle_incoming_binary(&frame);
            assert!(
                matches!(received.try_recv(), Ok(BrewEvent::DtmfSignalling { uuid: id, signal: value }) if id == uuid && value == signal)
            );
        }
        let (mut offline, _) = test_worker();
        offline.handle_incoming_binary(&codec::build_dtmf_capability());
        assert!(!offline.dtmf_signalling, "failed acknowledgement must not enable an extension");
    }

    fn test_worker() -> (BrewWorker<MockTransport>, Receiver<BrewEvent>) {
        let config = SharedConfig::from_parts(
            from_toml_str(
                r#"
config_version = "0.7"
stack_mode = "Bs"
[phy_io]
backend = "None"
[net_info]
mcc = 0
mnc = 0
[cell_info]
main_carrier = 0
freq_band = 0
freq_offset = 0
duplex_spacing = 0
reverse_operation = false
location_area = 0
[brew]
host = "localhost"
port = 9005
tls = false
username = "test"
password = "test"
"#,
            )
            .unwrap(),
        );
        let (events, received) = crossbeam_channel::unbounded();
        let (_, commands) = crossbeam_channel::unbounded();
        (
            BrewWorker::new(config, events, commands, MockTransport::new(), Arc::new(AtomicBool::new(false))),
            received,
        )
    }

    #[test]
    fn dtmf_frames_require_one_valid_ascii_digit_and_eight_bits() {
        let (mut worker, received) = test_worker();
        let uuid = Uuid::new_v4();
        for &digit in b"0123456789*#ABCD" {
            worker.handle_frame(BrewFrameMessage {
                frame_type: FRAME_TYPE_DTMF_DATA,
                identifier: uuid,
                length_bits: 8,
                data: vec![digit],
            });
            assert!(matches!(received.try_recv(), Ok(BrewEvent::Dtmf { uuid: id, digit: value }) if id == uuid && value == digit));
        }
        for (length_bits, data) in [
            (0, vec![]),
            (7, vec![b'1']),
            (8, vec![0x01]),
            (8, vec![b'a']),
            (8, vec![b'1', 0]),
            (16, b"12".to_vec()),
        ] {
            worker.handle_frame(BrewFrameMessage {
                frame_type: FRAME_TYPE_DTMF_DATA,
                identifier: uuid,
                length_bits,
                data,
            });
            assert!(received.try_recv().is_err());
        }
    }
}
