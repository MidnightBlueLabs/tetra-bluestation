mod common;

use tetra_config::bluestation_bs::{CircuitState, CircuitStreamDest, CircuitStreamSrc, StackMode, TetraCircuit};
use tetra_core::tetra_entities::TetraEntity;
use tetra_core::{AieAlg, BitBuffer, SsiType, TdmaTime, TetraAddress, debug};
use tetra_crypto::components::aie::keys::Dck;
use tetra_saps::control::enums::communication_type::CommunicationType;
use tetra_saps::tla::TlaTlDataIndBl;
use tetra_saps::{EndpointId, Sap, SapMsg, SapMsgInner};

use crate::common::ComponentTest;

const ISSI: u32 = 1234;
const OTHER_ISSI: u32 = 5678;
const GSSI: u32 = 870000;
/// Timeslot of the group call set up by `put_group_call`
const CALL_TS: EndpointId = 2;
/// Main control channel
const MCCH: EndpointId = 1;

/// MLE protocol discriminator followed by the PDU type. Admission only looks at the PDU type.
const U_LOCATION_UPDATE_DEMAND: &str = concat!("001", "0010"); // MM
const U_ATTACH_DETACH_GROUP_IDENTITY: &str = concat!("001", "0111"); // MM
const U_SETUP: &str = concat!("010", "00111"); // CMCE
const U_SDS_DATA: &str = concat!("010", "01111"); // CMCE
const U_TX_CEASED: &str = concat!("010", "01001"); // CMCE
const U_TX_DEMAND: &str = concat!("010", "01010"); // CMCE
const SNDCP_PDU: &str = concat!("100", "0000"); // SNDCP

fn setup() -> ComponentTest {
    debug::setup_logging_verbose();
    let mut test = ComponentTest::new(StackMode::Bs, Some(TdmaTime::default()));
    test.populate_entities(vec![TetraEntity::Mle], vec![TetraEntity::Mm, TetraEntity::Cmce, TetraEntity::Sndcp]);
    test
}

fn register_with_aie(test: &ComponentTest, issi: u32) {
    test.state
        .with_subscribers(|s| s.register(issi, Some(Dck { issi, key: [0x33; 10] }), Some(AieAlg::Tea2)));
}

/// Group call to GSSI on CALL_TS, with ISSI holding the floor
fn put_group_call(test: &ComponentTest, aie: Option<AieAlg>) {
    test.state.with_circuits(|c| {
        c.put_circuit(TetraCircuit {
            call_id: 1,
            state: CircuitState::new_tx(),
            setup_retrans: Default::default(),
            has_alerted: false,
            hangtime_at_release: false,
            dl1_source: CircuitStreamDest::Local(Some(CALL_TS as u8)),
            ul1_source: CircuitStreamSrc::Local(Some(CALL_TS as u8)),
            usage_id: 4,
            dl2_source: None,
            ul2_source: None,
            usage2_id: None,
            is_duplex: false,
            hook_on_off: false,
            comm_type: CommunicationType::P2mp,
            floor: Some(ISSI),
            caller: ISSI,
            callee: GSSI,
            is_local_origin: true,
            is_mobile_terminated: false,
            brew_origin_uuid: None,
            is_etee_encrypted: false,
            aie,
            t_start: TdmaTime::default(),
        })
    });
}

/// Delivers an uplink PDU to MLE and returns what MLE passed on.
fn receive(test: &mut ComponentTest, issi: u32, pdu: &str, encrypted: bool, ts: EndpointId) -> Vec<SapMsg> {
    test.submit_message(SapMsg {
        sap: Sap::TlaSap,
        src: TetraEntity::Llc,
        dest: TetraEntity::Mle,
        msg: SapMsgInner::TlaTlDataIndBl(TlaTlDataIndBl {
            main_address: TetraAddress::new(issi, SsiType::Issi),
            link_id: 0,
            endpoint_id: ts,
            new_endpoint_id: None,
            css_endpoint_id: None,
            tl_sdu: Some(BitBuffer::from_bitstr(&(pdu.to_string() + "0000000000"))),
            scrambling_code: 0,
            fcs_flag: false,
            aie_encryption: encrypted,
            chan_change_resp_req: false,
            chan_change_handle: None,
            chan_info: None,
            req_handle: 0,
        }),
    });
    test.deliver_all_messages();
    test.dump_sinks()
}

/// Destination and primitive of each message, for compact assertions
fn summary(msgs: &[SapMsg]) -> Vec<(TetraEntity, &'static str)> {
    msgs.iter()
        .map(|m| {
            let kind = match &m.msg {
                SapMsgInner::LmmMleUnitdataInd(_) => "LmmMleUnitdataInd",
                SapMsgInner::LmmMleUnregisteredInd(_) => "LmmMleUnregisteredInd",
                SapMsgInner::LcmcMleUnitdataInd(_) => "LcmcMleUnitdataInd",
                SapMsgInner::LtpdMleUnitdataInd(_) => "LtpdMleUnitdataInd",
                other => panic!("unexpected {:?}", other),
            };
            (m.dest, kind)
        })
        .collect()
}

#[test]
fn test_unregistered_ms_may_only_register() {
    let mut test = setup();

    let msgs = receive(&mut test, ISSI, U_LOCATION_UPDATE_DEMAND, false, MCCH);
    assert_eq!(summary(&msgs), vec![(TetraEntity::Mm, "LmmMleUnitdataInd")]);

    // Everything else is dropped, and MM is told so it can ask the MS to register
    for pdu in [U_ATTACH_DETACH_GROUP_IDENTITY, U_SDS_DATA, U_TX_CEASED, SNDCP_PDU] {
        let msgs = receive(&mut test, ISSI, pdu, false, MCCH);
        assert_eq!(summary(&msgs), vec![(TetraEntity::Mm, "LmmMleUnregisteredInd")], "{}", pdu);
    }
}

#[test]
fn test_registered_ms_reaches_all_entities() {
    let mut test = setup();
    test.state.with_subscribers(|s| s.register(ISSI, None, None));

    let msgs = receive(&mut test, ISSI, U_ATTACH_DETACH_GROUP_IDENTITY, false, MCCH);
    assert_eq!(summary(&msgs), vec![(TetraEntity::Mm, "LmmMleUnitdataInd")]);
    let msgs = receive(&mut test, ISSI, U_SDS_DATA, false, MCCH);
    assert_eq!(summary(&msgs), vec![(TetraEntity::Cmce, "LcmcMleUnitdataInd")]);
    let msgs = receive(&mut test, ISSI, SNDCP_PDU, false, MCCH);
    assert_eq!(summary(&msgs), vec![(TetraEntity::Sndcp, "LtpdMleUnitdataInd")]);
}

#[test]
fn test_ms_with_aie_context_must_encrypt() {
    let mut test = setup();
    register_with_aie(&test, ISSI);

    // Clear signalling is dropped silently (TS 100 392-7 clause 6.7.1.4)
    assert!(receive(&mut test, ISSI, U_SDS_DATA, false, MCCH).is_empty());
    assert!(receive(&mut test, ISSI, U_ATTACH_DETACH_GROUP_IDENTITY, false, MCCH).is_empty());

    let msgs = receive(&mut test, ISSI, U_SDS_DATA, true, MCCH);
    assert_eq!(summary(&msgs), vec![(TetraEntity::Cmce, "LcmcMleUnitdataInd")]);
    let SapMsgInner::LcmcMleUnitdataInd(prim) = &msgs[0].msg else {
        unreachable!()
    };
    assert!(prim.aie_encryption);

    // Re-registration may fall back to clear
    let msgs = receive(&mut test, ISSI, U_LOCATION_UPDATE_DEMAND, false, MCCH);
    assert_eq!(summary(&msgs), vec![(TetraEntity::Mm, "LmmMleUnitdataInd")]);
}

#[test]
fn test_clear_call_signalling_from_parties_on_its_channel() {
    // Signalling related to a clear call is sent in clear on its assigned channel, also by an MS
    // that encrypts its other signalling (TS 100 392-7 clause 6.7.1.3)
    let mut test = setup();
    register_with_aie(&test, ISSI);
    register_with_aie(&test, OTHER_ISSI);
    put_group_call(&test, None);

    let msgs = receive(&mut test, ISSI, U_TX_CEASED, false, CALL_TS);
    assert_eq!(summary(&msgs), vec![(TetraEntity::Cmce, "LcmcMleUnitdataInd")]);

    // Not elsewhere, and not for PDUs that are not related to the call
    assert!(receive(&mut test, ISSI, U_TX_CEASED, false, MCCH).is_empty());
    assert!(receive(&mut test, ISSI, U_TX_CEASED, false, 3).is_empty());
    assert!(receive(&mut test, ISSI, U_SETUP, false, CALL_TS).is_empty());
    assert!(receive(&mut test, ISSI, U_SDS_DATA, false, CALL_TS).is_empty());

    // Only from parties of the call: here, members attached to the group
    assert!(receive(&mut test, OTHER_ISSI, U_TX_DEMAND, false, CALL_TS).is_empty());
    test.state.with_subscribers(|s| s.group_attach(OTHER_ISSI, GSSI));
    let msgs = receive(&mut test, OTHER_ISSI, U_TX_DEMAND, false, CALL_TS);
    assert_eq!(summary(&msgs), vec![(TetraEntity::Cmce, "LcmcMleUnitdataInd")]);
}

#[test]
fn test_encrypted_call_signalling_must_be_encrypted() {
    let mut test = setup();
    register_with_aie(&test, ISSI);
    put_group_call(&test, Some(AieAlg::Tea2));

    assert!(receive(&mut test, ISSI, U_TX_CEASED, false, CALL_TS).is_empty());
    let msgs = receive(&mut test, ISSI, U_TX_CEASED, true, CALL_TS);
    assert_eq!(summary(&msgs), vec![(TetraEntity::Cmce, "LcmcMleUnitdataInd")]);
}
