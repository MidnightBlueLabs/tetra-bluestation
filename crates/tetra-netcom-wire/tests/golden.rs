//! Encoded samples of the wire format. The `wire.lock` hash covers our type definitions but
//! not bitcode's encoding of them, so this catches a bitcode upgrade that changes the bytes.
//! After recording a new protocol version, regenerate with
//! `NETCOM_GOLDEN_UPDATE=1 cargo test -p tetra-netcom-wire`.

use std::path::PathBuf;

use tetra_netcom_wire::NETCOM_SUBPROTOCOL;
use tetra_netcom_wire::authorization::{NetcomAuthorization, NetcomServiceUsage};
use tetra_netcom_wire::codec::{NetcomMessage, decode, encode};
use tetra_netcom_wire::error::NetErrorType;
use tetra_netcom_wire::node::{NodeCapabilities, NodeType};
use tetra_netcom_wire::request::{NetcomRequest, NetcomRequestType};
use tetra_netcom_wire::response::NetcomResponse;
use tetra_netcom_wire::subscriber_service::{AuthData, CckRecord, GroupRecord, SubscriberRecord};
use tetra_netcom_wire::telemetry::{
    CallInfo, CallKind, CallPhase, EndpointKind, EndpointState, EndpointStatus, InboundSession, MsInfo, SystemState, TelemetryEvent,
    TelemetryEventType,
};
use tetra_netcom_wire::tetra::{AieAlg, TdmaTime};

fn samples() -> Vec<(&'static str, NetcomMessage)> {
    use NetcomMessage::{Request, Response, Telemetry};
    let call = CallInfo {
        call_id: 12,
        kind: CallKind::Individual,
        phase: CallPhase::Alerting { has_alerted: true },
        caller: 1001,
        callee: 1002,
        floor: Some(1001),
        local_origin: true,
        mobile_terminated: false,
        duplex: true,
        hook_on_off: true,
        dl_slots: vec![2, 3],
        ul_slots: vec![2],
        aie: Some(AieAlg::Tea2),
        e2ee: false,
        started_unix_ms: 1_700_000_000_000,
    };
    vec![
        (
            "send_sds",
            Request(NetcomRequest::SendSds {
                handle: 1,
                source_ssi: 2001,
                dest_ssi: 91,
                dest_is_group: true,
                len_bits: 24,
                payload: vec![1, 2, 3],
            }),
        ),
        (
            "verify_ms_response",
            Request(NetcomRequest::AuthVerifyMsResponse {
                handle: 2,
                issi: 4242,
                rs: [0x11; 10],
                rand1: [0x22; 10],
                res1: 0xdead_beef,
                rand2: Some([0x33; 10]),
            }),
        ),
        (
            "telemetry_subscribe",
            Request(NetcomRequest::TelemetrySubscribe {
                handle: 3,
                kinds: vec![TelemetryEventType::MsState, TelemetryEventType::Connectivity],
            }),
        ),
        (
            "capabilities",
            Response(NetcomResponse::Capabilities {
                handle: 4,
                capabilities: NodeCapabilities {
                    node_type: NodeType::BaseStation,
                    version: "0.6.1".into(),
                    boot_id: 0x0123_4567_89ab_cdef,
                    allowed_requests: vec![
                        NetcomRequestType::GetCapabilities,
                        NetcomRequestType::SendSds,
                        NetcomRequestType::CustomRequest,
                    ],
                    allowed_telemetry: vec![TelemetryEventType::CallState, TelemetryEventType::Custom],
                },
            }),
        ),
        (
            "auth_authorize_ms",
            Response(NetcomResponse::AuthAuthorizeMs {
                handle: 5,
                is_authorized: true,
                auth_data: Some(AuthData::KsKspRsTuple {
                    ks: [0xab; 16],
                    ksp: [0xcd; 16],
                    rs: [0xef; 10],
                }),
            }),
        ),
        (
            "error",
            Response(NetcomResponse::Error {
                handle: 6,
                error: NetErrorType::InvalidArgument("gssi".into()),
            }),
        ),
        (
            "connectivity",
            Response(NetcomResponse::Connectivity {
                handle: 7,
                brew: None,
                netcom: vec![EndpointStatus {
                    kind: EndpointKind::Netcom,
                    address: "10.0.0.1:9003".into(),
                    username: Some("bs1".into()),
                    tls: true,
                    usage: vec![NetcomServiceUsage::MsAuthQuery],
                    authorizations: vec![NetcomAuthorization::Telemetry, NetcomAuthorization::CustomRequest],
                    state: EndpointState::ProtocolMismatch,
                    since_unix_ms: 1_700_000_000_000,
                    is_requester: true,
                }],
                inbound: vec![InboundSession {
                    kind: EndpointKind::Brew,
                    username: None,
                    peer: "10.0.0.7:50123".into(),
                    since_unix_ms: 1_700_000_000_001,
                }],
            }),
        ),
        (
            "ccks",
            Response(NetcomResponse::Ccks {
                handle: 8,
                ccks: vec![CckRecord {
                    cck_id: 3,
                    key: [0x44; 10],
                    valid_from: Some(TdmaTime { t: 2, f: 5, m: 40, h: 7 }),
                }],
            }),
        ),
        (
            "group_store",
            Response(NetcomResponse::GroupStore {
                handle: 9,
                groups: vec![GroupRecord {
                    gssi: 870000,
                    label: "Ops".into(),
                    aie_alg: Some(AieAlg::Tea3),
                }],
            }),
        ),
        (
            "subscribers",
            Response(NetcomResponse::Subscribers {
                handle: 10,
                subscribers: vec![SubscriberRecord {
                    issi: 30,
                    groups: vec![(100, 199), (500, 500)],
                }],
            }),
        ),
        (
            "call_states",
            Response(NetcomResponse::CallStates {
                handle: 11,
                calls: vec![call.clone()],
            }),
        ),
        ("call_updated", Telemetry(TelemetryEvent::CallUpdated { call })),
        (
            "custom_request",
            Request(NetcomRequest::CustomRequest {
                handle: 12,
                kind: "acme.page/1".into(),
                raw_data: r#"{"issi":1001,"text":"hello"}"#.into(),
            }),
        ),
        (
            "custom_response",
            Response(NetcomResponse::CustomResponse {
                handle: 12,
                kind: "acme.page/1".into(),
                raw_data: r#"{"issi":1001,"delivered":true}"#.into(),
            }),
        ),
        (
            "custom_telemetry",
            Telemetry(TelemetryEvent::Custom {
                kind: "acme.page/1".into(),
                raw_data: r#"{"issi":1001,"delivered":true}"#.into(),
            }),
        ),
        (
            "ms_registration",
            Telemetry(TelemetryEvent::MsRegistration {
                ms: MsInfo {
                    issi: 4242,
                    authenticated: true,
                    cipher: None,
                    attached_groups: vec![100, 200],
                    registered_unix_ms: 1_700_000_000_000,
                },
            }),
        ),
        (
            "system_state",
            Telemetry(TelemetryEvent::SystemState(SystemState {
                ts_unix_ms: 1,
                tdma_time: None,
                interval_ms: 5000,
                uptime_s: 10,
                proc_cpu_pct: 12.5,
                sys_cpu_pct: 3.0,
                load_avg: [0.5, 0.25, 0.125],
                proc_rss_bytes: 1 << 20,
                mem_total_bytes: 1 << 30,
                mem_available_bytes: 1 << 29,
            })),
        ),
    ]
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn render() -> String {
    let mut out = format!("# {NETCOM_SUBPROTOCOL}\n");
    for (name, msg) in samples() {
        out.push_str(&format!("{name} {}\n", hex(&encode(&msg))));
    }
    out
}

#[test]
fn test_encoding_matches_golden_samples() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden.txt");
    let expected = render();
    if std::env::var_os("NETCOM_GOLDEN_UPDATE").is_some() {
        std::fs::write(&path, &expected).unwrap();
    }
    let golden = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        golden == expected,
        "Netcom encoding differs from {}: bitcode changed its encoding, or the protocol version changed. \
         Bitcode changes need a new protocol version in wire.lock; then regenerate with \
         NETCOM_GOLDEN_UPDATE=1 cargo test -p tetra-netcom-wire",
        path.display()
    );

    // Every sample also decodes back to the same bytes
    for line in golden.lines().skip(1) {
        let (name, bytes) = line.split_once(' ').unwrap();
        let bytes = unhex(bytes);
        let msg = decode(&bytes).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(encode(&msg), bytes, "{name}");
    }
}
