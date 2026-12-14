mod common;

use tetra_config::bluestation_bs::{StackMode, StackState};
use tetra_core::tetra_entities::TetraEntity;
use tetra_core::{AieAlg, BitBuffer, SecurityClass, SsiType, TdmaTime, TetraAddress, debug};
use tetra_crypto::components::aie::keys::{Cck, Dck};
use tetra_entities::cmce::components::circuit_mgr::{CircuitMgr, CircuitRequest};
use tetra_netcom::protocols::netcom::convert::ToWire;
use tetra_pdus::cmce::enums::disconnect_cause::DisconnectCause;
use tetra_pdus::cmce::enums::party_type_identifier::PartyTypeIdentifier;
use tetra_pdus::cmce::enums::transmission_grant::TransmissionGrant;
use tetra_pdus::cmce::fields::basic_service_information::BasicServiceInformation;
use tetra_pdus::cmce::fields::dtmf::{Dtmf, DtmfField, MAX_DTMF_DIGITS};
use tetra_pdus::cmce::pdus::d_release::DRelease;
use tetra_pdus::cmce::pdus::d_setup::DSetup;
use tetra_pdus::cmce::pdus::d_tx_granted::DTxGranted;
use tetra_pdus::cmce::pdus::u_disconnect::UDisconnect;
use tetra_pdus::cmce::pdus::u_setup::USetup;
use tetra_pdus::cmce::pdus::u_tx_demand::UTxDemand;
use tetra_pdus::cmce::pdus::{d_info::DInfo, u_info::UInfo};
use tetra_pdus::llc::enums::llc_pdu_type::LlcPduType;
use tetra_pdus::llc::pdus::{bl_data::BlData, bl_udata::BlUdata};
use tetra_pdus::umac::pdus::mac_resource::MacResource;
use tetra_saps::TxState;
use tetra_saps::control::call_signal::{BrewEvent, CmceEvent};
use tetra_saps::control::enums::circuit_mode_type::CircuitModeType;
use tetra_saps::control::enums::communication_type::CommunicationType;
use tetra_saps::control::subscriber::MmSubscriberEvent;
use tetra_saps::lcmc::{LcmcMleUnitdataInd, LcmcMleUnitdataReq};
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
                etee: false,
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
    build_u_setup_msg_etee(calling_issi, dest_gssi, false)
}

/// A U-SETUP to a group, end-to-end encrypted if `etee`
fn build_u_setup_msg_etee(calling_issi: u32, dest_gssi: u32, etee: bool) -> SapMsg {
    let u_setup = USetup {
        area_selection: 0,
        hook_method_selection: false,
        simplex_duplex_selection: false,
        basic_service_information: BasicServiceInformation {
            circuit_mode_type: CircuitModeType::TchS,
            etee_encryption_flag: etee,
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
    provision_group(&test.state, TEST_GSSI, group_alg);
}

/// Gives the stack the provisioning of the subscriber service, with a talkgroup profile for
/// `gssi` requiring `alg`, an unknown-MS profile for every group, and every ISSI admitted
fn provision_group(state: &StackState, gssi: u32, alg: Option<AieAlg>) {
    provision_group_etee(state, gssi, alg, false);
}

/// As [`provision_group`], with the group end-to-end encrypted if `etee`
fn provision_group_etee(state: &StackState, gssi: u32, alg: Option<AieAlg>, etee: bool) {
    use tetra_netcom::protocols::netcom::subscriber_provisioning::{
        MsProfile, SubscriberProvisioning, SubscriberProvisioningChange, SubscriberProvisioningVersion, TgEncryption, TgProfile,
    };
    let mut p = SubscriberProvisioning::new(SubscriberProvisioningVersion {
        generation: 1,
        revision: 0,
    });
    let profile = TgProfile {
        gssi,
        label: "test".to_string(),
        encryption: alg.map(|alg| TgEncryption {
            alg: alg.to_wire(),
            gck_n: None,
        }),
        etee,
        enabled: true,
    };
    let everything = MsProfile {
        id: 1,
        label: "All".to_string(),
        groups: vec![(0, tetra_core::ssiset::MAX_SSI)],
    };
    for change in [
        SubscriberProvisioningChange::PutTgProfile(profile),
        SubscriberProvisioningChange::PutMsProfile(everything),
        SubscriberProvisioningChange::SetUnknownMsProfile { id: Some(1) },
    ] {
        p.apply(change).unwrap();
    }
    state.with_subscriber_provisioning_mut(|s| s.replace(p));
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

/// A group without a cipher is called in clear, as is any group without a subscriber service.
#[test]
fn test_group_call_in_clear() {
    // Group without cipher
    let mut test = new_cmce_test();
    setup_class3_group(&test, None);
    seed_encrypted_group_member(&test, TEST_ISSI, Some(AieAlg::Tea2));
    assert_eq!(start_group_call(&mut test, TEST_ISSI).0, Some(None));

    // No subscriber service: every group is clear
    let mut test = new_cmce_test();
    seed_encrypted_group_member(&test, TEST_ISSI, None);
    assert_eq!(start_group_call(&mut test, TEST_ISSI).0, Some(None));
}

/// A group whose cipher the cell can't provide, because it is not implemented or the cell is not
/// in class 3, is never called in clear: the setup is rejected.
#[test]
fn test_group_call_rejected_when_the_cell_lacks_the_cipher() {
    // Group with a cipher that is not implemented
    let mut test = new_cmce_test();
    setup_class3_group(&test, Some(AieAlg::Tea4));
    seed_encrypted_group_member(&test, TEST_ISSI, Some(AieAlg::Tea2));
    let (aie, releases) = start_group_call(&mut test, TEST_ISSI);
    assert_eq!(aie, None);
    assert_eq!(releases[0].disconnect_cause, DisconnectCause::RequestedServiceNotAvailable);

    // Group with a cipher in a class 1 cell
    let mut test = new_cmce_test();
    setup_class3_group(&test, Some(AieAlg::Tea2));
    test.state.with_crypto_state(|cs| cs.class_switch(SecurityClass::Class1).unwrap());
    seed_encrypted_group_member(&test, TEST_ISSI, None);
    let (aie, releases) = start_group_call(&mut test, TEST_ISSI);
    assert_eq!(aie, None);
    assert_eq!(releases[0].disconnect_cause, DisconnectCause::CalledPartyRequiresEncryption);
}

/// A caller may only call groups the subscriber provisioning allows it.
#[test]
fn test_group_call_rejected_for_a_group_the_caller_may_not_use() {
    let mut test = new_cmce_test();
    provision_group(&test.state, TEST_GSSI + 1, None);
    seed_encrypted_group_member(&test, TEST_ISSI, None);
    let (aie, releases) = start_group_call(&mut test, TEST_ISSI);
    assert_eq!(aie, None, "TEST_GSSI has no talkgroup profile");
    assert_eq!(releases[0].disconnect_cause, DisconnectCause::NotAllowedTrafficCase);
}

/// A caller that is not attached to the group, for instance because its attachment was rejected,
/// still gets an answer to its setup (EN 300 392-2 clause 14.5.2.1.2), so it doesn't wait for T303.
#[test]
fn test_group_call_without_listeners_is_rejected() {
    for (provisioned_gssi, cause) in [
        (TEST_GSSI + 1, DisconnectCause::NotAllowedTrafficCase),
        (TEST_GSSI, DisconnectCause::CalledPartyNotReachable),
    ] {
        let mut test = new_cmce_test();
        provision_group(&test.state, provisioned_gssi, None);
        test.state.with_subscribers(|s| s.register(TEST_ISSI, None, None));
        let (aie, releases) = start_group_call(&mut test, TEST_ISSI);
        assert_eq!(aie, None);
        assert_eq!(releases.len(), 1, "caller should get a D-RELEASE");
        assert_eq!(releases[0].disconnect_cause, cause);
    }
}

/// Starts an end-to-end encrypted (`etee`) or clear group call from TEST_ISSI to TEST_GSSI.
/// Returns whether a call was set up and, if so, whether it and its group D-SETUP are end-to-end
/// encrypted, and the D-RELEASE PDUs sent to the caller.
fn start_etee_group_call(test: &mut ComponentTest, etee: bool) -> (Option<(bool, bool)>, Vec<DRelease>) {
    seed_encrypted_group_member(test, TEST_ISSI, None);
    test.submit_message(build_u_setup_msg_etee(TEST_ISSI, TEST_GSSI, etee));
    test.run_stack(Some(1));
    let msgs = test.dump_sinks();
    let pdus = |ssi: u32| -> Vec<BitBuffer> {
        msgs.iter()
            .filter_map(|msg| match &msg.msg {
                SapMsgInner::LcmcMleUnitdataReq(prim) if msg.dest == TetraEntity::Mle && prim.main_address.ssi == ssi => {
                    let mut sdu = prim.sdu.clone();
                    sdu.seek(0);
                    Some(sdu)
                }
                _ => None,
            })
            .collect()
    };
    let releases = pdus(TEST_ISSI)
        .iter_mut()
        .filter_map(|sdu| DRelease::from_bitbuf(sdu).ok())
        .collect();
    let d_setup = pdus(TEST_GSSI).iter_mut().find_map(|sdu| DSetup::from_bitbuf(sdu).ok());
    let call = test.state.with_circuits(|c| {
        c.get_circuits()
            .values()
            .find(|x| x.callee == TEST_GSSI)
            .map(|x| x.is_etee_encrypted)
    });
    let call = call.map(|circuit_etee| {
        let setup_etee = d_setup.expect("group D-SETUP").basic_service_information.etee_encryption_flag;
        (circuit_etee, setup_etee)
    });
    (call, releases)
}

/// A group configured for end-to-end encryption takes only end-to-end encrypted calls, signalled
/// as such in the group D-SETUP; any other group takes only clear ones.
#[test]
fn test_group_call_end_to_end_encryption_follows_the_group() {
    for (group_etee, call_etee, expected) in [
        (true, true, Ok(())),
        (false, false, Ok(())),
        (true, false, Err(DisconnectCause::CalledPartyRequiresEncryption)),
        (false, true, Err(DisconnectCause::CalledPartyDoesNotSupportEncryption)),
    ] {
        let mut test = new_cmce_test();
        provision_group_etee(&test.state, TEST_GSSI, None, group_etee);
        let (call, releases) = start_etee_group_call(&mut test, call_etee);
        match expected {
            Ok(()) => {
                assert_eq!(call, Some((call_etee, call_etee)), "group etee {group_etee}, call etee {call_etee}");
                assert!(releases.is_empty());
            }
            Err(cause) => {
                assert_eq!(call, None, "group etee {group_etee}, call etee {call_etee}");
                assert_eq!(releases.len(), 1);
                assert_eq!(releases[0].disconnect_cause, cause);
            }
        }
    }

    // Without a subscriber service, the caller decides
    for etee in [false, true] {
        let mut test = new_cmce_test();
        assert_eq!(start_etee_group_call(&mut test, etee).0, Some((etee, etee)));
    }
}

/// A group call from the network to a group configured for end-to-end encryption is signalled
/// as end-to-end encrypted in its D-SETUP.
#[test]
fn test_network_group_call_signals_end_to_end_encryption() {
    use tetra_config::bluestation_bs::{CfgBrew, NetworkCallRequest};
    use tetra_saps::control::call_signal::BrewEvent;

    for etee in [false, true] {
        let mut config = ComponentTest::get_default_test_config(StackMode::Bs);
        config.brew = Some(CfgBrew {
            host: "127.0.0.1".to_string(),
            port: 1,
            tls: false,
            ca_cert: None,
            username: None,
            password: None,
            use_digest_auth: false,
            reconnect_delay: std::time::Duration::from_secs(15),
            jitter_initial_latency_frames: 0,
            feature_sds_enabled: true,
            whitelisted_ssis: None,
        });
        let mut test = ComponentTest::from_config(config, Some(TdmaTime { h: 0, m: 1, f: 1, t: 1 }));
        test.populate_entities(
            vec![TetraEntity::Cmce],
            vec![TetraEntity::Mle, TetraEntity::Umac, TetraEntity::Brew],
        );
        provision_group_etee(&test.state, TEST_GSSI, None, etee);
        seed_encrypted_group_member(&test, TEST_ISSI, None);

        let brew_uuid = uuid::Uuid::new_v4();
        let request = NetworkCallRequest {
            source: 2000001,
            destination: TEST_GSSI,
            ..Default::default()
        };
        test.state.with_circuits(|c| c.put_network_request(brew_uuid, request));
        test.submit_message(SapMsg {
            sap: Sap::Control,
            src: TetraEntity::Brew,
            dest: TetraEntity::Cmce,
            msg: SapMsgInner::BrewCallEvent(BrewEvent::TxStart { brew_uuid }),
        });
        test.run_stack(Some(1));

        let d_setup = test
            .dump_sinks()
            .iter()
            .find_map(|msg| match &msg.msg {
                SapMsgInner::LcmcMleUnitdataReq(prim) if prim.main_address.ssi == TEST_GSSI => {
                    let mut sdu = prim.sdu.clone();
                    sdu.seek(0);
                    DSetup::from_bitbuf(&mut sdu).ok()
                }
                _ => None,
            })
            .expect("group D-SETUP");
        assert_eq!(d_setup.basic_service_information.etee_encryption_flag, etee);
        let circuit_etee = test.state.with_circuits(|c| {
            c.get_circuits()
                .values()
                .find(|x| x.callee == TEST_GSSI)
                .map(|x| x.is_etee_encrypted)
        });
        assert_eq!(circuit_etee, Some(etee));
    }
}

#[test]
fn dtmf_llc_retry_is_cancelled_before_the_traffic_slot_is_reused() {
    use tetra_pdus::llc::pdus::bl_data::BlData;
    use tetra_pdus::umac::pdus::mac_resource::MacResource;
    use tetra_saps::tmv::enums::logical_chans::LogicalChannel;

    fn transmitted_info_ids(messages: Vec<SapMsg>) -> Vec<u16> {
        messages
            .into_iter()
            .filter_map(|message| {
                let SapMsgInner::TmvUnitdataReq(slot) = message.msg else {
                    return None;
                };
                let mut bits = slot.blk1.filter(|block| block.logical_channel == LogicalChannel::Stch)?.mac_block;
                bits.seek(0);
                MacResource::from_bitbuf(&mut bits).ok()?;
                BlData::from_bitbuf(&mut bits).ok()?;
                if bits.read_bits(3) != Some(2) {
                    return None;
                }
                DInfo::from_bitbuf(&mut bits).ok().map(|info| info.call_identifier)
            })
            .collect()
    }

    let mut test = ComponentTest::new(StackMode::Bs, None);
    test.populate_entities(
        vec![TetraEntity::Cmce, TetraEntity::Mle, TetraEntity::Llc, TetraEntity::Umac],
        vec![TetraEntity::Lmac, TetraEntity::Brew],
    );
    test.state.with_subscribers(|s| {
        s.register(TEST_ISSI, None, None);
        s.register(CALLED, None, None);
    });
    let request = || CircuitRequest {
        caller: TEST_ISSI,
        callee: CALLED,
        comm_type: CommunicationType::P2p,
        state: tetra_config::bluestation_bs::CircuitState::new_tx(),
        is_duplex: true,
        second_channel: true,
        over_brew: false,
        hook_on_off: true,
        is_local_origin: true,
        is_mobile_terminated: false,
        origin_brew_uuid: None,
        floor: None,
        aie: None,
        etee: false,
    };
    let mut circuits = CircuitMgr::new(test.state.clone(), None);
    let old_call = circuits.allocate_circuit(request()).unwrap();
    uplink_info(&mut test, TEST_ISSI, old_call, Dtmf::Start(b"1".to_vec()));
    test.run_stack(Some(4));
    assert_eq!(transmitted_info_ids(test.dump_sinks()), vec![old_call]);

    // Do not ACK the D-INFO. Release finishes before LLC's retransmission timer.
    test.submit_message(SapMsg {
        sap: Sap::Control,
        src: TetraEntity::Brew,
        dest: TetraEntity::Cmce,
        msg: SapMsgInner::BrewCallEvent(BrewEvent::Release {
            call_id: old_call,
            cause: DisconnectCause::UserRequestedDisconnection.into_raw() as u8,
        }),
    });
    test.run_stack(Some(10));
    test.dump_sinks();
    assert!(circuits.get_circuit_by_callid(old_call).is_none());
    let new_call = circuits.allocate_circuit(request()).unwrap();
    assert_ne!(old_call, new_call);
    test.run_stack(Some(80));
    assert!(
        transmitted_info_ids(test.dump_sinks()).is_empty(),
        "released D-INFO retried into the replacement call"
    );

    uplink_info(&mut test, TEST_ISSI, new_call, Dtmf::Start(b"2".to_vec()));
    test.run_stack(Some(8));
    assert_eq!(transmitted_info_ids(test.dump_sinks()), vec![new_call]);
}

#[test]
fn transparent_network_dtmf_preserves_held_keys_delimiters_and_failure_results() {
    fn incoming(test: &mut ComponentTest, call_id: u16, signal: Dtmf) -> Vec<SapMsg> {
        test.submit_message(SapMsg {
            sap: Sap::Control,
            src: TetraEntity::Brew,
            dest: TetraEntity::Cmce,
            msg: SapMsgInner::BrewCallEvent(BrewEvent::DtmfSignalling { call_id, signal }),
        });
        test.deliver_all_messages();
        test.dump_sinks()
    }
    for terminated in [false, true] {
        let (mut test, call_id) = dtmf_call(true, true, terminated);
        let local = if terminated { CALLED } else { TEST_ISSI };
        assert!(incoming(&mut test, call_id, Dtmf::NotSupported).is_empty());
        let start = Dtmf::Start(b"55#".to_vec());
        let output = downlink_dtmf(incoming(&mut test, call_id, start.clone()));
        assert_eq!(output.len(), 1);
        assert_eq!(output[0].0.main_address.ssi, local);
        assert_eq!(output[0].1, start);
        assert!(incoming(&mut test, call_id, start.clone()).is_empty());
        test.run_stack(Some(100));
        assert!(
            downlink_dtmf(test.dump_sinks()).is_empty(),
            "transparent start must not acquire a synthetic end"
        );
        assert_eq!(downlink_dtmf(incoming(&mut test, call_id, Dtmf::End))[0].1, Dtmf::End);
        assert!(incoming(&mut test, call_id, Dtmf::End).is_empty());

        let result = uplink_info(&mut test, local, call_id, Dtmf::NotSubscribed);
        assert!(matches!(
            result.as_slice(),
            [SapMsg {
                msg: SapMsgInner::CmceCallEvent(CmceEvent::DtmfSignalling {
                    signal: Dtmf::NotSubscribed,
                    ..
                }),
                ..
            }]
        ));
        uplink_info(&mut test, local, call_id, Dtmf::Start(b"1".to_vec()));
        let result = downlink_dtmf(incoming(&mut test, call_id, Dtmf::NotSupported));
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].0.main_address.ssi, local);
        assert_eq!(result[0].1, Dtmf::NotSupported);
    }
}

const CALLED: u32 = TEST_ISSI + 1;

fn dtmf_call(duplex: bool, over_brew: bool, terminated: bool) -> (ComponentTest, u16) {
    let test = new_cmce_test();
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
            second_channel: duplex && !over_brew,
            over_brew,
            hook_on_off: true,
            is_local_origin: !terminated,
            is_mobile_terminated: terminated,
            origin_brew_uuid: over_brew.then(uuid::Uuid::new_v4),
            floor: None,
            aie: None,
            etee: false,
        })
        .unwrap();
    (test, call_id)
}

fn uplink_info(test: &mut ComponentTest, sender: u32, call_id: u16, dtmf: Dtmf) -> Vec<SapMsg> {
    let mut sdu = BitBuffer::new_autoexpand(128);
    UInfo {
        call_identifier: call_id,
        poll_response: false,
        modify: None,
        dtmf: Some(dtmf.to_field().unwrap()),
        facility: None,
        proprietary: None,
    }
    .to_bitbuf(&mut sdu)
    .unwrap();
    uplink_cmce(test, sender, sdu)
}

fn uplink_cmce(test: &mut ComponentTest, sender: u32, mut sdu: BitBuffer) -> Vec<SapMsg> {
    sdu.seek(0);
    test.submit_message(SapMsg {
        sap: Sap::LcmcSap,
        src: TetraEntity::Mle,
        dest: TetraEntity::Cmce,
        msg: SapMsgInner::LcmcMleUnitdataInd(LcmcMleUnitdataInd {
            aie_encryption: false,
            sdu,
            handle: 1,
            endpoint_id: 1,
            link_id: 0,
            received_tetra_address: TetraAddress::new(sender, SsiType::Issi),
            chan_change_resp_req: false,
            chan_change_handle: None,
        }),
    });
    test.deliver_all_messages();
    test.dump_sinks()
}

fn downlink_dtmf(messages: Vec<SapMsg>) -> Vec<(LcmcMleUnitdataReq, Dtmf)> {
    messages
        .into_iter()
        .filter_map(|msg| {
            let SapMsgInner::LcmcMleUnitdataReq(mut req) = msg.msg else {
                return None;
            };
            req.sdu.seek(0);
            let pdu = DInfo::from_bitbuf(&mut req.sdu).ok()?;
            Some((req, Dtmf::from_field(&pdu.dtmf.unwrap()).unwrap()))
        })
        .collect()
}

#[test]
fn dtmf_local_relay_preserves_digits_delimiters_results_and_target_slot() {
    for duplex in [false, true] {
        let (mut test, call_id) = dtmf_call(duplex, false, false);
        let slots = test.state.with_circuits(|c| {
            let call = c.get_circuit_by_callid(call_id).unwrap();
            (call.ul_ts(), call.callee_ts())
        });
        for (sender, recipient, ts) in [(TEST_ISSI, CALLED, slots.1), (CALLED, TEST_ISSI, slots.0)] {
            let start = Dtmf::Start(b"0123456789*#ABCD".to_vec());
            for signal in [start.clone(), Dtmf::End, start.clone(), Dtmf::End] {
                let output = downlink_dtmf(uplink_info(&mut test, sender, call_id, signal.clone()));
                assert_eq!(output.len(), 1);
                assert_eq!(output[0].1, signal);
                assert_eq!(output[0].0.main_address.ssi, recipient);
                assert!(output[0].0.stealing_permission);
                assert!(output[0].0.chan_alloc.as_ref().unwrap().timeslots[usize::from(ts - 1)]);
            }
        }
        for result in [Dtmf::NotSupported, Dtmf::NotSubscribed] {
            let output = downlink_dtmf(uplink_info(&mut test, CALLED, call_id, result.clone()));
            assert_eq!(output.len(), 1);
            assert_eq!(output[0].1, result);
            assert_eq!(output[0].0.main_address.ssi, TEST_ISSI);
        }
        let long = Dtmf::Start(vec![b'#'; MAX_DTMF_DIGITS]);
        let output = downlink_dtmf(uplink_info(&mut test, TEST_ISSI, call_id, long.clone()));
        assert_eq!(output[0].1, long);
    }
}

#[test]
fn dtmf_filters_duplicates_without_eating_different_or_repeated_key_presses() {
    let (mut test, call_id) = dtmf_call(false, false, false);
    for (signal, expected) in [
        (Dtmf::NotSupported, 0),
        (Dtmf::End, 0),
        (Dtmf::Start(b"1".to_vec()), 1),
        (Dtmf::Start(b"1".to_vec()), 0),
        (Dtmf::Start(b"2".to_vec()), 1),
        (Dtmf::End, 1),
        (Dtmf::End, 0),
        (Dtmf::Start(b"1".to_vec()), 1),
        (Dtmf::End, 1),
        (Dtmf::Legacy(b"11#".to_vec()), 1),
        (Dtmf::Legacy(b"11#".to_vec()), 1),
    ] {
        assert_eq!(
            downlink_dtmf(uplink_info(&mut test, TEST_ISSI, call_id, signal.clone())).len(),
            expected,
            "{signal:?}"
        );
    }
}

#[test]
fn dtmf_rejects_non_participants_setup_calls_and_released_calls() {
    for over_brew in [false, true] {
        let (mut test, call_id) = dtmf_call(true, over_brew, false);
        let start = Dtmf::Start(b"1".to_vec());
        assert!(uplink_info(&mut test, TEST_ISSI + 2, call_id, start.clone()).is_empty());
        if over_brew {
            assert!(uplink_info(&mut test, CALLED, call_id, start.clone()).is_empty());
        }
        test.state.with_circuits(|c| {
            c.update_circuit_with(call_id, |call| {
                call.state = tetra_config::bluestation_bs::CircuitState::Alerting { age: 0 };
            })
        });
        assert!(uplink_info(&mut test, TEST_ISSI, call_id, start.clone()).is_empty());
        test.state.with_circuits(|c| {
            c.update_circuit_with(call_id, |call| {
                call.state = tetra_config::bluestation_bs::CircuitState::Releasing { age: 0 };
            })
        });
        assert!(downlink_dtmf(uplink_info(&mut test, TEST_ISSI, call_id, start)).is_empty());
    }
}

#[test]
fn dtmf_network_uplink_preserves_indications_in_both_call_directions() {
    for terminated in [false, true] {
        let (mut test, call_id) = dtmf_call(true, true, terminated);
        let sender = if terminated { CALLED } else { TEST_ISSI };
        for (signal, expected) in [
            (Dtmf::Start(b"11*#ABCD".to_vec()), Some(Dtmf::Start(b"11*#ABCD".to_vec()))),
            (Dtmf::Start(b"11*#ABCD".to_vec()), None),
            (Dtmf::End, Some(Dtmf::End)),
            (Dtmf::Legacy(b"09".to_vec()), Some(Dtmf::Legacy(b"09".to_vec()))),
        ] {
            let messages = uplink_info(&mut test, sender, call_id, signal);
            let signals: Vec<_> = messages
                .into_iter()
                .map(|msg| {
                    let SapMsgInner::CmceCallEvent(CmceEvent::DtmfSignalling { call_id: id, signal }) = msg.msg else {
                        panic!("unexpected message {:?}", msg.msg)
                    };
                    assert_eq!(id, call_id);
                    signal
                })
                .collect();
            assert_eq!(signals, expected.into_iter().collect::<Vec<_>>());
        }
    }
}

#[test]
fn dtmf_brew_downlink_reconstructs_separate_tones_and_cleans_up_on_release() {
    for terminated in [false, true] {
        let (mut test, call_id) = dtmf_call(true, true, terminated);
        let recipient = if terminated { CALLED } else { TEST_ISSI };
        for digit in b"11#" {
            test.submit_message(SapMsg {
                sap: Sap::Control,
                src: TetraEntity::Brew,
                dest: TetraEntity::Cmce,
                msg: SapMsgInner::BrewCallEvent(BrewEvent::Dtmf { call_id, digit: *digit }),
            });
        }
        test.deliver_all_messages();
        let mut signals = Vec::new();
        for _ in 0..100 {
            test.run_stack(Some(1));
            for (req, dtmf) in downlink_dtmf(test.dump_sinks()) {
                assert_eq!(req.main_address.ssi, recipient);
                let receipt = req.tx_reporter.unwrap();
                receipt.mark_transmitted();
                receipt.mark_acknowledged();
                signals.push(dtmf);
            }
        }
        assert_eq!(
            signals,
            vec![
                Dtmf::Start(b"1".to_vec()),
                Dtmf::End,
                Dtmf::Start(b"1".to_vec()),
                Dtmf::End,
                Dtmf::Start(b"#".to_vec()),
                Dtmf::End,
            ]
        );
        test.submit_message(SapMsg {
            sap: Sap::Control,
            src: TetraEntity::Brew,
            dest: TetraEntity::Cmce,
            msg: SapMsgInner::BrewCallEvent(BrewEvent::Dtmf { call_id, digit: b'2' }),
        });
        test.deliver_all_messages();
        test.run_stack(Some(1));
        assert_eq!(downlink_dtmf(test.dump_sinks()).len(), 1);
        test.submit_message(SapMsg {
            sap: Sap::Control,
            src: TetraEntity::Brew,
            dest: TetraEntity::Cmce,
            msg: SapMsgInner::BrewCallEvent(BrewEvent::Release {
                call_id,
                cause: DisconnectCause::UserRequestedDisconnection.into_raw() as u8,
            }),
        });
        test.run_stack(Some(40));
        assert!(downlink_dtmf(test.dump_sinks()).is_empty());
    }
}

#[test]
fn info_wire_vectors_match_etsi_optional_field_layouts() {
    let uplink = concat!(
        "00101",
        "00000100100011",
        "0",
        "1", // U-INFO, call 291, poll, O.
        "0",
        "1",
        "0001",
        "00000000111",
        "0000001",
        "0" // Modify absent, DTMF start '1', M.
    );
    let mut bits = BitBuffer::from_bitstr(uplink);
    let pdu = UInfo::from_bitbuf(&mut bits).unwrap();
    assert_eq!(pdu.call_identifier, 291);
    assert_eq!(Dtmf::from_field(pdu.dtmf.as_ref().unwrap()).unwrap(), Dtmf::Start(b"1".to_vec()));
    let mut encoded = BitBuffer::new_autoexpand(80);
    pdu.to_bitbuf(&mut encoded).unwrap();
    assert_eq!(encoded.to_bitstr(), uplink);

    let downlink = concat!(
        "00101",
        "00000100100011",
        "00",
        "1", // D-INFO, call 291, reset, poll, O.
        "0000000000",
        "1",
        "0001",
        "00000000011",
        "001",
        "0" // Ten absent Type-2 IEs, DTMF end.
    );
    let mut bits = BitBuffer::from_bitstr(downlink);
    let pdu = DInfo::from_bitbuf(&mut bits).unwrap();
    assert_eq!(pdu.call_identifier, 291);
    assert_eq!(Dtmf::from_field(pdu.dtmf.as_ref().unwrap()).unwrap(), Dtmf::End);
    let mut encoded = BitBuffer::new_autoexpand(80);
    pdu.to_bitbuf(&mut encoded).unwrap();
    assert_eq!(encoded.to_bitstr(), downlink);
}

#[test]
fn alert_wire_layout_and_called_party_admission() {
    use tetra_pdus::cmce::pdus::{d_alert::DAlert, u_alert::UAlert, u_connect::UConnect};

    for (wire, optional_service) in [
        (concat!("00000", "00000100100011", "1", "1", "0"), false),
        (concat!("00000", "00000100100011", "1", "1", "1", "1", "00000000", "0"), true),
    ] {
        let pdu = UAlert::from_bitbuf(&mut BitBuffer::from_bitstr(wire)).unwrap();
        assert_eq!(pdu.call_identifier, 291);
        assert!(pdu.reserved);
        assert_eq!(pdu.basic_service_information.is_some(), optional_service);
        let mut encoded = BitBuffer::new_autoexpand(40);
        pdu.to_bitbuf(&mut encoded).unwrap();
        assert_eq!(encoded.to_bitstr(), wire);
    }

    let (mut test, call_id) = dtmf_call(true, false, false);
    test.state.with_circuits(|c| {
        c.update_circuit_with(call_id, |call| {
            call.state = tetra_config::bluestation_bs::CircuitState::Alerting { age: 0 };
        })
    });
    for sender in [TEST_ISSI, TEST_ISSI + 2] {
        let mut alert = BitBuffer::new_autoexpand(40);
        UAlert {
            call_identifier: call_id,
            reserved: true,
            simplex_duplex_selection: false,
            basic_service_information: None,
            facility: None,
            proprietary: None,
        }
        .to_bitbuf(&mut alert)
        .unwrap();
        assert!(uplink_cmce(&mut test, sender, alert).is_empty());
        let mut connect = BitBuffer::new_autoexpand(40);
        UConnect {
            call_identifier: call_id,
            hook_method_selection: true,
            simplex_duplex_selection: false,
            basic_service_information: None,
            facility: None,
            proprietary: None,
        }
        .to_bitbuf(&mut connect)
        .unwrap();
        assert!(uplink_cmce(&mut test, sender, connect).is_empty());
    }
    test.state.with_circuits(|c| {
        let call = c.get_circuit_by_callid(call_id).unwrap();
        assert!(call.is_alerting() && call.is_duplex && !call.has_alerted);
    });
    let mut alert = BitBuffer::new_autoexpand(40);
    UAlert {
        call_identifier: call_id,
        reserved: true,
        simplex_duplex_selection: true,
        basic_service_information: None,
        facility: None,
        proprietary: None,
    }
    .to_bitbuf(&mut alert)
    .unwrap();
    assert!(!uplink_cmce(&mut test, CALLED, alert).is_empty());
    let mut connect = BitBuffer::new_autoexpand(40);
    UConnect {
        call_identifier: call_id,
        hook_method_selection: true,
        simplex_duplex_selection: true,
        basic_service_information: None,
        facility: None,
        proprietary: None,
    }
    .to_bitbuf(&mut connect)
    .unwrap();
    assert!(!uplink_cmce(&mut test, CALLED, connect).is_empty());
    test.state.with_circuits(|c| {
        let call = c.get_circuit_by_callid(call_id).unwrap();
        assert!(call.is_tx() && call.is_duplex);
    });

    let (mut test, call_id) = dtmf_call(true, true, false);
    test.state.with_circuits(|c| {
        c.update_circuit_with(call_id, |call| {
            call.state = tetra_config::bluestation_bs::CircuitState::Alerting { age: 0 };
        })
    });
    test.submit_message(SapMsg {
        sap: Sap::Control,
        src: TetraEntity::Brew,
        dest: TetraEntity::Cmce,
        msg: SapMsgInner::BrewCallEvent(BrewEvent::Alert { call_id }),
    });
    test.deliver_all_messages();
    let messages = test.dump_sinks();
    let alert = messages
        .into_iter()
        .find_map(|msg| {
            let SapMsgInner::LcmcMleUnitdataReq(mut req) = msg.msg else {
                return None;
            };
            req.sdu.seek(0);
            DAlert::from_bitbuf(&mut req.sdu).ok()
        })
        .unwrap();
    assert!(alert.reserved, "D-ALERT reserved bit shall be one, ETSI table 14.4");
}

#[test]
fn dtmf_group_calls_report_unsupported_without_error_response_loops() {
    let (mut test, call_id) = dtmf_call(false, false, false);
    test.state.with_circuits(|c| {
        c.update_circuit_with(call_id, |call| {
            call.comm_type = CommunicationType::P2mp;
            call.callee = TEST_GSSI;
        })
    });
    let output = downlink_dtmf(uplink_info(&mut test, TEST_ISSI, call_id, Dtmf::Start(b"1".to_vec())));
    assert_eq!(output.len(), 1);
    assert_eq!(output[0].0.main_address.ssi, TEST_ISSI);
    assert_eq!(output[0].1, Dtmf::NotSupported);
    for signal in [Dtmf::End, Dtmf::NotSupported, Dtmf::NotSubscribed] {
        assert!(uplink_info(&mut test, TEST_ISSI, call_id, signal).is_empty());
    }
}

#[test]
fn dtmf_malformed_payload_does_not_change_the_call_or_duplicate_filter() {
    use tetra_core::typed_pdu_fields::Type3FieldGeneric;

    let (mut test, call_id) = dtmf_call(true, false, false);
    for field in [
        Type3FieldGeneric {
            field_id: 1,
            len: 3,
            data: 4,
            raw: vec![0x80],
        },
        Type3FieldGeneric {
            field_id: 1,
            len: 7,
            data: 0b0010001,
            raw: vec![0x22],
        },
        Type3FieldGeneric {
            field_id: 1,
            len: 1023,
            data: 0,
            raw: vec![0; 128],
        },
    ] {
        let mut sdu = BitBuffer::new_autoexpand(1100);
        UInfo {
            call_identifier: call_id,
            poll_response: false,
            modify: None,
            dtmf: Some(field),
            facility: None,
            proprietary: None,
        }
        .to_bitbuf(&mut sdu)
        .unwrap();
        assert!(uplink_cmce(&mut test, TEST_ISSI, sdu).is_empty());
    }
    test.state.with_circuits(|c| {
        let call = c.get_circuit_by_callid(call_id).unwrap();
        assert!(call.is_tx() && call.is_duplex);
    });
    assert_eq!(
        downlink_dtmf(uplink_info(&mut test, TEST_ISSI, call_id, Dtmf::Start(b"1".to_vec()))).len(),
        1
    );
}
