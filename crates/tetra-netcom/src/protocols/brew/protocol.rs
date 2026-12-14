//! Brew message constants and the parsed message types. Every message starts with a class
//! byte and a type byte; integer fields are little-endian. [`codec`](super::codec) parses
//! and builds the messages.

pub use tetra_core::dtmf::DtmfSignal;
use uuid::Uuid;

/// WebSocket subprotocol negotiated on Brew connections
pub const BREW_SUBPROTOCOL: &str = "brew";

/// HTTP path on which a Brew client authenticates and is handed its WebSocket endpoint
pub const BREW_ENDPOINT_PATH: &str = "/brew/";

/// Longest SDS payload a base station accepts over Brew, in bits
pub const BREW_SDS_MAX_BITS: u16 = 2047;

// ─── Message classes ───────────────────────────────────────────────

pub const BREW_CLASS_SUBSCRIBER: u8 = 0xf0;
pub const BREW_CLASS_CALL_CONTROL: u8 = 0xf1;
pub const BREW_CLASS_FRAME: u8 = 0xf2;
pub const BREW_CLASS_ERROR: u8 = 0xf3;
pub const BREW_CLASS_SERVICE: u8 = 0xf4;

// ─── Subscriber control types (0xf0) ──────────────────────────────

pub const BREW_SUBSCRIBER_DEREGISTER: u8 = 0;
pub const BREW_SUBSCRIBER_REGISTER: u8 = 1;
pub const BREW_SUBSCRIBER_REREGISTER: u8 = 2;
pub const BREW_SUBSCRIBER_AFFILIATE: u8 = 8;
pub const BREW_SUBSCRIBER_DEAFFILIATE: u8 = 9;

// ─── Call control types (0xf1) ────────────────────────────────────

pub const CALL_STATE_GROUP_TX: u8 = 2;
pub const CALL_STATE_GROUP_IDLE: u8 = 3;
pub const CALL_STATE_SETUP_REQUEST: u8 = 4;
pub const CALL_STATE_SETUP_ACCEPT: u8 = 5;
pub const CALL_STATE_SETUP_REJECT: u8 = 6;
pub const CALL_STATE_CALL_ALERT: u8 = 7;
pub const CALL_STATE_CONNECT_REQUEST: u8 = 8;
pub const CALL_STATE_CONNECT_CONFIRM: u8 = 9;
pub const CALL_STATE_CALL_RELEASE: u8 = 10;
pub const CALL_STATE_SHORT_TRANSFER: u8 = 11;
pub const CALL_STATE_SIMPLEX_GRANTED: u8 = 12;
pub const CALL_STATE_SIMPLEX_IDLE: u8 = 13;

// ─── Frame types (0xf2) ──────────────────────────────────────────

pub const FRAME_TYPE_TRAFFIC_CHANNEL: u8 = 0;
pub const FRAME_TYPE_SDS_TRANSFER: u8 = 1;
pub const FRAME_TYPE_SDS_REPORT: u8 = 2;
pub const FRAME_TYPE_DTMF_DATA: u8 = 3;
pub const FRAME_TYPE_PACKET_DATA: u8 = 4;

/// Private BlueStation extension, enabled only after a capability exchange.
pub const FRAME_TYPE_DTMF_SIGNALLING: u8 = 0x80;
/// Namespaced JSON capability offer/acknowledgement for the extension above.
pub const SERVICE_TYPE_DTMF_SIGNALLING: u8 = 0x80;
/// Explicit opt-in before a server offers the private extension.
pub const DTMF_SIGNALLING_HEADER: &str = "X-BlueStation-Dtmf";

// ─── Error types (0xf3) ──────────────────────────────────────────

pub const BREW_TYPE_MALFORMED: u8 = 0;
pub const BREW_TYPE_RESTRICTED: u8 = 1;

// ─── Parsed message types ─────────────────────────────────────────

/// Top-level parsed Brew message
#[derive(Debug, Clone)]
pub enum BrewMessage {
    Subscriber(BrewSubscriberMessage),
    CallControl(BrewCallControlMessage),
    Frame(BrewFrameMessage),
    Error(BrewErrorMessage),
    Service(BrewServiceMessage),
}

/// Subscriber control (0xf0)
#[derive(Debug, Clone)]
pub struct BrewSubscriberMessage {
    pub msg_type: u8,
    pub number: u32,      // ISSI
    pub time: u64,        // UNIX timestamp
    pub fraction: u32,    // Nanoseconds
    pub groups: Vec<u32>, // GSSIs (for affiliate/deaffiliate)
}

/// Group transmission data, part of CALL_STATE_GROUP_TX
#[derive(Debug, Clone)]
pub struct BrewGroupTransmission {
    pub source: u32,      // ISSI of caller
    pub destination: u32, // GSSI of group
    pub priority: u8,
    pub access: u8,
    pub service: u16, // Speech service
}

/// Circuit/PBX/phone call data, part of SETUP_REQUEST / CONNECT_REQUEST
#[derive(Debug, Clone)]
pub struct BrewCircularCall {
    pub source: u32,
    pub destination: u32,
    pub number: String,
    pub priority: u8,
    pub service: u8,
    pub mode: u8,
    pub duplex: u8,
    pub method: u8,
    pub communication: u8,
    pub grant: u8,
    pub permission: u8,
    pub timeout: u8,
    pub ownership: u8,
    pub queued: u8,
}

/// Circuit grant payload, part of CONNECT_CONFIRM / SIMPLEX_* states
#[derive(Debug, Clone)]
pub struct BrewCircularGrant {
    pub grant: u8,
    pub permission: u8,
}

/// Call control (0xf1)
#[derive(Debug, Clone)]
pub struct BrewCallControlMessage {
    pub call_state: u8,
    pub identifier: Uuid, // Call session UUID (16 bytes)
    pub payload: BrewCallPayload,
}

/// Union-like payload for call control messages
#[derive(Debug, Clone)]
pub enum BrewCallPayload {
    /// CALL_STATE_GROUP_TX
    GroupTransmission(BrewGroupTransmission),
    /// CALL_STATE_GROUP_IDLE, CALL_STATE_SETUP_REJECT, CALL_STATE_CALL_RELEASE
    Cause(u8),
    /// CALL_STATE_SETUP_ACCEPT, CALL_STATE_CALL_ALERT — no extra payload
    Empty,
    /// CALL_STATE_SETUP_REQUEST, CALL_STATE_CONNECT_REQUEST
    CircularCall(BrewCircularCall),
    /// CALL_STATE_CONNECT_CONFIRM, CALL_STATE_SIMPLEX_GRANTED, CALL_STATE_SIMPLEX_IDLE
    CircularGrant(BrewCircularGrant),
    /// CALL_STATE_SHORT_TRANSFER (SDS header)
    ShortTransfer { source: u32, destination: u32 },
    /// Unknown/unhandled call state
    Raw(Vec<u8>),
}

/// Voice and data frames (0xf2)
#[derive(Debug, Clone)]
pub struct BrewFrameMessage {
    pub frame_type: u8,
    pub identifier: Uuid, // Call session UUID
    pub length_bits: u16, // Length of data in bits
    pub data: Vec<u8>,
}

/// Error messages (0xf3)
#[derive(Debug, Clone)]
pub struct BrewErrorMessage {
    pub error_type: u8,
    pub data: Vec<u8>,
}

/// Service messages (0xf4)
#[derive(Debug, Clone)]
pub struct BrewServiceMessage {
    pub service_type: u8,
    pub json_data: String,
}
