mod common;

use tetra_config::bluestation_bs::{CircuitState, CircuitStreamDest, CircuitStreamSrc, SharedConfig, StackMode, StackState, TetraCircuit};
use tetra_core::{
    AieAlg, BitBuffer, SecurityClass, TdmaTime,
    address::{SsiType, TetraAddress},
    debug::setup_logging_default,
};
use tetra_crypto::components::aie::{self, keys::Cck};
use tetra_entities::umac::{
    subcomp::aie::UmacAieHelper,
    subcomp::bs_sched::{BsChannelScheduler, DlSchedElem, MACSCHED_TX_AHEAD},
    umac_bs::UmacBs,
};
use tetra_netcom::protocols::netcom::convert::ToWire;
use tetra_pdus::umac::{
    enums::{
        access_assign_dl_usage::AccessAssignDlUsage, basic_slotgrant_cap_alloc::BasicSlotgrantCapAlloc,
        basic_slotgrant_granting_delay::BasicSlotgrantGrantingDelay, reservation_requirement::ReservationRequirement,
    },
    fields::basic_slotgrant::BasicSlotgrant,
    pdus::{access_assign::AccessAssign, access_assign_fr18::AccessAssignFr18, mac_resource::MacResource},
    structs::base_frame_length::BaseFrameLength,
};
use tetra_saps::{PhyBlockNum, TxReporter, TxState};
use tetra_saps::{
    control::enums::communication_type::CommunicationType,
    tmv::{TmvUnitdataReqSlot, enums::logical_chans::LogicalChannel},
};

use common::ComponentTest;
use tetra_entities::umac::subcomp::{fillbits, ms_defrag::MsDefrag};
use tetra_pdus::cmce::{
    fields::dtmf::{Dtmf, DtmfField, MAX_DTMF_DIGITS, MAX_LEGACY_DTMF_DIGITS},
    pdus::d_info::DInfo,
};
use tetra_pdus::umac::pdus::{mac_end_dl::MacEndDl, mac_frag_dl::MacFragDl};

fn get_testing_slotter() -> (BsChannelScheduler, StackState) {
    let _guard = setup_logging_default(None);
    let config = SharedConfig::from_parts(ComponentTest::get_default_test_config(StackMode::Bs));
    let state = StackState::from_config(config.clone());
    let precomps = UmacBs::generate_precomps(&config, true, None);
    let mut sched = BsChannelScheduler::new(config, state.clone(), precomps);
    sched.set_dl_time(TdmaTime::default().add_timeslots(2));
    (sched, state)
}

fn finalize_slot(sched: &mut BsChannelScheduler, ts: TdmaTime) -> TmvUnitdataReqSlot {
    // Advance without set_dl_time(), which purges queued traffic and reservations.
    sched.cur_dltime = ts.add_timeslots(-(MACSCHED_TX_AHEAD as i32));
    sched.finalize_ts_for_tick()
}

/// Puts a simplex group call on a traffic timeslot, which is what the scheduler derives its
/// per-slot view from.
fn open_test_circuit(state: &StackState, ts: u8, usage: u8) {
    let circuit = TetraCircuit {
        state: CircuitState::new_tx(),
        setup_retrans: Default::default(),
        has_alerted: false,
        hangtime_at_release: false,
        dl1_source: CircuitStreamDest::Local(Some(ts)),
        ul1_source: CircuitStreamSrc::Local(Some(ts)),
        dl2_source: None,
        ul2_source: None,
        is_duplex: false,
        hook_on_off: false,
        comm_type: CommunicationType::P2mp,
        call_id: 1,
        usage_id: usage,
        usage2_id: None,
        floor: Some(1234),
        caller: 1234,
        callee: 4321,
        is_local_origin: true,
        is_mobile_terminated: false,
        brew_origin_uuid: None,
        is_etee_encrypted: false,
        aie: None,
        t_start: TdmaTime::default(),
    };
    state.with_circuits(|c| c.put_circuit(circuit));
}

/// A minimal MAC-RESOURCE to steal a half slot for, addressed to the test group.
fn stch_resource() -> MacResource {
    MacResource {
        addr: Some(TetraAddress {
            ssi_type: SsiType::Gssi,
            ssi: 4321,
        }),
        ..Default::default()
    }
}

#[test]
fn test_release_stealing_does_not_survive_slot_reuse() {
    for close_first in [false, true] {
        let (mut sched, state) = get_testing_slotter();
        open_test_circuit(&state, 2, 6);
        sched.tick_start(sched.cur_dltime.add_timeslots(1));
        let old_reporter = TxReporter::new_unacked();
        sched.dl_enqueue_stealing(2, stch_resource(), BitBuffer::from_bitstr("00001111"), Some(old_reporter.clone()));

        let mut next = state.with_circuits(|c| c.take_circuit(1)).unwrap();
        if close_first {
            sched.tick_start(sched.cur_dltime.add_timeslots(1));
            assert_eq!(old_reporter.get_state(), TxState::Discarded);
        }
        next.call_id = 2;
        next.usage_id = 7;
        state.with_circuits(|c| c.put_circuit(next));
        let new_reporter = TxReporter::new_unacked();
        sched.dl_enqueue_stealing(2, stch_resource(), BitBuffer::from_bitstr("10110000"), Some(new_reporter.clone()));
        sched.tick_start(sched.cur_dltime.add_timeslots(1));
        assert_eq!(old_reporter.get_state(), TxState::Discarded);
        assert_eq!(new_reporter.get_state(), TxState::Pending);

        let slot = finalize_slot(&mut sched, TdmaTime { h: 0, m: 1, f: 1, t: 2 });
        let mut block = slot.blk1.unwrap().mac_block;
        block.seek(0);
        MacResource::from_bitbuf(&mut block).unwrap();
        assert_eq!(block.read_bits(8), Some(0b10110000));
        assert_eq!(new_reporter.get_state(), TxState::Transmitted);
    }
}

const CCK: [u8; 10] = [0x22; 10];

/// Puts the cell in class 3 with an odd CCK-id, and configures the test group with an algorithm.
fn setup_class3_group(state: &StackState, alg: AieAlg) {
    state.with_crypto_state(|cs| {
        cs.cck_set_current(Cck { cck_id: 1, key: CCK });
        cs.class_switch(SecurityClass::Class3).unwrap();
    });
    provision_group(state, 4321, Some(alg));
}

/// Gives the stack the provisioning of the subscriber service, with a talkgroup profile for
/// `gssi` requiring `alg`, an unknown-MS profile for every group, and every ISSI admitted
fn provision_group(state: &StackState, gssi: u32, alg: Option<AieAlg>) {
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
        etee: false,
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

/// Steals a half slot on the test circuit on ts 2 for a group addressed SDU. Returns the parsed
/// MAC-RESOURCE and the STCH block, positioned at the start of the TM-SDU.
fn steal_group_half_slot(sched: &mut BsChannelScheduler, sdu: &str) -> (MacResource, BitBuffer, TdmaTime) {
    let ts = TdmaTime { h: 0, m: 1, f: 1, t: 2 };
    sched.dl_enqueue_stealing(2, stch_resource(), BitBuffer::from_bitstr(sdu), None);
    let slot = finalize_slot(sched, ts);
    let blk1 = slot.blk1.expect("stolen half slot");
    assert_eq!(blk1.logical_channel, LogicalChannel::Stch);
    let mut block = blk1.mac_block;
    block.seek(0);
    let pdu = MacResource::from_bitbuf(&mut block).unwrap();
    (pdu, block, ts)
}

#[test]
fn dtmf_lists_use_legal_sacch_fragments_and_preserve_broadcasts_and_encryption() {
    tetra_crypto::require_aie!(Tea2);
    for (encrypted, individual) in [(false, false), (true, false), (false, true), (true, true)] {
        for expected in [
            Dtmf::Start(vec![b'5'; MAX_DTMF_DIGITS]),
            Dtmf::Legacy(vec![b'#'; MAX_LEGACY_DTMF_DIGITS]),
        ] {
            let (mut sched, state) = get_testing_slotter();
            setup_class3_group(&state, AieAlg::Tea2);
            open_test_circuit(&state, 2, 4);
            state.with_subscribers(|s| {
                s.register(
                    4321,
                    Some(tetra_crypto::components::aie::keys::Dck {
                        issi: 4321,
                        key: [0x33; 10],
                    }),
                    Some(AieAlg::Tea2),
                )
            });
            state.with_circuits(|c| {
                c.update_circuit_with(1, |call| {
                    call.aie = encrypted.then_some(AieAlg::Tea2);
                    if individual {
                        call.comm_type = CommunicationType::P2p;
                        call.caller = 4321;
                        call.callee = 1234;
                        call.floor = Some(4321);
                        call.is_duplex = true;
                    }
                })
            });
            let address = TetraAddress::new(4321, if individual { SsiType::Issi } else { SsiType::Gssi });
            let config = SharedConfig::from_parts(ComponentTest::get_default_test_config(StackMode::Bs));
            let (eck, alg) = UmacAieHelper::new(config, state).get_eck(&address).unwrap();
            let mut sdu = BitBuffer::new_autoexpand(1100);
            DInfo {
                call_identifier: 1,
                dtmf: Some(expected.to_field().unwrap()),
                ..Default::default()
            }
            .to_bitbuf(&mut sdu)
            .unwrap();
            sdu.seek(0);
            let receipt = TxReporter::new_unacked();
            let mut resource = stch_resource();
            resource.addr = Some(address);
            sched.dl_enqueue_stealing(2, resource, sdu, Some(receipt.clone()));
            let mut receiver = MsDefrag::new();
            let mut started = false;
            let mut complete = false;
            let mut formats = [false; 3];
            for multiframe in 1..=12 {
                for frame in 1..=17 {
                    let slot = finalize_slot(
                        &mut sched,
                        TdmaTime {
                            h: 0,
                            m: multiframe,
                            f: frame,
                            t: 2,
                        },
                    );
                    assert_eq!(
                        slot.blk1.unwrap().logical_channel,
                        LogicalChannel::TchS,
                        "long DTMF must not use STCH"
                    );
                    assert_eq!(receipt.get_state(), TxState::Pending);
                }
                let time = TdmaTime {
                    h: 0,
                    m: multiframe,
                    f: 18,
                    t: 2,
                };
                let slot = finalize_slot(&mut sched, time);
                let (mut block, offset) = if time.is_mandatory_bsch() {
                    formats[0] = true;
                    assert_eq!(slot.blk1.unwrap().logical_channel, LogicalChannel::Bsch);
                    let second = slot.blk2.unwrap();
                    assert_eq!(second.logical_channel, LogicalChannel::SchHd);
                    (second.mac_block, 216)
                } else {
                    let first = slot.blk1.unwrap();
                    if time.is_mandatory_bnch() {
                        formats[1] = true;
                        assert_eq!(first.logical_channel, LogicalChannel::SchHd);
                        assert_eq!(slot.blk2.unwrap().logical_channel, LogicalChannel::Bnch);
                    } else {
                        formats[2] = true;
                        assert_eq!(first.logical_channel, LogicalChannel::SchF);
                        assert!(slot.blk2.is_none());
                    }
                    (first.mac_block, 0)
                };
                block.seek(0);
                let mut last = false;
                let fill = if !started {
                    let resource = MacResource::from_bitbuf(&mut block).unwrap();
                    assert_eq!(resource.length_ind, 0b111111);
                    assert_eq!(resource.encryption_mode != 0, encrypted);
                    started = true;
                    false
                } else if block.peek_bits(3) == Some(0b010) {
                    MacFragDl::from_bitbuf(&mut block).unwrap().fill_bits
                } else {
                    let end = MacEndDl::from_bitbuf(&mut block).unwrap();
                    let end_pos = (usize::from(end.length_ind) * 8).min(block.get_len());
                    block.set_raw_end(end_pos);
                    last = true;
                    end.fill_bits
                };
                if fill {
                    let count = fillbits::removal::get_num_fill_bits(&block, block.get_len(), false);
                    block.set_raw_end(block.get_raw_end() - count);
                }
                if encrypted {
                    let length = block.get_len_remaining();
                    aie::crypt::crypt_kss(&mut block, length, alg, &eck, time, false, offset);
                    block.seek_rel(-(length as isize));
                }
                if multiframe == 1 {
                    receiver.insert_first(&mut block, time, address, encrypted);
                } else if last {
                    receiver.insert_last(&mut block, time);
                    let mut assembled = receiver.take_defragged_buf(time).unwrap().buffer;
                    let info = DInfo::from_bitbuf(&mut assembled).unwrap();
                    assert_eq!(Dtmf::from_field(info.dtmf.as_ref().unwrap()).unwrap(), expected);
                    complete = true;
                    break;
                } else {
                    receiver.insert_next(&mut block, time);
                }
            }
            assert!(complete);
            assert_eq!(formats, [true; 3]);
            assert_eq!(receipt.get_state(), TxState::Transmitted);
        }
    }
}

#[test]
fn release_cancels_pending_dtmf_fragments_without_discarding_other_releases() {
    let (mut sched, state) = get_testing_slotter();
    open_test_circuit(&state, 2, 4);
    let tone = TxReporter::new_unacked();
    sched.dl_enqueue_stealing(2, stch_resource(), BitBuffer::from_bitstr(&"10".repeat(600)), Some(tone.clone()));
    finalize_slot(&mut sched, TdmaTime { h: 0, m: 1, f: 18, t: 2 });
    assert_eq!(tone.get_state(), TxState::Pending);
    state.with_circuits(|c| c.update_circuit_with(1, |call| call.state = CircuitState::Releasing { age: 0 }));
    let releases = [TxReporter::new_unacked(), TxReporter::new_unacked()];
    for receipt in &releases {
        sched.dl_enqueue_stealing(2, stch_resource(), BitBuffer::from_bitstr("101"), Some(receipt.clone()));
    }
    assert_eq!(tone.get_state(), TxState::Discarded);
    for frame in [2, 3] {
        finalize_slot(
            &mut sched,
            TdmaTime {
                h: 0,
                m: 2,
                f: frame,
                t: 2,
            },
        );
    }
    assert!(releases.iter().all(|receipt| receipt.get_state() == TxState::Transmitted));
}

#[test]
fn short_sacch_message_waits_for_a_full_slot_instead_of_fragmenting() {
    let (mut sched, state) = get_testing_slotter();
    open_test_circuit(&state, 2, 4);
    let receipt = TxReporter::new_unacked();
    let payload = "10".repeat(75);
    sched.dl_enqueue_stealing(2, stch_resource(), BitBuffer::from_bitstr(&payload), Some(receipt.clone()));
    let half = finalize_slot(&mut sched, TdmaTime { h: 0, m: 1, f: 18, t: 2 });
    assert_eq!(half.blk1.unwrap().logical_channel, LogicalChannel::Bsch);
    assert_eq!(half.blk2.unwrap().logical_channel, LogicalChannel::Bnch);
    assert_eq!(receipt.get_state(), TxState::Pending);
    let full = finalize_slot(&mut sched, TdmaTime { h: 0, m: 2, f: 18, t: 2 });
    let mut block = full.blk1.unwrap().mac_block;
    block.seek(0);
    let resource = MacResource::from_bitbuf(&mut block).unwrap();
    assert_ne!(resource.length_ind, 0b111111);
    let mut decoded = BitBuffer::new(payload.len());
    decoded.copy_bits(&mut block, payload.len());
    assert_eq!(decoded.to_bitstr(), payload);
    assert_eq!(receipt.get_state(), TxState::Transmitted);
}

#[test]
fn traffic_reservations_grant_only_one_frame18_and_survive_the_ring_wrap() {
    let (mut sched, state) = get_testing_slotter();
    open_test_circuit(&state, 2, 4);
    let listener = TetraAddress::new(9876, SsiType::Issi);
    sched.set_dl_time(TdmaTime { h: 0, m: 2, f: 1, t: 4 });
    let grant = sched.ul_process_cap_req(2, listener, &ReservationRequirement::Req4Slots).unwrap();
    assert_eq!(grant.capacity_allocation, BasicSlotgrantCapAlloc::Grant1Slot);
    assert_eq!(grant.granting_delay, BasicSlotgrantGrantingDelay::AllocStartsAtOpportunityInFr18);
    let target = TdmaTime { h: 0, m: 2, f: 18, t: 2 };
    for frame in 1..18 {
        assert!(
            sched
                .ul_get_slot_owner(TdmaTime { f: frame, ..target }, PhyBlockNum::Both)
                .is_none()
        );
    }
    // An expired entry sharing the ring index must not clear the upcoming frame18.
    for frame in 2..18 {
        sched.tick_start(sched.cur_dltime.add_timeslots(1));
        finalize_slot(
            &mut sched,
            TdmaTime {
                h: 0,
                m: 2,
                f: frame,
                t: 2,
            },
        );
        assert_eq!(sched.ul_get_slot_owner(target, PhyBlockNum::Both), Some(listener.ssi));
    }
    // Nor may a second reservation silently replace already granted capacity.
    assert!(sched.ul_process_cap_req(2, listener, &ReservationRequirement::Req1Slot).is_none());
}

#[test]
fn sacch_discards_a_fragmented_message_if_its_encryption_key_disappears() {
    tetra_crypto::require_aie!(Tea2);
    let (mut sched, state) = get_testing_slotter();
    setup_class3_group(&state, AieAlg::Tea2);
    open_test_circuit(&state, 2, 4);
    state.with_circuits(|c| c.update_circuit_with(1, |call| call.aie = Some(AieAlg::Tea2)));
    let receipt = TxReporter::new_unacked();
    sched.dl_enqueue_stealing(2, stch_resource(), BitBuffer::from_bitstr(&"10".repeat(600)), Some(receipt.clone()));
    finalize_slot(&mut sched, TdmaTime { h: 0, m: 1, f: 18, t: 2 });
    assert_eq!(receipt.get_state(), TxState::Pending);
    provision_group(&state, 4321, None);
    let slot = finalize_slot(&mut sched, TdmaTime { h: 0, m: 2, f: 18, t: 2 });
    let mut block = slot.blk1.unwrap().mac_block;
    block.seek(0);
    assert!(
        MacResource::from_bitbuf(&mut block).unwrap().is_null_pdu(),
        "no clear fragment may escape"
    );
    assert_eq!(receipt.get_state(), TxState::Discarded);
}

#[test]
fn incomplete_dtmf_does_not_follow_a_reused_traffic_slot() {
    let (mut sched, state) = get_testing_slotter();
    open_test_circuit(&state, 2, 4);
    sched.tick_start(sched.cur_dltime.add_timeslots(1));
    let receipt = TxReporter::new_unacked();
    sched.dl_enqueue_stealing(2, stch_resource(), BitBuffer::from_bitstr(&"10".repeat(600)), Some(receipt.clone()));
    finalize_slot(&mut sched, TdmaTime { h: 0, m: 1, f: 18, t: 2 });
    state.with_circuits(|circuits| {
        let mut replacement = circuits.take_circuit(1).unwrap();
        replacement.call_id = 2;
        circuits.put_circuit(replacement);
    });
    sched.tick_start(sched.cur_dltime.add_timeslots(1));
    assert_eq!(receipt.get_state(), TxState::Discarded);
}

#[test]
fn test_halfslot_grants() {
    let (mut sched, _) = get_testing_slotter();
    let resreq = ReservationRequirement::Req1Subslot;
    let addr = TetraAddress {
        ssi_type: SsiType::Issi,
        ssi: 1234,
    };
    let grant1 = sched.ul_process_cap_req(1, addr, &resreq);
    tracing::info!("grant1: {:?}", grant1);
    assert!(grant1.is_some(), "ul_process_cap_req should return Some, but got None");

    sched.dump_ul_schedule(false);

    let cap_alloc1 = grant1.unwrap().capacity_allocation;
    assert_eq!(
        cap_alloc1,
        BasicSlotgrantCapAlloc::FirstSubslotGranted,
        "ul_process_cap_req should return FirstSubslotGranted, but got {:?}",
        cap_alloc1
    );
    let grant2 = sched.ul_process_cap_req(1, addr, &resreq);
    tracing::info!("grant2: {:?}", grant2);
    assert!(grant2.is_some(), "ul_process_cap_req should return Some, but got None");
    let cap_alloc2 = grant2.unwrap().capacity_allocation;
    assert_eq!(
        cap_alloc2,
        BasicSlotgrantCapAlloc::SecondSubslotGranted,
        "ul_process_cap_req should return SecondSubslotGranted, but got {:?}",
        cap_alloc2
    );

    sched.dump_ul_schedule(false);
}

#[test]
fn test_halfslot_and_fullslot_grant() {
    let (mut sched, _) = get_testing_slotter();
    let resreq1 = ReservationRequirement::Req1Subslot;
    let addr = TetraAddress {
        ssi_type: SsiType::Issi,
        ssi: 1234,
    };

    sched.dump_ul_schedule(true);
    let grant1 = sched.ul_process_cap_req(1, addr, &resreq1);
    tracing::info!("grant1: {:?}", grant1);

    assert!(grant1.is_some());
    let cap_alloc1 = grant1.unwrap().capacity_allocation;
    assert_eq!(cap_alloc1, BasicSlotgrantCapAlloc::FirstSubslotGranted);

    sched.dump_ul_schedule(true);
    let resreq2 = ReservationRequirement::Req3Slots;
    let Some(grant2) = sched.ul_process_cap_req(1, addr, &resreq2) else {
        panic!()
    };
    tracing::info!("grant2: {:?}", grant2);
    sched.dump_ul_schedule(true);

    assert_eq!(grant2.capacity_allocation, BasicSlotgrantCapAlloc::Grant3Slots);
    assert_eq!(grant2.granting_delay, BasicSlotgrantGrantingDelay::DelayNOpportunities(1));
}

#[test]
fn test_grant_delay_counts_from_frame_after_frame_18() {
    // No signalling is sent on DL frame 18, so a grant requested now is sent in DL 0/10/01/1.
    // The granting delay counts from there, so UL 0/10/01/1 must be reserved, not UL 0/09/18/1.
    let (mut sched, _) = get_testing_slotter();
    sched.set_dl_time(TdmaTime { h: 0, m: 9, f: 17, t: 3 });
    let addr = TetraAddress {
        ssi_type: SsiType::Issi,
        ssi: 1234,
    };

    let grant = sched.ul_process_cap_req(1, addr, &ReservationRequirement::Req1Subslot).unwrap();
    assert_eq!(grant.granting_delay, BasicSlotgrantGrantingDelay::CapAllocAtNextOpportunity);
    assert_eq!(grant.capacity_allocation, BasicSlotgrantCapAlloc::FirstSubslotGranted);
    assert_eq!(
        sched.ul_get_slot_owner(TdmaTime { h: 0, m: 9, f: 18, t: 1 }, PhyBlockNum::Block1),
        None
    );
    assert_eq!(
        sched.ul_get_slot_owner(TdmaTime { h: 0, m: 10, f: 1, t: 1 }, PhyBlockNum::Block1),
        Some(1234)
    );
}

#[test]
fn test_grant_delay_counts_skipped_clch_slot() {
    // UL TS1 of frame 18 in multiframe 10 is a common linearization opportunity, which may not
    // be granted but does count as a delay opportunity (EN 300 392-2 clause 23.5.2.2.2)
    let (mut sched, _) = get_testing_slotter();
    sched.set_dl_time(TdmaTime { h: 0, m: 10, f: 16, t: 3 });
    assert!(TdmaTime { h: 0, m: 10, f: 18, t: 1 }.is_mandatory_clch());
    let other = TetraAddress {
        ssi_type: SsiType::Issi,
        ssi: 1111,
    };
    let addr = TetraAddress {
        ssi_type: SsiType::Issi,
        ssi: 1234,
    };

    // Occupy UL 0/10/17/1
    let grant = sched.ul_process_cap_req(1, other, &ReservationRequirement::Req1Slot).unwrap();
    assert_eq!(grant.granting_delay, BasicSlotgrantGrantingDelay::CapAllocAtNextOpportunity);

    // Next free slot is UL 0/11/01/1, after skipping 0/10/17/1 (busy) and 0/10/18/1 (CLCH)
    let grant = sched.ul_process_cap_req(1, addr, &ReservationRequirement::Req1Slot).unwrap();
    assert_eq!(grant.granting_delay, BasicSlotgrantGrantingDelay::DelayNOpportunities(2));
    assert_eq!(
        sched.ul_get_slot_owner(TdmaTime { h: 0, m: 11, f: 1, t: 1 }, PhyBlockNum::Both),
        Some(1234)
    );
}

#[test]
fn test_dl_grant_and_ack_integration() {
    let (mut sched, _) = get_testing_slotter();
    let ts = TdmaTime::default();
    let addr = TetraAddress {
        ssi_type: SsiType::Issi,
        ssi: 1234,
    };
    let pdu = BsChannelScheduler::dl_make_minimal_resource(&addr, None, false);
    let sdu = BitBuffer::new(0);
    sched.dl_enqueue_tma(pdu, sdu, None);

    let grant = BasicSlotgrant {
        capacity_allocation: BasicSlotgrantCapAlloc::FirstSubslotGranted,
        granting_delay: BasicSlotgrantGrantingDelay::CapAllocAtNextOpportunity,
    };

    sched.dl_enqueue_grant(ts.t, addr, grant);
    sched.dl_enqueue_random_access_ack(ts.t, addr);

    sched.dump_ul_schedule(true);
    sched.dump_dl_queue();

    tracing::info!("Integrating queue");
    sched.dl_integrate_sched_elems_for_timeslot(ts);

    sched.dump_ul_schedule(true);
    sched.dump_dl_queue();

    let Some(DlSchedElem::Resource(pdu, _, _)) = sched.dl_take_prioritized_sched_item(ts) else {
        panic!("expected one resource with the grant and acknowledgement merged");
    };
    assert!(pdu.random_access_flag);
    let grant = pdu.slot_granting_element.expect("grant should be merged into the resource");
    assert_eq!(grant.capacity_allocation, BasicSlotgrantCapAlloc::FirstSubslotGranted);
    assert_eq!(grant.granting_delay, BasicSlotgrantGrantingDelay::CapAllocAtNextOpportunity);
    assert!(sched.dl_take_prioritized_sched_item(ts).is_none());
    assert!(sched.dl_take_all_grants_and_acks(ts.t).is_empty());
}

fn decode_aach(sched: &mut BsChannelScheduler, ts: TdmaTime) -> AccessAssign {
    let bbk = finalize_slot(sched, ts).bbk.unwrap();
    let mut buf = bbk.mac_block.clone();
    buf.seek(0);
    AccessAssign::from_bitbuf(&mut buf).expect("Failed to decode AACH block")
}

/// During hangtime the AACH must hold AssignedControl on every frame, including
/// frames carrying a pending stolen block. If it flapped back to the traffic
/// usage marker, the end-of-traffic detector (N.212 successive non-UMt
/// ACCESS-ASSIGN PDUs, ETSI 23.8.2.3.2) would reset its count.
#[test]
fn test_hangtime_marker_does_not_flap_on_pending_stealing() {
    let (mut sched, state) = get_testing_slotter();
    let ts = TdmaTime { t: 2, f: 1, m: 1, h: 0 };

    open_test_circuit(&state, 2, 6);

    // Active over: traffic usage marker (UMt).
    assert!(
        decode_aach(&mut sched, ts).dl_is_traffic(),
        "active over should carry the traffic usage marker"
    );

    // Hangtime, no pending steal: AssignedControl, not traffic. Hangtime is derived from
    // the circuit state, so put the call in TxCeased.
    state.with_circuits(|c| c.set_circuit_state(1, CircuitState::TxCeased { age: 0 }));
    let aach = decode_aach(&mut sched, ts);
    assert!(!aach.dl_is_traffic(), "hangtime should drop the traffic usage marker");
    assert!(
        matches!(
            aach,
            AccessAssign::DownlinkDefinedUplinkAssignedOnly {
                downlink_usage_marker: AccessAssignDlUsage::AssignedControl,
                ..
            }
        ),
        "hangtime AACH should be AssignedControl, got {:?}",
        aach
    );

    // Hangtime with a pending stolen block: still AssignedControl, no flap to UMt.
    sched.dl_enqueue_stealing(2, stch_resource(), BitBuffer::from_bitstr("10110000"), None);
    // One block is transmitted while another remains pending when the AACH is built.
    sched.dl_enqueue_stealing(2, stch_resource(), BitBuffer::from_bitstr("10110000"), None);
    let aach = decode_aach(&mut sched, ts);
    assert!(
        !aach.dl_is_traffic(),
        "hangtime marker must not flap back to traffic while a steal is pending, got {:?}",
        aach
    );
}

#[test]
fn test_dl_indicates_reserved_subslots() {
    let (mut sched, _) = get_testing_slotter();
    let mut ts = TdmaTime::default();

    // Add a reservation for TS1, both subslots in the third occurrence of TS1
    sched.ul_reserve_grant(1, vec![ts.add_timeslots(8)], false);

    // Generate the next 4 frames to see how the reserved subslots are indicated in the BBK block
    for i in 0..4 {
        let bbk = finalize_slot(&mut sched, ts).bbk.unwrap();
        let mut aach_buf = bbk.mac_block.clone();
        aach_buf.seek(0);

        // Decode the AACH (which in this test will always be the F1-17 format)
        let access_assign = AccessAssign::from_bitbuf(&mut aach_buf).expect("Failed to decode AACH block");
        tracing::debug!("Decoded AACH: {:?}", access_assign);

        // Third occurrence should have both slots reserved
        let expected_subslot_bfl = if i == 2 {
            BaseFrameLength::ReservedSubslot
        } else {
            BaseFrameLength::Subslots2
        };

        match access_assign {
            AccessAssign::DownlinkCommonControlUplinkCommonOnly {
                access_field_1,
                access_field_2,
            } => {
                assert_eq!(
                    access_field_1.base_frame_len,
                    expected_subslot_bfl,
                    "Unexpected base frame length for access field 1 on TS1 occurrence {}",
                    i + 1
                );
                assert_eq!(
                    access_field_2.base_frame_len,
                    expected_subslot_bfl,
                    "Unexpected base frame length for access field 2 on TS1 occurrence {}",
                    i + 1
                );
            }
            _ => panic!("Expected DownlinkCommonControlUplinkCommonOnly format for TS1"),
        }

        // Move on to the next occurrence of TS1
        ts = ts.add_timeslots(4);
    }
}

#[test]
fn frame18_access_admits_assigned_calls_without_changing_common_slots() {
    for comm_type in [CommunicationType::P2p, CommunicationType::P2mp] {
        for hangtime in [false, true] {
            let (mut sched, state) = get_testing_slotter();
            open_test_circuit(&state, 2, 4);
            state.with_circuits(|circuits| {
                circuits.update_circuit_with(1, |call| {
                    call.comm_type = comm_type;
                    if hangtime {
                        call.state = CircuitState::TxCeased { age: 0 };
                    }
                });
            });

            for timeslot in 1..=4 {
                let time = TdmaTime {
                    h: 0,
                    m: 2,
                    f: 18,
                    t: timeslot,
                };
                let mut bits = finalize_slot(&mut sched, time).bbk.unwrap().mac_block;
                let access = AccessAssignFr18::from_bitbuf(&mut bits).unwrap();
                if timeslot == 2 {
                    assert!(
                        matches!(access, AccessAssignFr18::UplinkCommonAndAssigned { .. }),
                        "an assigned MS must be allowed to return signalling: {access:?}"
                    );
                } else {
                    assert!(matches!(access, AccessAssignFr18::UplinkCommonOnly { .. }));
                }
            }

            state.with_circuits(|circuits| circuits.take_circuit(1));
            let mut bits = finalize_slot(&mut sched, TdmaTime { h: 0, m: 3, f: 18, t: 2 })
                .bbk
                .unwrap()
                .mac_block;
            assert!(matches!(
                AccessAssignFr18::from_bitbuf(&mut bits).unwrap(),
                AccessAssignFr18::UplinkCommonOnly { .. }
            ));
        }
    }
}

#[test]
fn frame18_assigned_access_preserves_clch_and_reserved_subslots() {
    for (multiframe, reserve_first, reserve_second) in [(1, false, false), (2, true, false), (2, false, true), (2, true, true)] {
        let (mut sched, state) = get_testing_slotter();
        open_test_circuit(&state, 2, 4);
        let time = TdmaTime {
            h: 0,
            m: multiframe,
            f: 18,
            t: 2,
        };
        if reserve_first || reserve_second {
            sched.ul_reserve_grant(1234, vec![time], true);
        }
        if reserve_second {
            sched.ul_reserve_grant(5678, vec![time], true);
            if !reserve_first {
                sched.ul_release_slot(time, PhyBlockNum::Block1);
            }
        }

        let mut bits = finalize_slot(&mut sched, time).bbk.unwrap().mac_block;
        let AccessAssignFr18::UplinkCommonAndAssigned {
            access_field_1,
            access_field_2,
        } = AccessAssignFr18::from_bitbuf(&mut bits).unwrap()
        else {
            panic!("frame18 must admit signalling from assigned MSs");
        };
        let expected_first = if reserve_first {
            BaseFrameLength::ReservedSubslot
        } else if time.is_mandatory_clch() {
            BaseFrameLength::CLCHSubslot
        } else {
            BaseFrameLength::Subslots2
        };
        assert_eq!(access_field_1.base_frame_len, expected_first);
        assert_eq!(
            access_field_2.base_frame_len,
            if reserve_second {
                BaseFrameLength::ReservedSubslot
            } else {
                BaseFrameLength::Subslots2
            }
        );
    }
}

#[test]
fn test_dl_indicates_clch_opportunities() {
    let (mut sched, _) = get_testing_slotter();

    // Frame 18
    let mut ts = TdmaTime { t: 1, f: 18, m: 1, h: 0 };

    // Generate the next 4 frames to make sure CLCH is correctly indicated
    for _ in 0..4 {
        let bbk = finalize_slot(&mut sched, ts).bbk.unwrap();
        let mut aach_buf = bbk.mac_block.clone();
        aach_buf.seek(0);

        // Decode the AACH (which in this test will always be the frame 18 format)
        let access_assign = AccessAssignFr18::from_bitbuf(&mut aach_buf).expect("Failed to decode AACH block");
        tracing::debug!("Decoded AACH: {:?}", access_assign);

        // For MN=1, F=18, T=2, SSN1 should be CLCH (when F == 18 and T == 4 - ((M + 1) % 4), otherwise default
        let expected_subslot_bfl = if ts.t == 2 {
            BaseFrameLength::CLCHSubslot
        } else {
            BaseFrameLength::Subslots2
        };

        match access_assign {
            AccessAssignFr18::UplinkCommonOnly { access_field_1, .. } => {
                assert_eq!(
                    access_field_1.base_frame_len, expected_subslot_bfl,
                    "Unexpected base frame length for access field 1 on frame 18"
                );
            }
            _ => panic!("Expected AccessAssignFr18::UplinkCommonOnly format for frame 18"),
        }

        ts = ts.add_timeslots(1);
    }
}

#[test]
fn test_stch_encrypted_on_encrypted_group_call() {
    tetra_crypto::require_aie!(Tea2);
    // On an encrypted channel all stolen signalling is encrypted (TS 100 392-7 clause 6.7.1.3).
    // Group addressed signalling uses the CCK and the GSSI is concealed as GESI (clause 6.5.0).
    let (mut sched, state) = get_testing_slotter();
    setup_class3_group(&state, AieAlg::Tea2);
    open_test_circuit(&state, 2, 4);
    state.with_circuits(|c| c.update_circuit_with(1, |c| c.aie = Some(AieAlg::Tea2)));

    let sdu = "0101100111000011110000011111";
    let (pdu, block, ts) = steal_group_half_slot(&mut sched, sdu);
    assert_eq!(pdu.encryption_mode, 0b11, "encrypted with odd CCK-id");
    assert_eq!(pdu.addr.unwrap().ssi, aie::crypt::identity_encrypt(4321, &CCK), "GESI expected");

    let config = SharedConfig::from_parts(ComponentTest::get_default_test_config(StackMode::Bs));
    let gssi = TetraAddress {
        ssi_type: SsiType::Gssi,
        ssi: 4321,
    };
    let (eck, alg) = UmacAieHelper::new(config, state.clone()).get_eck(&gssi).unwrap();
    assert_eq!(alg, AieAlg::Tea2);
    let mut tm_sdu = BitBuffer::from_bitbuffer_pos(&block);
    assert_ne!(tm_sdu.peek_bits(sdu.len()), BitBuffer::from_bitstr(sdu).peek_bits(sdu.len()));
    aie::crypt::crypt(&mut tm_sdu, sdu.len(), alg, &eck, ts, false);
    tm_sdu.seek(0);
    assert!(tm_sdu.to_bitstr().starts_with(sdu), "SDU should decrypt with the group ECK");
}

#[test]
fn test_stch_clear_on_clear_call() {
    // On a clear channel, signalling related to the call stays clear, even if keys exist for
    // the addressee (TS 100 392-7 clause 6.7.1.3).
    let (mut sched, state) = get_testing_slotter();
    setup_class3_group(&state, AieAlg::Tea2);
    open_test_circuit(&state, 2, 4);

    let sdu = "0101100111000011110000011111";
    let (pdu, block, _) = steal_group_half_slot(&mut sched, sdu);
    assert_eq!(pdu.encryption_mode, 0);
    assert_eq!(pdu.addr.unwrap().ssi, 4321);
    assert!(BitBuffer::from_bitbuffer_pos(&block).to_bitstr().starts_with(sdu));
}

/// 274 bits of speech, two frames of 137 bits.
fn speech_bits() -> String {
    (0..274).map(|i| if (i * 7 + i / 3) % 5 < 2 { '1' } else { '0' }).collect()
}

/// Packs a bit string MSB first, as TMD-UNITDATA requests carry downlink speech.
fn pack_bits(bits: &str) -> Vec<u8> {
    let mut out = vec![0u8; bits.len().div_ceil(8)];
    for (i, b) in bits.bytes().enumerate() {
        out[i / 8] |= (b - b'0') << (7 - i % 8);
    }
    out
}

/// Schedules speech on the test circuit on ts 2 and returns the slot transmitted, together with
/// the group ECK and algorithm.
fn transmit_speech(encrypted: bool, steal: bool) -> (TmvUnitdataReqSlot, [u8; 10], AieAlg, TdmaTime) {
    let (mut sched, state) = get_testing_slotter();
    setup_class3_group(&state, AieAlg::Tea2);
    open_test_circuit(&state, 2, 4);
    if encrypted {
        state.with_circuits(|c| c.update_circuit_with(1, |c| c.aie = Some(AieAlg::Tea2)));
    }
    sched.dl_schedule_tmd(2, pack_bits(&speech_bits()));
    if steal {
        sched.dl_enqueue_stealing(2, stch_resource(), BitBuffer::from_bitstr("10110000"), None);
    }
    let ts = TdmaTime { h: 0, m: 1, f: 1, t: 2 };
    let slot = finalize_slot(&mut sched, ts);

    let config = SharedConfig::from_parts(ComponentTest::get_default_test_config(StackMode::Bs));
    let gssi = TetraAddress {
        ssi_type: SsiType::Gssi,
        ssi: 4321,
    };
    let (eck, alg) = UmacAieHelper::new(config, state).get_eck(&gssi).unwrap();
    (slot, eck, alg, ts)
}

#[test]
fn test_tch_encrypted_on_encrypted_call() {
    tetra_crypto::require_aie!(Tea2);
    // A full slot TCH/S is encrypted with KSS(0) to KSS(273) (TS 100 392-7 table 6.4), using the
    // CCK as all traffic addressed to the group (clause 6.5.0)
    let (slot, eck, alg, ts) = transmit_speech(true, false);
    let tch = slot.blk1.unwrap();
    assert_eq!(tch.logical_channel, LogicalChannel::TchS);
    let mut tch = tch.mac_block;
    tch.seek(0);
    assert_ne!(tch.to_bitstr(), speech_bits(), "speech should be encrypted");
    aie::crypt::crypt(&mut tch, 274, alg, &eck, ts, false);
    assert_eq!(tch.to_bitstr(), speech_bits());
}

#[test]
fn test_tch_half_slot_encrypted_after_steal() {
    tetra_crypto::require_aie!(Tea2);
    // With the first half slot stolen, speech frame A is discarded and frame B is encrypted with
    // KSS(216) to KSS(352) (TS 100 392-7 table 6.4)
    let (slot, eck, alg, ts) = transmit_speech(true, true);
    assert_eq!(slot.blk1.unwrap().logical_channel, LogicalChannel::Stch);
    let tch = slot.blk2.unwrap();
    assert_eq!(tch.logical_channel, LogicalChannel::TchS);
    let mut tch = tch.mac_block;
    tch.seek(0);
    let sent = tch.to_bitstr();
    assert_eq!(&sent[..137], "0".repeat(137), "frame A must not be sent in clear");
    assert_ne!(&sent[137..], &speech_bits()[137..], "frame B should be encrypted");
    tch.seek(137);
    aie::crypt::crypt_kss(&mut tch, 137, alg, &eck, ts, false, 216);
    assert_eq!(&tch.to_bitstr()[137..], &speech_bits()[137..]);
}

#[test]
fn test_tch_clear_on_clear_call() {
    tetra_crypto::require_aie!(Tea2);
    for steal in [false, true] {
        let (slot, ..) = transmit_speech(false, steal);
        let tch = if steal { slot.blk2 } else { slot.blk1 }.unwrap();
        assert_eq!(tch.logical_channel, LogicalChannel::TchS);
        let mut tch = tch.mac_block;
        tch.seek(0);
        assert_eq!(tch.to_bitstr(), speech_bits());
    }
}
