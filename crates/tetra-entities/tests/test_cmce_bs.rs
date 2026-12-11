mod common;

use tetra_config::bluestation_bs::{GroupStore, StackMode};
use tetra_core::tetra_entities::TetraEntity;
use tetra_core::{AieAlg, BitBuffer, SecurityClass, SsiType, TdmaTime, TetraAddress, debug};
use tetra_crypto::components::aie::keys::{Cck, Dck};
use tetra_entities::cmce::components::circuit_mgr::{CircuitMgr, CircuitRequest};
use tetra_netcom::protocols::netcom::convert::ToWire;
use tetra_netcom::protocols::netcom::subscriber_service::GroupRecord;
use tetra_pdus::cmce::enums::disconnect_cause::DisconnectCause;
use tetra_pdus::cmce::enums::party_type_identifier::PartyTypeIdentifier;
use tetra_pdus::cmce::enums::transmission_grant::TransmissionGrant;
use tetra_pdus::cmce::fields::basic_service_information::BasicServiceInformation;
use tetra_pdus::cmce::pdus::d_release::DRelease;
use tetra_pdus::cmce::pdus::d_tx_granted::DTxGranted;
use tetra_pdus::cmce::pdus::u_disconnect::UDisconnect;
use tetra_pdus::cmce::pdus::u_setup::USetup;
use tetra_pdus::cmce::pdus::u_tx_demand::UTxDemand;
use tetra_pdus::llc::enums::llc_pdu_type::LlcPduType;
use tetra_pdus::llc::pdus::{bl_data::BlData, bl_udata::BlUdata};
use tetra_pdus::umac::pdus::mac_resource::MacResource;
use tetra_saps::TxState;
use tetra_saps::control::enums::circuit_mode_type::CircuitModeType;
use tetra_saps::control::enums::communication_type::CommunicationType;
use tetra_saps::control::subscriber::MmSubscriberEvent;
use tetra_saps::lcmc::LcmcMleUnitdataInd;
use tetra_saps::tma::TmaUnitdataInd;
use tetra_saps::tmv::enums::logical_chans::LogicalChannel;
use tetra_saps::{Sap, SapMsg, SapMsgInner};

use crate::common::ComponentTest;

const TEST_GSSI: u32 = 91;
const TEST_ISSI: u32 = 1000001;

#[test]
fn test_private_release_waits_for_both_radios() {
    const CALLED: u32 = TEST_ISSI + 1;
    for (duplex, sender, frame) in [
        (false, TEST_ISSI, 1),
        (false, CALLED, 1),
        (false, TEST_ISSI, 17),
        (false, CALLED, 17),
        (true, TEST_ISSI, 17),
        (true, CALLED, 17),
    ] {
        let mut test = ComponentTest::new(
            StackMode::Bs,
            Some(TdmaTime {
                h: 0,
                m: 1,
                f: frame,
                t: 4,
            }),
        );
        test.populate_entities(
            vec![TetraEntity::Cmce, TetraEntity::Mle, TetraEntity::Llc, TetraEntity::Umac],
            vec![TetraEntity::Lmac, TetraEntity::Brew],
        );
        test.state.with_subscribers(|s| {
            s.register(TEST_ISSI, None, None);
            s.register(CALLED, None, None);
        });
        let mut circuits = CircuitMgr::new(test.state.clone(), None);
        let call_id = circuits
            .allocate_circuit(CircuitRequest {
                caller: TEST_ISSI,
                callee: CALLED,
                comm_type: CommunicationType::P2p,
                state: tetra_config::bluestation_bs::CircuitState::new_tx(),
                is_duplex: duplex,
                second_channel: duplex,
                over_brew: false,
                hook_on_off: true,
                is_local_origin: true,
                is_mobile_terminated: false,
                origin_brew_uuid: None,
                floor: (!duplex).then_some(TEST_ISSI),
                aie: None,
            })
            .unwrap();
        let call = circuits.get_circuit_by_callid(call_id).unwrap();
        let sender_ts = if sender == TEST_ISSI { call.ul_ts() } else { call.callee_ts() };

        let mut sdu = BitBuffer::new_autoexpand(64);
        BlData { has_fcs: false, ns: 0 }.to_bitbuf(&mut sdu);
        sdu.write_bits(2, 3); // MLE CMCE discriminator.
        UDisconnect {
            call_identifier: call_id,
            disconnect_cause: DisconnectCause::UserRequestedDisconnection,
            facility: None,
            proprietary: None,
        }
        .to_bitbuf(&mut sdu)
        .unwrap();
        sdu.seek(0);
        test.submit_message(SapMsg {
            sap: Sap::TmaSap,
            src: TetraEntity::Umac,
            dest: TetraEntity::Llc,
            msg: SapMsgInner::TmaUnitdataInd(TmaUnitdataInd {
                pdu: Some(sdu),
                main_address: TetraAddress::new(sender, SsiType::Issi),
                scrambling_code: 0,
                endpoint_id: u32::from(sender_ts),
                new_endpoint_id: None,
                css_endpoint_id: None,
                aie_encryption: false,
                chan_change_response_req: false,
                chan_change_handle: None,
                chan_info: None,
            }),
        });

        let mut releases = Vec::new();
        for _ in 0..40 {
            test.run_stack(Some(1));
            let allocated = test.state.with_circuits(|c| c.get_circuit_by_callid(call_id).is_some());
            for msg in test.dump_sinks() {
                assert_ne!(msg.dest, TetraEntity::Brew, "local release must not involve the network core");
                let SapMsgInner::TmvUnitdataReq(slot) = msg.msg else { continue };
                let Some(block) = slot.blk1.filter(|b| b.logical_channel == LogicalChannel::Stch) else {
                    continue;
                };
                let mut buf = block.mac_block;
                buf.seek(0);
                let resource = MacResource::from_bitbuf(&mut buf).unwrap();
                if buf.peek_bits(4) != Some(LlcPduType::BlUdata.into_raw()) {
                    continue;
                }
                BlUdata::from_bitbuf(&mut buf).unwrap();
                assert_eq!(buf.read_bits(3), Some(2));
                let release = DRelease::from_bitbuf(&mut buf).unwrap();
                assert_eq!(release.call_identifier, call_id);
                assert_eq!(release.disconnect_cause, DisconnectCause::UserRequestedDisconnection);
                releases.push(resource.addr.unwrap().ssi);
            }
            if !allocated {
                break;
            }
        }
        releases.sort_unstable();
        assert_eq!(releases, vec![TEST_ISSI, CALLED], "duplex={duplex}, sender={sender}, frame={frame}");
        assert!(test.state.with_circuits(|c| c.get_circuit_by_callid(call_id).is_none()));
    }
}

/// Helper: register a subscriber on a GSSI so CMCE accepts calls for that group.
// TODO: MM owns the subscriber store now, so these events no longer register anything. The
// harness has to seed the StackState directly once it carries one.
fn register_subscriber(test: &mut ComponentTest, issi: u32, gssi: u32) {
    let register = SapMsg {
        sap: Sap::Control,
        src: TetraEntity::Mm,
        dest: TetraEntity::Cmce,
        msg: SapMsgInner::MmSubscriberEvent(MmSubscriberEvent::Register { issi }),
    };
    test.submit_message(register);
    test.run_stack(Some(1));

    let affiliate = SapMsg {
        sap: Sap::Control,
        src: TetraEntity::Mm,
        dest: TetraEntity::Cmce,
        msg: SapMsgInner::MmSubscriberEvent(MmSubscriberEvent::Affiliate { issi, groups: vec![gssi] }),
    };
    test.submit_message(affiliate);
    test.run_stack(Some(1));
    test.dump_sinks();
}

/// Helper: build a U-SETUP SAP message for a group call.
fn build_u_setup_msg(calling_issi: u32, dest_gssi: u32) -> SapMsg {
    let u_setup = USetup {
        area_selection: 0,
        hook_method_selection: false,
        simplex_duplex_selection: false,
        basic_service_information: BasicServiceInformation {
            circuit_mode_type: CircuitModeType::TchS,
            etee_encryption_flag: false,
            communication_type: CommunicationType::P2mp,
            slots_per_frame: None,
            speech_service: Some(0),
        },
        request_to_transmit_send_data: false,
        call_priority: 0,
        clir_control: 0,
        called_party_type_identifier: PartyTypeIdentifier::Ssi,
        called_party_ssi: Some(dest_gssi as u64),
        called_party_short_number_address: None,
        called_party_extension: None,
        external_subscriber_number: None,
        facility: None,
        dm_ms_address: None,
        proprietary: None,
    };

    let mut sdu = BitBuffer::new_autoexpand(80);
    u_setup.to_bitbuf(&mut sdu).expect("Failed to serialize USetup");
    sdu.seek(0);

    SapMsg {
        sap: Sap::LcmcSap,
        src: TetraEntity::Mle,
        dest: TetraEntity::Cmce,
        msg: SapMsgInner::LcmcMleUnitdataInd(LcmcMleUnitdataInd {
            aie_encryption: false,
            sdu,
            handle: 1,
            endpoint_id: 1,
            link_id: 1,
            received_tetra_address: TetraAddress::new(calling_issi, SsiType::Issi),
            chan_change_resp_req: false,
            chan_change_handle: None,
        }),
    }
}

/// Extract tx_reporters from D-SETUP messages in the sink output.
/// D-SETUPs are identified as LcmcMleUnitdataReq with a chan_alloc that has a usage field.
fn extract_d_setup_reporters(msgs: &mut Vec<SapMsg>) -> Vec<tetra_saps::TxReporter> {
    let mut reporters = vec![];
    for msg in msgs.iter_mut() {
        if msg.dest == TetraEntity::Mle {
            if let SapMsgInner::LcmcMleUnitdataReq(ref mut prim) = msg.msg {
                if prim.chan_alloc.as_ref().is_some_and(|ca| ca.usage.is_some()) {
                    if let Some(reporter) = prim.tx_reporter.take() {
                        reporters.push(reporter);
                    }
                }
            }
        }
    }
    reporters
}

/// Count D-SETUP messages in sink output without taking reporters.
fn count_d_setups(msgs: &[SapMsg]) -> usize {
    msgs.iter()
        .filter(|msg| {
            msg.dest == TetraEntity::Mle
                && matches!(&msg.msg, SapMsgInner::LcmcMleUnitdataReq(prim)
                    if prim.chan_alloc.as_ref().is_some_and(|ca| ca.usage.is_some()))
        })
        .count()
}

/// Test that late-entry D-SETUP re-sends are throttled when the previous
/// D-SETUP's TxReceipt is still in Pending state (UMAC hasn't transmitted it yet),
/// and that they resume once the receipt reaches a final state.
#[ignore]
#[test]
fn test_dsetup_late_entry_throttle() {
    debug::setup_logging_verbose();

    // Start at timeslot 1 so circuit creation aligns cleanly with tick_start checks
    let dltime = TdmaTime { h: 0, m: 1, f: 1, t: 1 };
    let mut test = ComponentTest::new(StackMode::Bs, Some(dltime));

    let components = vec![TetraEntity::Cmce];
    let sinks = vec![TetraEntity::Mle, TetraEntity::Umac, TetraEntity::Brew];
    test.populate_entities(components, sinks);

    register_subscriber(&mut test, TEST_ISSI, TEST_GSSI);

    // Send U-SETUP to start a group call
    let u_setup_msg = build_u_setup_msg(TEST_ISSI, TEST_GSSI);
    test.submit_message(u_setup_msg);
    test.run_stack(Some(1));

    // Collect initial output — should contain D-SETUP (initial send with no tracked receipt)
    let initial_msgs = test.dump_sinks();
    let initial_setups = count_d_setups(&initial_msgs);
    assert!(initial_setups > 0, "Expected initial D-SETUP after U-SETUP");

    // Run a few more ticks to get through the D_SETUP_REPEATS backup window.
    // The backup send goes through (receipt is None) and creates a tracked receipt.
    test.run_stack(Some(8));
    let mut backup_msgs = test.dump_sinks();
    let backup_reporters = extract_d_setup_reporters(&mut backup_msgs);

    // We should have at least one reporter from the backup send
    assert!(
        !backup_reporters.is_empty(),
        "Expected backup D-SETUP with tx_reporter in initial window"
    );
    let last_reporter = &backup_reporters[backup_reporters.len() - 1];
    assert_eq!(last_reporter.get_state(), TxState::Pending);

    // Run for 2 full late-entry intervals (720 ticks). With the receipt still Pending,
    // ALL late-entry D-SETUPs should be suppressed.
    test.run_stack(Some(720));
    let throttled_msgs = test.dump_sinks();
    let throttled_count = count_d_setups(&throttled_msgs);
    assert_eq!(
        throttled_count, 0,
        "Late-entry D-SETUPs should be suppressed while receipt is Pending"
    );

    // Now mark the previous D-SETUP as transmitted (simulating UMAC sending it over the air)
    last_reporter.mark_transmitted();

    // Run for 2 more late-entry intervals. Now D-SETUPs should go through.
    test.run_stack(Some(720));
    let mut unthrottled_msgs = test.dump_sinks();
    let unthrottled_count = count_d_setups(&unthrottled_msgs);
    assert!(
        unthrottled_count > 0,
        "Late-entry D-SETUPs should resume once receipt reaches final state"
    );

    // Each re-send that went through should have created a fresh reporter
    let new_reporters = extract_d_setup_reporters(&mut unthrottled_msgs);
    assert_eq!(
        new_reporters.len(),
        unthrottled_count,
        "Each re-sent D-SETUP should carry a fresh tx_reporter"
    );
}

/// Helper: register an MS and attach it to a group directly in the shared state, so CMCE sees a
/// local listener for the group.
fn seed_group_member(test: &ComponentTest, issi: u32, gssi: u32) {
    test.state.with_subscribers(|s| {
        s.register(issi, None, None);
        s.group_attach(issi, gssi);
    });
}

/// Helper: build a U-TX DEMAND SAP message from an MS in a call.
fn build_u_tx_demand_msg(issi: u32, call_id: u16) -> SapMsg {
    let pdu = UTxDemand {
        call_identifier: call_id,
        tx_demand_priority: 0,
        encryption_control: false,
        reserved: false,
        facility: None,
        dm_ms_address: None,
        proprietary: None,
    };
    let mut sdu = BitBuffer::new_autoexpand(32);
    pdu.to_bitbuf(&mut sdu).expect("Failed to serialize UTxDemand");
    sdu.seek(0);

    SapMsg {
        sap: Sap::LcmcSap,
        src: TetraEntity::Mle,
        dest: TetraEntity::Cmce,
        msg: SapMsgInner::LcmcMleUnitdataInd(LcmcMleUnitdataInd {
            aie_encryption: false,
            sdu,
            handle: 1,
            endpoint_id: 1,
            link_id: 1,
            received_tetra_address: TetraAddress::new(issi, SsiType::Issi),
            chan_change_resp_req: false,
            chan_change_handle: None,
        }),
    }
}

/// D-TX GRANTED PDUs sent to the given address, in order.
fn d_tx_granted_to(msgs: &[SapMsg], addr: TetraAddress) -> Vec<DTxGranted> {
    msgs.iter()
        .filter_map(|msg| match &msg.msg {
            SapMsgInner::LcmcMleUnitdataReq(prim)
                if msg.dest == TetraEntity::Mle && prim.main_address.ssi == addr.ssi && prim.main_address.ssi_type == addr.ssi_type =>
            {
                let mut sdu = prim.sdu.clone();
                sdu.seek(0);
                DTxGranted::from_bitbuf(&mut sdu).ok()
            }
            _ => None,
        })
        .collect()
}

/// A U-TX DEMAND while another MS holds the floor of a group call must be answered with
/// "transmission not granted" (ETSI EN 300 392-2 14.5.2.2.1 b), without moving the floor.
/// A repeated demand from the current talker is not answered.
#[test]
fn test_group_tx_demand_while_floor_taken_not_granted() {
    const TALKER: u32 = 1000001;
    const OTHER: u32 = 1000002;

    let dltime = TdmaTime { h: 0, m: 1, f: 1, t: 1 };
    let mut test = ComponentTest::new(StackMode::Bs, Some(dltime));
    test.populate_entities(
        vec![TetraEntity::Cmce],
        vec![TetraEntity::Mle, TetraEntity::Umac, TetraEntity::Brew],
    );
    seed_group_member(&test, TALKER, TEST_GSSI);
    seed_group_member(&test, OTHER, TEST_GSSI);

    test.submit_message(build_u_setup_msg(TALKER, TEST_GSSI));
    test.run_stack(Some(1));
    test.dump_sinks();
    let call_id = test
        .state
        .with_circuits(|c| c.get_circuits().values().find(|x| x.callee == TEST_GSSI).map(|x| x.call_id))
        .expect("group call should be set up");

    // Another MS demands the floor while the caller is talking
    test.submit_message(build_u_tx_demand_msg(OTHER, call_id));
    test.run_stack(Some(1));
    let msgs = test.dump_sinks();

    let to_other = d_tx_granted_to(&msgs, TetraAddress::new(OTHER, SsiType::Issi));
    assert_eq!(to_other.len(), 1, "requesting MS needs an explicit response");
    assert_eq!(to_other[0].call_identifier, call_id);
    assert_eq!(to_other[0].transmission_grant, TransmissionGrant::NotGranted.into_raw() as u8);
    assert_eq!(to_other[0].transmitting_party_address_ssi, Some(TALKER as u64));
    assert!(d_tx_granted_to(&msgs, TetraAddress::new(TEST_GSSI, SsiType::Gssi)).is_empty());
    let floor = test.state.with_circuits(|c| c.get_circuits()[&call_id].floor);
    assert_eq!(floor, Some(TALKER), "floor must stay with the talker");

    // A repeated demand from the talker itself is not rejected
    test.submit_message(build_u_tx_demand_msg(TALKER, call_id));
    test.run_stack(Some(1));
    let msgs = test.dump_sinks();
    assert!(d_tx_granted_to(&msgs, TetraAddress::new(TALKER, SsiType::Issi)).is_empty());
}

/// Puts the cell in class 3 with a CCK, and configures TEST_GSSI with `group_alg`.
fn setup_class3_group(test: &ComponentTest, group_alg: Option<AieAlg>) {
    test.state.with_crypto_state(|cs| {
        cs.cck_set_current(Cck {
            cck_id: 1,
            key: [0x22; 10],
        });
        cs.class_switch(SecurityClass::Class3).unwrap();
    });
    test.state.set_groups(GroupStore::from_records(vec![GroupRecord {
        gssi: TEST_GSSI,
        label: "test".to_string(),
        aie_alg: group_alg.to_wire(),
    }]));
}

/// Registers an MS with the given negotiated cipher and attaches it to TEST_GSSI.
fn seed_encrypted_group_member(test: &ComponentTest, issi: u32, cipher: Option<AieAlg>) {
    test.state.with_subscribers(|s| {
        s.register(issi, cipher.map(|_| Dck { issi, key: [0x33; 10] }), cipher);
        s.group_attach(issi, TEST_GSSI);
    });
}

/// Starts a group call from `caller` to TEST_GSSI. Returns the encryption of the call, if one was
/// set up, and the D-RELEASE PDUs sent to the caller.
fn start_group_call(test: &mut ComponentTest, caller: u32) -> (Option<Option<AieAlg>>, Vec<DRelease>) {
    test.submit_message(build_u_setup_msg(caller, TEST_GSSI));
    test.run_stack(Some(1));
    let msgs = test.dump_sinks();
    let releases = msgs
        .iter()
        .filter_map(|msg| match &msg.msg {
            SapMsgInner::LcmcMleUnitdataReq(prim) if msg.dest == TetraEntity::Mle && prim.main_address.ssi == caller => {
                let mut sdu = prim.sdu.clone();
                sdu.seek(0);
                DRelease::from_bitbuf(&mut sdu).ok()
            }
            _ => None,
        })
        .collect();
    let aie = test
        .state
        .with_circuits(|c| c.get_circuits().values().find(|x| x.callee == TEST_GSSI).map(|x| x.aie));
    (aie, releases)
}

fn new_cmce_test() -> ComponentTest {
    let dltime = TdmaTime { h: 0, m: 1, f: 1, t: 1 };
    let mut test = ComponentTest::new(StackMode::Bs, Some(dltime));
    test.populate_entities(
        vec![TetraEntity::Cmce],
        vec![TetraEntity::Mle, TetraEntity::Umac, TetraEntity::Brew],
    );
    test
}

/// A call to a group with a cipher is encrypted with that algorithm (TS 100 392-7 clause 6.5.0).
#[test]
fn test_group_call_encrypted_with_group_cipher() {
    tetra_crypto::require_aie!(Tea2);
    let mut test = new_cmce_test();
    setup_class3_group(&test, Some(AieAlg::Tea2));
    seed_encrypted_group_member(&test, TEST_ISSI, Some(AieAlg::Tea2));

    let (aie, releases) = start_group_call(&mut test, TEST_ISSI);
    assert_eq!(aie, Some(Some(AieAlg::Tea2)), "call should be set up encrypted");
    assert!(releases.is_empty());
}

/// A caller that negotiated another KSG than the group's, or no encryption at all, can't take
/// part in the encrypted call, so its setup is rejected.
#[test]
fn test_group_call_rejected_on_cipher_mismatch() {
    tetra_crypto::require_aie!(Tea2, Tea3);
    for (cipher, cause) in [
        (Some(AieAlg::Tea3), DisconnectCause::RequestedServiceNotAvailable),
        (None, DisconnectCause::CalledPartyRequiresEncryption),
    ] {
        let mut test = new_cmce_test();
        setup_class3_group(&test, Some(AieAlg::Tea2));
        seed_encrypted_group_member(&test, TEST_ISSI, cipher);

        let (aie, releases) = start_group_call(&mut test, TEST_ISSI);
        assert_eq!(aie, None, "no call should be set up for caller cipher {:?}", cipher);
        assert_eq!(releases.len(), 1, "caller should get a D-RELEASE");
        assert_eq!(releases[0].disconnect_cause, cause);
    }
}

/// A group without a cipher, an unknown group, a group with an unimplemented cipher, or a group in
/// a cell without CCK, is called in clear.
#[test]
fn test_group_call_in_clear() {
    // Group without cipher
    let mut test = new_cmce_test();
    setup_class3_group(&test, None);
    seed_encrypted_group_member(&test, TEST_ISSI, Some(AieAlg::Tea2));
    assert_eq!(start_group_call(&mut test, TEST_ISSI).0, Some(None));

    // Group unknown to the group store
    let mut test = new_cmce_test();
    seed_encrypted_group_member(&test, TEST_ISSI, None);
    assert_eq!(start_group_call(&mut test, TEST_ISSI).0, Some(None));

    // Group with a cipher that is not implemented
    let mut test = new_cmce_test();
    setup_class3_group(&test, Some(AieAlg::Tea4));
    seed_encrypted_group_member(&test, TEST_ISSI, Some(AieAlg::Tea2));
    assert_eq!(start_group_call(&mut test, TEST_ISSI).0, Some(None));

    // Group with a cipher, but no CCK in use outside class 3
    let mut test = new_cmce_test();
    setup_class3_group(&test, Some(AieAlg::Tea2));
    test.state.with_crypto_state(|cs| cs.class_switch(SecurityClass::Class1).unwrap());
    seed_encrypted_group_member(&test, TEST_ISSI, None);
    assert_eq!(start_group_call(&mut test, TEST_ISSI).0, Some(None));
}
