//! Parsing and building of binary Brew messages.

use tetra_core::dtmf::{DtmfSignal, MAX_LEGACY_DTMF_DIGITS};
use uuid::Uuid;

use crate::protocols::brew::protocol::*;

// ─── Parsing ──────────────────────────────────────────────────────

/// Parse error
#[derive(Debug)]
pub enum BrewParseError {
    TooShort(usize),
    UnknownClass(u8),
    InvalidUtf8,
    InvalidUuid,
    InvalidDtmf,
    InvalidCapability,
}

impl std::fmt::Display for BrewParseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooShort(n) => write!(f, "message too short: {} bytes", n),
            Self::UnknownClass(c) => write!(f, "unknown message class: 0x{:02x}", c),
            Self::InvalidUtf8 => write!(f, "invalid UTF-8 in service message"),
            Self::InvalidUuid => write!(f, "invalid UUID in call control message"),
            Self::InvalidDtmf => write!(f, "invalid DTMF signalling payload"),
            Self::InvalidCapability => write!(f, "invalid DTMF capability message"),
        }
    }
}

/// Read a little-endian u16 from a byte slice
fn read_u16_le(data: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([data[offset], data[offset + 1]])
}

/// Read a little-endian u32 from a byte slice
fn read_u32_le(data: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([data[offset], data[offset + 1], data[offset + 2], data[offset + 3]])
}

/// Read a little-endian u64 from a byte slice
fn read_u64_le(data: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
        data[offset + 4],
        data[offset + 5],
        data[offset + 6],
        data[offset + 7],
    ])
}

/// Write a little-endian u16 to a byte vec
fn write_u16_le(buf: &mut Vec<u8>, val: u16) {
    buf.extend_from_slice(&val.to_le_bytes());
}

/// Write a little-endian u32 to a byte vec
fn write_u32_le(buf: &mut Vec<u8>, val: u32) {
    buf.extend_from_slice(&val.to_le_bytes());
}

/// Write a little-endian u64 to a byte vec
fn write_u64_le(buf: &mut Vec<u8>, val: u64) {
    buf.extend_from_slice(&val.to_le_bytes());
}

const CIRCULAR_NUMBER_LEN: usize = 32;
const CIRCULAR_CALL_LEN: usize = 4 + 4 + CIRCULAR_NUMBER_LEN + 11;

/// Read a NUL-terminated fixed-width ASCII field.
fn parse_fixed_ascii(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
    bytes[..end].iter().copied().filter(|b| b.is_ascii()).map(char::from).collect()
}

/// Write an ASCII string into a fixed-width zero-padded field.
fn write_fixed_ascii(buf: &mut Vec<u8>, value: &str, width: usize) {
    let bytes = value.as_bytes();
    let copy_len = bytes.len().min(width);
    buf.extend_from_slice(&bytes[..copy_len]);
    if width > copy_len {
        buf.resize(buf.len() + (width - copy_len), 0);
    }
}

/// Parse a raw binary Brew message into a typed BrewMessage
pub fn parse_brew_message(data: &[u8]) -> Result<BrewMessage, BrewParseError> {
    if data.len() < 2 {
        return Err(BrewParseError::TooShort(data.len()));
    }

    let kind = data[0];
    let msg_type = data[1];

    match kind {
        BREW_CLASS_SUBSCRIBER => parse_subscriber(msg_type, data),
        BREW_CLASS_CALL_CONTROL => parse_call_control(msg_type, data),
        BREW_CLASS_FRAME => parse_frame(msg_type, data),
        BREW_CLASS_ERROR => parse_error(msg_type, data),
        BREW_CLASS_SERVICE => parse_service(msg_type, data),
        _ => Err(BrewParseError::UnknownClass(kind)),
    }
}

fn parse_subscriber(msg_type: u8, data: &[u8]) -> Result<BrewMessage, BrewParseError> {
    // Minimum: kind(1) + type(1) + number(4) + time(8) + fraction(4) = 18 bytes
    if data.len() < 18 {
        return Err(BrewParseError::TooShort(data.len()));
    }

    let number = read_u32_le(data, 2);
    let time = read_u64_le(data, 6);
    let fraction = read_u32_le(data, 14);

    // Remaining bytes are GSSIs (4 bytes each) for affiliate/deaffiliate
    let mut groups = Vec::new();
    let mut offset = 18;
    while offset + 4 <= data.len() {
        groups.push(read_u32_le(data, offset));
        offset += 4;
    }

    Ok(BrewMessage::Subscriber(BrewSubscriberMessage {
        msg_type,
        number,
        time,
        fraction,
        groups,
    }))
}

fn parse_call_control(call_state: u8, data: &[u8]) -> Result<BrewMessage, BrewParseError> {
    // Minimum: kind(1) + type(1) + uuid(16) = 18 bytes
    if data.len() < 18 {
        return Err(BrewParseError::TooShort(data.len()));
    }

    let uuid_bytes: [u8; 16] = data[2..18].try_into().map_err(|_| BrewParseError::InvalidUuid)?;
    let identifier = Uuid::from_bytes(uuid_bytes);

    let payload_data = &data[18..];

    let payload = match call_state {
        CALL_STATE_GROUP_TX => {
            // BrewGroupTransmission: source(4) + destination(4) + priority(1) + access(1) + service(2) = 12 bytes
            if payload_data.len() < 12 {
                return Err(BrewParseError::TooShort(data.len()));
            }
            BrewCallPayload::GroupTransmission(BrewGroupTransmission {
                source: read_u32_le(payload_data, 0),
                destination: read_u32_le(payload_data, 4),
                priority: payload_data[8],
                access: payload_data[9],
                service: read_u16_le(payload_data, 10),
            })
        }

        CALL_STATE_SETUP_REQUEST | CALL_STATE_CONNECT_REQUEST => {
            if payload_data.len() < CIRCULAR_CALL_LEN {
                return Err(BrewParseError::TooShort(data.len()));
            }
            BrewCallPayload::CircularCall(BrewCircularCall {
                source: read_u32_le(payload_data, 0),
                destination: read_u32_le(payload_data, 4),
                number: parse_fixed_ascii(&payload_data[8..8 + CIRCULAR_NUMBER_LEN]),
                priority: payload_data[40],
                service: payload_data[41],
                mode: payload_data[42],
                duplex: payload_data[43],
                method: payload_data[44],
                communication: payload_data[45],
                grant: payload_data[46],
                permission: payload_data[47],
                timeout: payload_data[48],
                ownership: payload_data[49],
                queued: payload_data[50],
            })
        }

        CALL_STATE_GROUP_IDLE | CALL_STATE_SETUP_REJECT | CALL_STATE_CALL_RELEASE => {
            // Single byte cause
            if payload_data.is_empty() {
                return Err(BrewParseError::TooShort(data.len()));
            }
            BrewCallPayload::Cause(payload_data[0])
        }

        CALL_STATE_SETUP_ACCEPT | CALL_STATE_CALL_ALERT => {
            // No extra payload
            BrewCallPayload::Empty
        }

        CALL_STATE_CONNECT_CONFIRM | CALL_STATE_SIMPLEX_GRANTED | CALL_STATE_SIMPLEX_IDLE => {
            if payload_data.len() < 2 {
                return Err(BrewParseError::TooShort(data.len()));
            }
            BrewCallPayload::CircularGrant(BrewCircularGrant {
                grant: payload_data[0],
                permission: payload_data[1],
            })
        }

        CALL_STATE_SHORT_TRANSFER => {
            // BrewShortData: source(4) + destination(4) + number[32](char) = 40 bytes
            if payload_data.len() < 8 {
                return Err(BrewParseError::TooShort(data.len()));
            }
            BrewCallPayload::ShortTransfer {
                source: read_u32_le(payload_data, 0),
                destination: read_u32_le(payload_data, 4),
            }
        }

        _ => {
            // Store raw for unhandled types
            BrewCallPayload::Raw(payload_data.to_vec())
        }
    };

    Ok(BrewMessage::CallControl(BrewCallControlMessage {
        call_state,
        identifier,
        payload,
    }))
}

fn parse_frame(frame_type: u8, data: &[u8]) -> Result<BrewMessage, BrewParseError> {
    // kind(1) + type(1) + uuid(16) + length(2) = 20 bytes minimum
    if data.len() < 20 {
        return Err(BrewParseError::TooShort(data.len()));
    }

    let uuid_bytes: [u8; 16] = data[2..18].try_into().map_err(|_| BrewParseError::InvalidUuid)?;
    let identifier = Uuid::from_bytes(uuid_bytes);

    let length_bits = read_u16_le(data, 18);
    let frame_data = data[20..].to_vec();

    Ok(BrewMessage::Frame(BrewFrameMessage {
        frame_type,
        identifier,
        length_bits,
        data: frame_data,
    }))
}

fn parse_error(error_type: u8, data: &[u8]) -> Result<BrewMessage, BrewParseError> {
    Ok(BrewMessage::Error(BrewErrorMessage {
        error_type,
        data: data[2..].to_vec(),
    }))
}

fn parse_service(service_type: u8, data: &[u8]) -> Result<BrewMessage, BrewParseError> {
    // Data is NULL-terminated JSON
    let json_bytes = &data[2..];
    // Find NULL terminator or use full length
    let end = json_bytes.iter().position(|&b| b == 0).unwrap_or(json_bytes.len());
    let json_str = std::str::from_utf8(&json_bytes[..end]).map_err(|_| BrewParseError::InvalidUtf8)?;

    Ok(BrewMessage::Service(BrewServiceMessage {
        service_type,
        json_data: json_str.to_string(),
    }))
}

// ─── Building (outgoing messages) ─────────────────────────────────

/// Build a subscriber registration message
pub fn build_subscriber_register(issi: u32, groups: &[u32]) -> Vec<u8> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();

    let mut buf = Vec::with_capacity(18 + groups.len() * 4);
    buf.push(BREW_CLASS_SUBSCRIBER);
    buf.push(BREW_SUBSCRIBER_REGISTER);
    write_u32_le(&mut buf, issi);
    write_u64_le(&mut buf, now.as_secs());
    write_u32_le(&mut buf, now.subsec_nanos());
    buf
}

/// Build a subscriber re-registration message (for already-registered subscribers)
pub fn build_subscriber_reregister(issi: u32) -> Vec<u8> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();

    let mut buf = Vec::with_capacity(18);
    buf.push(BREW_CLASS_SUBSCRIBER);
    buf.push(BREW_SUBSCRIBER_REREGISTER);
    write_u32_le(&mut buf, issi);
    write_u64_le(&mut buf, now.as_secs());
    write_u32_le(&mut buf, now.subsec_nanos());
    buf
}

/// Build a subscriber affiliation message
pub fn build_subscriber_affiliate(issi: u32, groups: &[u32]) -> Vec<u8> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();

    let mut buf = Vec::with_capacity(18 + groups.len() * 4);
    buf.push(BREW_CLASS_SUBSCRIBER);
    buf.push(BREW_SUBSCRIBER_AFFILIATE);
    write_u32_le(&mut buf, issi);
    write_u64_le(&mut buf, now.as_secs());
    write_u32_le(&mut buf, now.subsec_nanos());
    for &gssi in groups {
        write_u32_le(&mut buf, gssi);
    }
    buf
}

/// Build a subscriber deaffiliation message
pub fn build_subscriber_deaffiliate(issi: u32, groups: &[u32]) -> Vec<u8> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();

    let mut buf = Vec::with_capacity(18 + groups.len() * 4);
    buf.push(BREW_CLASS_SUBSCRIBER);
    buf.push(BREW_SUBSCRIBER_DEAFFILIATE);
    write_u32_le(&mut buf, issi);
    write_u64_le(&mut buf, now.as_secs());
    write_u32_le(&mut buf, now.subsec_nanos());
    for &gssi in groups {
        write_u32_le(&mut buf, gssi);
    }
    buf
}

/// Build a subscriber deregistration message
pub fn build_subscriber_deregister(issi: u32) -> Vec<u8> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();

    let mut buf = Vec::with_capacity(18);
    buf.push(BREW_CLASS_SUBSCRIBER);
    buf.push(BREW_SUBSCRIBER_DEREGISTER);
    write_u32_le(&mut buf, issi);
    write_u64_le(&mut buf, now.as_secs());
    write_u32_le(&mut buf, now.subsec_nanos());
    buf
}

/// Build a group call transmission start message (GROUP_TX)
/// Sent when a local radio starts transmitting on a subscribed group
pub fn build_group_tx(session_uuid: &Uuid, source_issi: u32, dest_gssi: u32, priority: u8, service: u16) -> Vec<u8> {
    // kind(1) + type(1) + uuid(16) + source(4) + dest(4) + priority(1) + access(1) + service(2) = 30
    let mut buf = Vec::with_capacity(30);
    buf.push(BREW_CLASS_CALL_CONTROL);
    buf.push(CALL_STATE_GROUP_TX);
    buf.extend_from_slice(session_uuid.as_bytes());
    write_u32_le(&mut buf, source_issi);
    write_u32_le(&mut buf, dest_gssi);
    buf.push(priority);
    buf.push(0); // access = 0 (normal)
    write_u16_le(&mut buf, service);
    buf
}

fn build_circular_call(call_state: u8, session_uuid: &Uuid, call: &BrewCircularCall) -> Vec<u8> {
    let mut buf = Vec::with_capacity(2 + 16 + CIRCULAR_CALL_LEN);
    buf.push(BREW_CLASS_CALL_CONTROL);
    buf.push(call_state);
    buf.extend_from_slice(session_uuid.as_bytes());
    write_u32_le(&mut buf, call.source);
    write_u32_le(&mut buf, call.destination);
    write_fixed_ascii(&mut buf, &call.number, CIRCULAR_NUMBER_LEN);
    buf.push(call.priority);
    buf.push(call.service);
    buf.push(call.mode);
    buf.push(call.duplex);
    buf.push(call.method);
    buf.push(call.communication);
    buf.push(call.grant);
    buf.push(call.permission);
    buf.push(call.timeout);
    buf.push(call.ownership);
    buf.push(call.queued);
    buf
}

/// Build SETUP_REQUEST for circuit/PBX/phone calls.
pub fn build_setup_request(session_uuid: &Uuid, call: &BrewCircularCall) -> Vec<u8> {
    build_circular_call(CALL_STATE_SETUP_REQUEST, session_uuid, call)
}

/// Build CONNECT_REQUEST for circuit/PBX/phone calls.
pub fn build_connect_request(session_uuid: &Uuid, call: &BrewCircularCall) -> Vec<u8> {
    build_circular_call(CALL_STATE_CONNECT_REQUEST, session_uuid, call)
}

/// Build SETUP_ACCEPT with no payload.
pub fn build_setup_accept(session_uuid: &Uuid) -> Vec<u8> {
    let mut buf = Vec::with_capacity(18);
    buf.push(BREW_CLASS_CALL_CONTROL);
    buf.push(CALL_STATE_SETUP_ACCEPT);
    buf.extend_from_slice(session_uuid.as_bytes());
    buf
}

/// Build CALL_ALERT with no payload.
pub fn build_call_alert(session_uuid: &Uuid) -> Vec<u8> {
    let mut buf = Vec::with_capacity(18);
    buf.push(BREW_CLASS_CALL_CONTROL);
    buf.push(CALL_STATE_CALL_ALERT);
    buf.extend_from_slice(session_uuid.as_bytes());
    buf
}

/// Build SETUP_REJECT with cause payload.
pub fn build_setup_reject(session_uuid: &Uuid, cause: u8) -> Vec<u8> {
    let mut buf = Vec::with_capacity(19);
    buf.push(BREW_CLASS_CALL_CONTROL);
    buf.push(CALL_STATE_SETUP_REJECT);
    buf.extend_from_slice(session_uuid.as_bytes());
    buf.push(cause);
    buf
}

fn build_circular_grant(call_state: u8, session_uuid: &Uuid, grant: u8, permission: u8) -> Vec<u8> {
    let mut buf = Vec::with_capacity(20);
    buf.push(BREW_CLASS_CALL_CONTROL);
    buf.push(call_state);
    buf.extend_from_slice(session_uuid.as_bytes());
    buf.push(grant);
    buf.push(permission);
    buf
}

/// Build CONNECT_CONFIRM with grant payload.
pub fn build_connect_confirm(session_uuid: &Uuid, grant: u8, permission: u8) -> Vec<u8> {
    build_circular_grant(CALL_STATE_CONNECT_CONFIRM, session_uuid, grant, permission)
}

/// Build SIMPLEX_GRANTED with grant payload.
pub fn build_simplex_granted(session_uuid: &Uuid, grant: u8, permission: u8) -> Vec<u8> {
    build_circular_grant(CALL_STATE_SIMPLEX_GRANTED, session_uuid, grant, permission)
}

/// Build SIMPLEX_IDLE with grant payload.
pub fn build_simplex_idle(session_uuid: &Uuid, grant: u8, permission: u8) -> Vec<u8> {
    build_circular_grant(CALL_STATE_SIMPLEX_IDLE, session_uuid, grant, permission)
}

/// Build CALL_RELEASE with cause payload.
pub fn build_call_release(session_uuid: &Uuid, cause: u8) -> Vec<u8> {
    let mut buf = Vec::with_capacity(19);
    buf.push(BREW_CLASS_CALL_CONTROL);
    buf.push(CALL_STATE_CALL_RELEASE);
    buf.extend_from_slice(session_uuid.as_bytes());
    buf.push(cause);
    buf
}

/// Build a DTMF data frame message.
pub fn build_dtmf_frame(session_uuid: &Uuid, length_bits: u16, data: &[u8]) -> Vec<u8> {
    build_frame(session_uuid, FRAME_TYPE_DTMF_DATA, length_bits, data)
}

fn build_frame(session_uuid: &Uuid, frame_type: u8, length_bits: u16, data: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(20 + data.len());
    buf.push(BREW_CLASS_FRAME);
    buf.push(frame_type);
    buf.extend_from_slice(session_uuid.as_bytes());
    write_u16_le(&mut buf, length_bits);
    buf.extend_from_slice(data);
    buf
}

/// Capability offer from the core, echoed once by a supporting base station as acknowledgement.
pub fn build_dtmf_capability() -> Vec<u8> {
    let mut data = vec![BREW_CLASS_SERVICE, SERVICE_TYPE_DTMF_SIGNALLING];
    data.extend_from_slice(b"{\"extension\":\"bluestation.dtmf\",\"version\":1}\0");
    data
}

pub fn is_dtmf_capability(service: &BrewServiceMessage) -> Result<bool, BrewParseError> {
    if service.service_type != SERVICE_TYPE_DTMF_SIGNALLING {
        return Ok(false);
    }
    #[derive(serde::Deserialize)]
    struct Capability {
        extension: String,
        version: u16,
    }
    let capability: Capability = serde_json::from_str(&service.json_data).map_err(|_| BrewParseError::InvalidCapability)?;
    Ok(capability.extension == "bluestation.dtmf" && capability.version == 1)
}

/// Version-1 payload: indication kind followed by ASCII digits for Start/Legacy only.
pub fn build_dtmf_signalling(session_uuid: &Uuid, signal: &DtmfSignal) -> Result<Vec<u8>, BrewParseError> {
    if !signal.is_valid() {
        return Err(BrewParseError::InvalidDtmf);
    }
    let (kind, digits): (u8, &[u8]) = match signal {
        DtmfSignal::Start(digits) => (0, digits),
        DtmfSignal::End => (1, &[]),
        DtmfSignal::NotSupported => (2, &[]),
        DtmfSignal::NotSubscribed => (3, &[]),
        DtmfSignal::Legacy(digits) => (4, digits),
    };
    let mut payload = Vec::with_capacity(1 + digits.len());
    payload.push(kind);
    payload.extend_from_slice(digits);
    Ok(build_frame(
        session_uuid,
        FRAME_TYPE_DTMF_SIGNALLING,
        (payload.len() * 8) as u16,
        &payload,
    ))
}

pub fn parse_dtmf_signalling(frame: &BrewFrameMessage) -> Result<DtmfSignal, BrewParseError> {
    if frame.frame_type != FRAME_TYPE_DTMF_SIGNALLING
        || frame.data.len() > MAX_LEGACY_DTMF_DIGITS + 1
        || usize::from(frame.length_bits) != frame.data.len() * 8
    {
        return Err(BrewParseError::InvalidDtmf);
    }
    let signal = match frame.data.as_slice() {
        [0, digits @ ..] => DtmfSignal::Start(digits.to_vec()),
        [1] => DtmfSignal::End,
        [2] => DtmfSignal::NotSupported,
        [3] => DtmfSignal::NotSubscribed,
        [4, digits @ ..] => DtmfSignal::Legacy(digits.to_vec()),
        _ => return Err(BrewParseError::InvalidDtmf),
    };
    if !signal.is_valid() {
        return Err(BrewParseError::InvalidDtmf);
    }
    Ok(signal)
}

/// Build a voice frame message (ACELP traffic channel data)
/// `data` should be packed ACELP bits (1 bit per byte in STE format, with
/// a leading STE header byte prepended by the caller if needed)
pub fn build_voice_frame(session_uuid: &Uuid, length_bits: u16, data: &[u8]) -> Vec<u8> {
    // kind(1) + type(1) + uuid(16) + length(2) + data = 20 + data.len()
    let mut buf = Vec::with_capacity(20 + data.len());
    buf.push(BREW_CLASS_FRAME);
    buf.push(FRAME_TYPE_TRAFFIC_CHANNEL);
    buf.extend_from_slice(session_uuid.as_bytes());
    write_u16_le(&mut buf, length_bits);
    buf.extend_from_slice(data);
    buf
}

/// Build a group call idle (hangup) message
pub fn build_group_idle(session_uuid: &Uuid, cause: u8) -> Vec<u8> {
    let mut buf = Vec::with_capacity(19);
    buf.push(BREW_CLASS_CALL_CONTROL);
    buf.push(CALL_STATE_GROUP_IDLE);
    buf.extend_from_slice(session_uuid.as_bytes());
    buf.push(cause);
    buf
}

/// Build a CALL_STATE_SHORT_TRANSFER message (SDS header with source/dest/number)
pub fn build_short_transfer(session_uuid: &Uuid, source: u32, destination: u32) -> Vec<u8> {
    // kind(1) + type(1) + uuid(16) + source(4) + destination(4) + number[32](1 byte each) = 58
    let mut buf = Vec::with_capacity(58);
    buf.push(BREW_CLASS_CALL_CONTROL);
    buf.push(CALL_STATE_SHORT_TRANSFER);
    buf.extend_from_slice(session_uuid.as_bytes());
    write_u32_le(&mut buf, source);
    write_u32_le(&mut buf, destination);
    // number field: 32 bytes, zero-filled (external subscriber number not supported)
    buf.extend_from_slice(&[0u8; 32]);
    buf
}

/// Build a FRAME_TYPE_SDS_TRANSFER message (SDS Type 4 PDU payload)
pub fn build_sds_frame(session_uuid: &Uuid, length_bits: u16, data: &[u8]) -> Vec<u8> {
    // kind(1) + type(1) + uuid(16) + length(2) + data = 20 + data.len()
    let mut buf = Vec::with_capacity(20 + data.len());
    buf.push(BREW_CLASS_FRAME);
    buf.push(FRAME_TYPE_SDS_TRANSFER);
    buf.extend_from_slice(session_uuid.as_bytes());
    write_u16_le(&mut buf, length_bits);
    buf.extend_from_slice(data);
    buf
}

/// Build a FRAME_TYPE_SDS_REPORT message (delivery acknowledgement)
/// Wire: kind(1) + type(1) + uuid(16) + length_bits(2) + status(1) = 21 bytes
pub fn build_sds_report(session_uuid: &Uuid, status: u8) -> Vec<u8> {
    let mut buf = Vec::with_capacity(21);
    buf.push(BREW_CLASS_FRAME);
    buf.push(FRAME_TYPE_SDS_REPORT);
    buf.extend_from_slice(session_uuid.as_bytes());
    write_u16_le(&mut buf, 8); // length_bits = 8 (1 byte status)
    buf.push(status);
    buf
}

/// Build an error message (0xf3), e.g. [`BREW_TYPE_MALFORMED`] or [`BREW_TYPE_RESTRICTED`].
pub fn build_error(error_type: u8, data: &[u8]) -> Vec<u8> {
    let mut buf = Vec::with_capacity(2 + data.len());
    buf.push(BREW_CLASS_ERROR);
    buf.push(error_type);
    buf.extend_from_slice(data);
    buf
}

/// Offset of the session UUID in call control (0xf1) and frame (0xf2) messages.
const SESSION_OFFSET: usize = 2;
const SESSION_END: usize = SESSION_OFFSET + 16;

fn carries_session(data: &[u8]) -> bool {
    data.len() >= SESSION_END && matches!(data[0], BREW_CLASS_CALL_CONTROL | BREW_CLASS_FRAME)
}

/// Session UUID of a raw call control or frame message, `None` for other classes.
pub fn session_of(data: &[u8]) -> Option<Uuid> {
    if !carries_session(data) {
        return None;
    }
    Some(Uuid::from_bytes(data[SESSION_OFFSET..SESSION_END].try_into().ok()?))
}

/// Replace the session UUID of a raw call control or frame message in place, so a message can be
/// relayed onto another session without re-encoding. Returns false for messages without one.
pub fn rewrite_session(data: &mut [u8], uuid: &Uuid) -> bool {
    if !carries_session(data) {
        return false;
    }
    data[SESSION_OFFSET..SESSION_END].copy_from_slice(uuid.as_bytes());
    true
}

/// Build a service query (query subscriber profiles)
pub fn build_query_subscribers(issis: &[u32]) -> Vec<u8> {
    let json = serde_json::to_string(issis).unwrap_or_else(|_| "[]".to_string());
    let mut buf = Vec::with_capacity(3 + json.len());
    buf.push(BREW_CLASS_SERVICE);
    buf.push(1); // Query subscribers type
    buf.extend_from_slice(json.as_bytes());
    buf.push(0); // NULL terminator
    buf
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetra_core::dtmf::MAX_DTMF_DIGITS;

    #[test]
    fn dtmf_signalling_round_trips_all_indications_and_validates_payloads() {
        let uuid = Uuid::new_v4();
        for signal in [
            DtmfSignal::Start(b"11*#ABCD".to_vec()),
            DtmfSignal::End,
            DtmfSignal::NotSupported,
            DtmfSignal::NotSubscribed,
            DtmfSignal::Legacy(b"09".to_vec()),
            DtmfSignal::Start(vec![b'5'; MAX_DTMF_DIGITS]),
            DtmfSignal::Legacy(vec![b'5'; MAX_LEGACY_DTMF_DIGITS]),
        ] {
            let BrewMessage::Frame(mut frame) = parse_brew_message(&build_dtmf_signalling(&uuid, &signal).unwrap()).unwrap() else {
                panic!()
            };
            assert_eq!(frame.identifier, uuid);
            assert_eq!(parse_dtmf_signalling(&frame).unwrap(), signal);
            frame.length_bits -= 1;
            assert!(parse_dtmf_signalling(&frame).is_err());
        }
        for data in [vec![], vec![0], vec![1, b'1'], vec![5], vec![0, 5], vec![4, b'a']] {
            let frame = BrewFrameMessage {
                frame_type: FRAME_TYPE_DTMF_SIGNALLING,
                identifier: uuid,
                length_bits: (data.len() * 8) as u16,
                data,
            };
            assert!(parse_dtmf_signalling(&frame).is_err());
        }
        let BrewMessage::Service(mut capability) = parse_brew_message(&build_dtmf_capability()).unwrap() else {
            panic!()
        };
        assert!(is_dtmf_capability(&capability).unwrap());
        capability.json_data = r#"{"extension":"other","version":1}"#.into();
        assert!(!is_dtmf_capability(&capability).unwrap());
        capability.json_data = "invalid".into();
        assert!(is_dtmf_capability(&capability).is_err());
    }

    #[test]
    fn test_parse_group_tx() {
        let uuid = Uuid::new_v4();
        let mut data = vec![BREW_CLASS_CALL_CONTROL, CALL_STATE_GROUP_TX];
        data.extend_from_slice(uuid.as_bytes());
        // BrewGroupTransmission: source(4) + dest(4) + priority(1) + access(1) + service(2)
        write_u32_le(&mut data, 1001); // source ISSI
        write_u32_le(&mut data, 26); // destination GSSI
        data.push(3); // priority
        data.push(0); // access
        write_u16_le(&mut data, 0); // service

        let msg = parse_brew_message(&data).unwrap();
        if let BrewMessage::CallControl(cc) = msg {
            assert_eq!(cc.call_state, CALL_STATE_GROUP_TX);
            assert_eq!(cc.identifier, uuid);
            if let BrewCallPayload::GroupTransmission(gt) = cc.payload {
                assert_eq!(gt.source, 1001);
                assert_eq!(gt.destination, 26);
                assert_eq!(gt.priority, 3);
            } else {
                panic!("Expected GroupTransmission payload");
            }
        } else {
            panic!("Expected CallControl message");
        }
    }

    #[test]
    fn test_parse_voice_frame() {
        let uuid = Uuid::new_v4();
        let mut data = vec![BREW_CLASS_FRAME, FRAME_TYPE_TRAFFIC_CHANNEL];
        data.extend_from_slice(uuid.as_bytes());
        write_u16_le(&mut data, 274); // length in bits
        // 36 bytes of fake ACELP data
        let acelp = vec![0x80; 36];
        data.extend_from_slice(&acelp);

        let msg = parse_brew_message(&data).unwrap();
        if let BrewMessage::Frame(frame) = msg {
            assert_eq!(frame.frame_type, FRAME_TYPE_TRAFFIC_CHANNEL);
            assert_eq!(frame.identifier, uuid);
            assert_eq!(frame.length_bits, 274);
            assert_eq!(frame.data.len(), 36);
        } else {
            panic!("Expected Frame message");
        }
    }

    #[test]
    fn test_parse_short_transfer() {
        let uuid = Uuid::new_v4();
        let mut data = vec![BREW_CLASS_CALL_CONTROL, CALL_STATE_SHORT_TRANSFER];
        data.extend_from_slice(uuid.as_bytes());
        write_u32_le(&mut data, 5001); // source
        write_u32_le(&mut data, 6001); // destination
        // number field (32 bytes)
        let number_str = b"6001";
        data.extend_from_slice(number_str);
        data.resize(data.len() + (32 - number_str.len()), 0);

        let msg = parse_brew_message(&data).unwrap();
        if let BrewMessage::CallControl(cc) = msg {
            assert_eq!(cc.call_state, CALL_STATE_SHORT_TRANSFER);
            assert_eq!(cc.identifier, uuid);
            if let BrewCallPayload::ShortTransfer { source, destination } = cc.payload {
                assert_eq!(source, 5001);
                assert_eq!(destination, 6001);
            } else {
                panic!("Expected ShortTransfer payload");
            }
        } else {
            panic!("Expected CallControl message");
        }
    }

    #[test]
    fn test_build_parse_sds_frame() {
        let uuid = Uuid::new_v4();
        let payload = vec![0xAA, 0xBB, 0xCC, 0xDD];
        let built = build_sds_frame(&uuid, 32, &payload);

        let msg = parse_brew_message(&built).unwrap();
        if let BrewMessage::Frame(frame) = msg {
            assert_eq!(frame.frame_type, FRAME_TYPE_SDS_TRANSFER);
            assert_eq!(frame.identifier, uuid);
            assert_eq!(frame.length_bits, 32);
            assert_eq!(frame.data, payload);
        } else {
            panic!("Expected Frame message");
        }
    }

    #[test]
    fn test_build_parse_short_transfer() {
        let uuid = Uuid::new_v4();
        let built = build_short_transfer(&uuid, 1001, 2002);

        let msg = parse_brew_message(&built).unwrap();
        if let BrewMessage::CallControl(cc) = msg {
            assert_eq!(cc.call_state, CALL_STATE_SHORT_TRANSFER);
            assert_eq!(cc.identifier, uuid);
            if let BrewCallPayload::ShortTransfer { source, destination } = cc.payload {
                assert_eq!(source, 1001);
                assert_eq!(destination, 2002);
            } else {
                panic!("Expected ShortTransfer payload");
            }
        } else {
            panic!("Expected CallControl message");
        }
    }

    #[test]
    fn test_parse_group_idle() {
        let uuid = Uuid::new_v4();
        let mut data = vec![BREW_CLASS_CALL_CONTROL, CALL_STATE_GROUP_IDLE];
        data.extend_from_slice(uuid.as_bytes());
        data.push(0); // cause = normal

        let msg = parse_brew_message(&data).unwrap();
        if let BrewMessage::CallControl(cc) = msg {
            assert_eq!(cc.call_state, CALL_STATE_GROUP_IDLE);
            if let BrewCallPayload::Cause(cause) = cc.payload {
                assert_eq!(cause, 0);
            } else {
                panic!("Expected Cause payload");
            }
        } else {
            panic!("Expected CallControl message");
        }
    }

    #[test]
    fn test_parse_setup_request() {
        let uuid = Uuid::new_v4();
        let call = BrewCircularCall {
            source: 1001001,
            destination: 2002002,
            number: "600".to_string(),
            priority: 3,
            service: 0,
            mode: 0,
            duplex: 1,
            method: 0,
            communication: 0,
            grant: 1,
            permission: 0,
            timeout: 5,
            ownership: 1,
            queued: 0,
        };
        let data = build_setup_request(&uuid, &call);
        let BrewMessage::CallControl(cc) = parse_brew_message(&data).unwrap() else {
            panic!("Expected CallControl message");
        };
        assert_eq!(cc.call_state, CALL_STATE_SETUP_REQUEST);
        assert_eq!(cc.identifier, uuid);
        let BrewCallPayload::CircularCall(parsed) = cc.payload else {
            panic!("Expected CircularCall payload");
        };
        assert_eq!(parsed.source, call.source);
        assert_eq!(parsed.destination, call.destination);
        assert_eq!(parsed.number, "600");
        assert_eq!(parsed.duplex, 1);
    }

    #[test]
    fn test_parse_connect_confirm() {
        let uuid = Uuid::new_v4();
        let data = build_connect_confirm(&uuid, 1, 0);
        let BrewMessage::CallControl(cc) = parse_brew_message(&data).unwrap() else {
            panic!("Expected CallControl message");
        };
        assert_eq!(cc.call_state, CALL_STATE_CONNECT_CONFIRM);
        let BrewCallPayload::CircularGrant(grant) = cc.payload else {
            panic!("Expected CircularGrant payload");
        };
        assert_eq!(grant.grant, 1);
        assert_eq!(grant.permission, 0);
    }

    #[test]
    fn test_build_parse_sds_report() {
        let uuid = Uuid::new_v4();
        let built = build_sds_report(&uuid, 0);

        assert_eq!(built.len(), 21);
        assert_eq!(built[0], BREW_CLASS_FRAME);
        assert_eq!(built[1], FRAME_TYPE_SDS_REPORT);

        let msg = parse_brew_message(&built).unwrap();
        if let BrewMessage::Frame(frame) = msg {
            assert_eq!(frame.frame_type, FRAME_TYPE_SDS_REPORT);
            assert_eq!(frame.identifier, uuid);
            assert_eq!(frame.length_bits, 8);
            assert_eq!(frame.data, vec![0]);
        } else {
            panic!("Expected Frame message");
        }
    }

    #[test]
    fn test_rewrite_session_relays_call_control_and_frames() {
        let (a, b) = (Uuid::new_v4(), Uuid::new_v4());
        for mut msg in [build_call_alert(&a), build_voice_frame(&a, 8, &[0x55])] {
            assert_eq!(session_of(&msg), Some(a));
            assert!(rewrite_session(&mut msg, &b));
            assert_eq!(session_of(&msg), Some(b));
        }
        let mut sub = build_subscriber_deregister(1234);
        assert_eq!(session_of(&sub), None);
        assert!(!rewrite_session(&mut sub, &b));
    }

    #[test]
    fn test_build_parse_error() {
        let BrewMessage::Error(err) = parse_brew_message(&build_error(BREW_TYPE_RESTRICTED, &[1, 2])).unwrap() else {
            panic!("Expected Error message");
        };
        assert_eq!(err.error_type, BREW_TYPE_RESTRICTED);
        assert_eq!(err.data, vec![1, 2]);
    }
}
