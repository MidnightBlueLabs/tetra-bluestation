//! Telemetry events a node pushes to the peers that subscribed to them, and the
//! state records they carry.

use super::authorization::{NetcomAuthorization, NetcomServiceUsage};
use super::subscriber_provisioning::{SubscriberProvisioningChange, SubscriberProvisioningVersion};
use super::tetra::{AieAlg, TdmaTime};
use bitcode::{Decode, Encode};
use serde::{Deserialize, Serialize};

/// Outbound event emitted by an entity, forwarded to subscribed remotes.
#[derive(Debug, Clone, Encode, Decode, Serialize, Deserialize)]
pub enum TelemetryEvent {
    /// An MS registration was accepted. Sent for new registrations as well as for
    /// re-registrations of a known MS; replaces any state the remote tracks for this ISSI.
    MsRegistration { ms: MsInfo },
    /// The MS with ISSI `issi` was deregistered, which also ends all its group attachments.
    MsDeregistration { issi: u32 },
    /// The MS with ISSI `issi` attached to the groups listed by GSSI in `gssis`.
    MsGroupAttach { issi: u32, gssis: Vec<u32> },
    /// The MS with ISSI `issi` detached from the groups listed by GSSI in `gssis`.
    MsGroupDetach { issi: u32, gssis: Vec<u32> },

    /// Periodic base station resource usage, emitted by the netcom broker.
    SystemState(SystemState),

    /// A circuit was allocated for a new call. A remote already tracking a call with this
    /// `call_id` must treat that one as ended and replace it.
    CallStarted { call: CallInfo },
    /// One or more fields of `CallInfo` changed. Always carries the full record.
    CallUpdated { call: CallInfo },
    /// The circuit of call [`call_id`](CallInfo::call_id) was torn down and its timeslot(s)
    /// freed, `duration_ms` after the call started.
    CallEnded { call_id: u16, duration_ms: u64 },

    /// The connection state of a remote endpoint (a netcom endpoint or the Brew link) changed.
    EndpointStateChanged { endpoint: EndpointStatus },
    /// A peer connected to (`connected`) or disconnected from one of the node's own servers.
    InboundSessionChanged { session: InboundSession, connected: bool },

    /// The subscriber provisioning changed to `version` through `change`. Right after a
    /// subscription, the subscriber service sends the current version without a change. A
    /// receiver applies a change only to the version just before `version`, and retrieves the
    /// provisioning again if it holds another one.
    SubscriberProvisioning {
        version: SubscriberProvisioningVersion,
        change: Option<SubscriberProvisioningChange>,
    },

    /// An event defined outside this crate. `kind` names the extension event and `raw_data`
    /// is its payload in an encoding the extension chooses; see
    /// [`NetcomRequest::CustomRequest`](super::request::NetcomRequest::CustomRequest).
    Custom { kind: String, raw_data: String },
}

/// Payload-free discriminator used for subscription filtering. Several
/// [`TelemetryEvent`] variants may share one type, so that a remote can only
/// subscribe to a consistent set of events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Encode, Decode, Serialize, Deserialize)]
pub enum TelemetryEventType {
    /// [`TelemetryEvent::MsRegistration`], [`TelemetryEvent::MsDeregistration`],
    /// [`TelemetryEvent::MsGroupAttach`] and [`TelemetryEvent::MsGroupDetach`]
    MsState,
    /// [`TelemetryEvent::SystemState`]
    SystemState,
    /// [`TelemetryEvent::CallStarted`], [`TelemetryEvent::CallUpdated`] and [`TelemetryEvent::CallEnded`]
    CallState,
    /// [`TelemetryEvent::EndpointStateChanged`] and [`TelemetryEvent::InboundSessionChanged`]
    Connectivity,
    /// [`TelemetryEvent::Custom`], of any `kind`
    Custom,
    /// [`TelemetryEvent::SubscriberProvisioning`]
    SubscriberProvisioning,
}

/// Connection state of a remote endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub enum EndpointState {
    /// The connection is up
    Connected,
    /// The connection is down; the node keeps retrying
    Disconnected,
    /// Brew only: the link was closed because the core forced the base station into LST.
    Suspended,
    /// The endpoint refused the connection because it speaks another protocol version.
    /// The node keeps retrying, and connects once both sides run the same version.
    ProtocolMismatch,
}

/// Protocol of a connection between nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Encode, Decode, Serialize, Deserialize)]
pub enum EndpointKind {
    /// A base station's link to a Brew server (network core or TetraPack)
    Brew,
    /// A link between netcom nodes
    Netcom,
}

/// Connection state of one remote endpoint the node connects to. An endpoint is identified
/// by its kind and address.
#[derive(Debug, Clone, PartialEq, Encode, Decode, Serialize, Deserialize)]
pub struct EndpointStatus {
    /// Protocol of the link
    pub kind: EndpointKind,
    /// "host:port" of the endpoint
    pub address: String,
    /// Username the node authenticates with at the endpoint, if any
    pub username: Option<String>,
    /// The link uses TLS
    pub tls: bool,
    /// Services the base station uses this endpoint for; empty for Brew
    pub usage: Vec<NetcomServiceUsage>,
    /// Authorizations granted to this endpoint; empty for Brew
    pub authorizations: Vec<NetcomAuthorization>,
    /// Current connection state
    pub state: EndpointState,
    /// Wall-clock time of the last state change, in milliseconds since the Unix epoch
    pub since_unix_ms: u64,
    /// Only set in a connectivity snapshot: this is the endpoint that requested it
    pub is_requester: bool,
}

/// A peer connected to one of the node's own servers.
#[derive(Debug, Clone, PartialEq, Encode, Decode, Serialize, Deserialize)]
pub struct InboundSession {
    /// Protocol of the session
    pub kind: EndpointKind,
    /// Username the peer authenticated with, None without authentication
    pub username: Option<String>,
    /// "ip:port" the peer connects from; identifies the session
    pub peer: String,
    /// Wall-clock time the peer connected, in milliseconds since the Unix epoch
    pub since_unix_ms: u64,
}

/// State of one registered MS, as reported in MS telemetry and in MS state snapshots.
#[derive(Debug, Clone, PartialEq, Encode, Decode, Serialize, Deserialize)]
pub struct MsInfo {
    /// ISSI of the MS
    pub issi: u32,
    /// The last registration was authenticated
    pub authenticated: bool,
    /// Negotiated air interface encryption algorithm, None for a clear (class 1) MS
    pub cipher: Option<AieAlg>,
    /// Attached groups, sorted by GSSI
    pub attached_groups: Vec<u32>,
    /// Wall-clock time of first registration on this cell, in milliseconds since the Unix epoch
    pub registered_unix_ms: u64,
}

/// Snapshot of base station resource usage.
#[derive(Debug, Clone, Encode, Decode, Serialize, Deserialize)]
pub struct SystemState {
    /// Wall-clock time of the sample, in milliseconds since the Unix epoch
    pub ts_unix_ms: u64,
    /// Downlink TDMA time of a base station when the sample was taken, for reference.
    /// None on nodes without a radio stack.
    pub tdma_time: Option<TdmaTime>,
    /// Nominal interval between consecutive samples
    pub interval_ms: u64,
    /// Seconds since the base station process started
    pub uptime_s: u64,
    /// CPU usage of the base station process, in percent of one core
    pub proc_cpu_pct: f32,
    /// CPU usage of the whole system, in percent of all cores
    pub sys_cpu_pct: f32,
    /// System load averages over 1, 5 and 15 minutes
    pub load_avg: [f32; 3],
    /// Resident set size of the base station process
    pub proc_rss_bytes: u64,
    /// Total memory of the system
    pub mem_total_bytes: u64,
    /// Memory available for new allocations without swapping
    pub mem_available_bytes: u64,
    /// Version of the subscriber provisioning a base station applied, None if it uses none
    pub subscriber_provisioning: Option<SubscriberProvisioningVersion>,
}

/// Kind of call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub enum CallKind {
    /// Call between two individual subscribers
    Individual,
    /// Call to a group
    Group,
}

/// Phase of a call, as seen by the base station.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub enum CallPhase {
    /// Individual call set up, waiting for the called party to answer. `has_alerted` is set
    /// once the called party reported ringing.
    Alerting { has_alerted: bool },
    /// Traffic channel through-connected; `CallInfo::floor` holds the talker, if any.
    Tx,
    /// Transmission ceased; the channel stays allocated for a new talker.
    Hangtime,
    /// Release started; the circuit is removed shortly after.
    Releasing,
}

/// State of one call, as reported in call telemetry and in call state snapshots.
#[derive(Debug, Clone, PartialEq, Encode, Decode, Serialize, Deserialize)]
pub struct CallInfo {
    /// Call identifier, unique among the base station's current calls
    pub call_id: u16,
    /// Individual or group call
    pub kind: CallKind,
    /// Current phase of the call
    pub phase: CallPhase,
    /// ISSI that opened the call, zero for a call pushed in by the network
    pub caller: u32,
    /// Called ISSI or GSSI
    pub callee: u32,
    /// ISSI currently holding the floor
    pub floor: Option<u32>,
    /// The call was opened by a local MS rather than by the network
    pub local_origin: bool,
    /// Network-originated individual call towards a local MS
    pub mobile_terminated: bool,
    /// Duplex as negotiated on air
    pub duplex: bool,
    /// Individual call with hook on/hook off signalling, so the called party must answer;
    /// false for direct through-connect
    pub hook_on_off: bool,
    /// Local downlink timeslots occupied by the call
    pub dl_slots: Vec<u8>,
    /// Local uplink timeslots occupied by the call
    pub ul_slots: Vec<u8>,
    /// Air interface encryption algorithm, None for a call in clear
    pub aie: Option<AieAlg>,
    /// Voice frames are end-to-end encrypted
    pub e2ee: bool,
    /// Wall-clock time of call start, in milliseconds since the Unix epoch
    pub started_unix_ms: u64,
}
