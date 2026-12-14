mod common;

use tetra_config::bluestation_bs::{CircuitState, CircuitStreamDest, CircuitStreamSrc, StackMode, TetraCircuit};
use tetra_core::tetra_entities::TetraEntity;
use tetra_core::{AieAlg, BitBuffer, SecurityClass, SsiType, TdmaTime, TetraAddress, debug};
use tetra_crypto::components::aie::{
    self,
    keys::{Cck, Dck},
};
use tetra_entities::umac::subcomp::aie::UmacAieHelper;
use tetra_saps::PhyBlockNum;
use tetra_saps::control::enums::communication_type::CommunicationType;
use tetra_saps::lcmc::enums::alloc_type::ChanAllocType;
use tetra_saps::lcmc::enums::ul_dl_assignment::UlDlAssignment;
use tetra_saps::lcmc::fields::chan_alloc_req::CmceChanAllocReq;
use tetra_saps::lmm::LmmMleUnitdataReq;
use tetra_saps::tma::TmaUnitdataReq;
use tetra_saps::tmd::TmdCircuitDataInd;
use tetra_saps::tmv::{TmvUnitdataInd, enums::logical_chans::LogicalChannel};
use tetra_saps::{Layer2Service, Sap, SapMsg, SapMsgInner};

use crate::common::ComponentTest;

/// Builds an SCH/F block holding a single MAC-DATA PDU with the given length indication, carrying a
/// BL-UDATA with an MM-discriminated TL-SDU. Remaining bits are zero.
fn build_schf_mac_data(ssi: u32, length_ind: u8) -> SapMsg {
    let mut pdu = BitBuffer::new(268);
    pdu.write_bits(0, 2); // MAC PDU type: MAC-DATA
    pdu.write_bits(0, 1); // Fill bit indication
    pdu.write_bits(0, 1); // Encrypted flag
    pdu.write_bits(0, 2); // Address type: SSI
    pdu.write_bits(ssi as u64, 24);
    pdu.write_bits(0, 1); // Length indication follows
    pdu.write_bits(length_ind as u64, 6);
    pdu.write_bits(0b0010, 4); // LLC: BL-UDATA without FCS
    pdu.write_bits(0b001, 3); // MLE protocol discriminator: MM
    pdu.seek(0);

    SapMsg {
        sap: Sap::TmvSap,
        src: TetraEntity::Lmac,
        dest: TetraEntity::Umac,
        msg: SapMsgInner::TmvUnitdataInd(TmvUnitdataInd {
            pdu,
            block_num: PhyBlockNum::Both,
            logical_channel: LogicalChannel::SchF,
            crc_pass: Some(true),
            scrambling_code: 864282631,
        }),
    }
}

fn run_mac_data_to_mm(length_ind: u8) -> usize {
    let dltime = TdmaTime::default().add_timeslots(2);
    let mut test = ComponentTest::new(StackMode::Bs, Some(dltime));
    test.populate_entities(vec![TetraEntity::Umac, TetraEntity::Llc, TetraEntity::Mle], vec![TetraEntity::Mm]);
    test.submit_message(build_schf_mac_data(1234, length_ind));
    test.run_stack(Some(1));
    test.dump_sinks().len()
}

#[test]
fn test_in_mac_data_reserved_length_ind_is_discarded() {
    // Table 21.46: 0b000001 and 0b111001..=0b111100 are reserved, 0b111101 is only defined on QAM
    debug::setup_logging_verbose();
    for length_ind in [0b000001, 0b111001, 0b111010, 0b111011, 0b111100, 0b111101] {
        assert_eq!(
            run_mac_data_to_mm(length_ind),
            0,
            "length_ind {:#08b} must be discarded",
            length_ind
        );
    }
}

#[test]
fn test_in_mac_data_max_length_ind_is_delivered() {
    // 0b111000 is the highest defined length indication; it exceeds SCH/F and is truncated to the slot
    debug::setup_logging_verbose();
    assert_eq!(run_mac_data_to_mm(0b111000), 1);
}

fn build_stealing_req(sdu_len: usize) -> SapMsg {
    let mut timeslots = [false; 4];
    timeslots[1] = true;
    SapMsg {
        sap: Sap::TmaSap,
        src: TetraEntity::Llc,
        dest: TetraEntity::Umac,
        msg: SapMsgInner::TmaUnitdataReq(TmaUnitdataReq {
            req_handle: 0,
            pdu: BitBuffer::new(sdu_len),
            main_address: TetraAddress {
                ssi_type: SsiType::Issi,
                ssi: 1234,
            },
            endpoint_id: 0,
            stealing_permission: true,
            subscriber_class: 0,
            air_interface_encryption: None,
            stealing_repeats_flag: None,
            data_category: None,
            chan_alloc: Some(CmceChanAllocReq {
                usage: None,
                carrier: None,
                timeslots,
                alloc_type: ChanAllocType::Replace,
                ul_dl_assigned: UlDlAssignment::Both,
            }),
            tx_reporter: None,
        }),
    }
}

#[test]
fn test_out_stealing_sdu_sizes() {
    // A MAC-RESOURCE header with an SSI and no optional elements is 43 bits, so SDUs of 78..=81 bits
    // fill the 124 bit STCH half slot exactly or need their length indication rounded past its end.
    // Larger SDUs use legal frame-18 SACCH fragmentation, never cross-slot STCH.
    debug::setup_logging_verbose();
    for sdu_len in [0, 77, 78, 79, 80, 81, 82, 200, 225, 226] {
        let dltime = TdmaTime::default().add_timeslots(2);
        let mut test = ComponentTest::new(StackMode::Bs, Some(dltime));
        test.populate_entities(vec![TetraEntity::Umac], vec![TetraEntity::Lmac]);
        setup_call_on_ts2(&test, None);
        test.submit_message(build_stealing_req(sdu_len));
        test.run_stack(Some(160));
        let mut blocks = test.dump_sinks().into_iter().filter_map(|message| {
            let SapMsgInner::TmvUnitdataReq(slot) = message.msg else {
                return None;
            };
            if slot.ts.t != 2 {
                return None;
            }
            if sdu_len <= 81 {
                let block = slot.blk1.filter(|block| block.logical_channel == LogicalChannel::Stch)?;
                assert_ne!(slot.ts.f, 18);
                Some(block.mac_block)
            } else if slot.ts.f == 18 {
                let first = slot.blk1.unwrap();
                if first.logical_channel == LogicalChannel::Bsch {
                    Some(slot.blk2.filter(|block| block.logical_channel == LogicalChannel::SchHd)?.mac_block)
                } else {
                    assert!(matches!(first.logical_channel, LogicalChannel::SchHd | LogicalChannel::SchF));
                    Some(first.mac_block)
                }
            } else {
                assert_ne!(slot.blk1.unwrap().logical_channel, LogicalChannel::Stch);
                None
            }
        });
        let mut first = blocks.next().expect("signalling must stay on the assigned channel");
        first.seek(0);
        let resource = tetra_pdus::umac::pdus::mac_resource::MacResource::from_bitbuf(&mut first).unwrap();
        assert_eq!(resource.length_ind == 0b111111, sdu_len > 225);
        assert!(
            !resource.random_access_flag,
            "unsolicited signalling must not acknowledge random access"
        );
    }
}

#[test]
fn frame_18_random_access_is_acknowledged_during_an_active_over() {
    use tetra_pdus::cmce::{
        fields::dtmf::{Dtmf, DtmfField},
        pdus::u_info::UInfo,
    };
    use tetra_pdus::llc::pdus::{bl_ack::BlAck, bl_data::BlData};
    use tetra_pdus::umac::{
        pdus::{access_assign_fr18::AccessAssignFr18, mac_access::MacAccess, mac_resource::MacResource},
        structs::base_frame_length::BaseFrameLength,
    };

    for ack_only in [false, true] {
        let access_time = TdmaTime { h: 0, m: 2, f: 18, t: 2 };
        let mut test = ComponentTest::new(StackMode::Bs, Some(access_time.add_timeslots(-1)));
        test.populate_entities(vec![TetraEntity::Umac, TetraEntity::Llc], vec![TetraEntity::Lmac, TetraEntity::Mle]);
        setup_call_on_ts2(&test, None);
        let sender = if ack_only { TALKER + 1 } else { TALKER };
        if ack_only {
            test.state.with_circuits(|circuits| {
                circuits.update_circuit_with(1, |call| {
                    call.comm_type = CommunicationType::P2p;
                    call.callee = sender;
                });
            });
        }

        test.run_stack(Some(1));
        let mut access_bits = test
            .dump_sinks()
            .into_iter()
            .find_map(|message| match message.msg {
                SapMsgInner::TmvUnitdataReq(slot) if slot.ts == access_time => Some(slot.bbk.unwrap().mac_block),
                _ => None,
            })
            .expect("frame18 AACH");
        let AccessAssignFr18::UplinkCommonAndAssigned { access_field_1, .. } = AccessAssignFr18::from_bitbuf(&mut access_bits).unwrap()
        else {
            panic!("an assigned listener must not transmit its ACK against Common-only access rights");
        };
        assert_eq!(access_field_1.base_frame_len, BaseFrameLength::Subslots2);
        let receive_time = access_time.add_timeslots(2);
        test.run_stack(Some(receive_time.diff(test.state.get_dl_time()) as usize));
        test.dump_sinks();

        let mut pdu = BitBuffer::new(92);
        MacAccess {
            fill_bits: true,
            encrypted: false,
            addr: Some(TetraAddress::new(sender, SsiType::Issi)),
            event_label: None,
            length_ind: None,
            frag_flag: None,
            reservation_req: None,
        }
        .to_bitbuf(&mut pdu);
        if ack_only {
            BlAck { has_fcs: false, nr: 0 }.to_bitbuf(&mut pdu);
        } else {
            BlData { has_fcs: false, ns: 0 }.to_bitbuf(&mut pdu);
            pdu.write_bits(2, 3);
            UInfo {
                call_identifier: 1,
                poll_response: false,
                modify: None,
                dtmf: Some(Dtmf::Start(b"5".to_vec()).to_field().unwrap()),
                facility: None,
                proprietary: None,
            }
            .to_bitbuf(&mut pdu)
            .unwrap();
        }
        pdu.write_bit(1); // Fill-bit delimiter; the rest of the block is zero.
        pdu.seek(0);
        test.submit_message(SapMsg {
            sap: Sap::TmvSap,
            src: TetraEntity::Lmac,
            dest: TetraEntity::Umac,
            msg: SapMsgInner::TmvUnitdataInd(TmvUnitdataInd {
                pdu,
                block_num: PhyBlockNum::Block1,
                logical_channel: LogicalChannel::SchHu,
                crc_pass: Some(true),
                scrambling_code: 0,
            }),
        });
        test.run_stack(Some(12));
        let acknowledgements = test
            .dump_sinks()
            .into_iter()
            .filter_map(|msg| {
                let SapMsgInner::TmvUnitdataReq(slot) = msg.msg else { return None };
                if slot.ts.t != 2 {
                    return None;
                }
                let mut bits = slot.blk1.filter(|block| block.logical_channel == LogicalChannel::Stch)?.mac_block;
                bits.seek(0);
                let resource = MacResource::from_bitbuf(&mut bits).unwrap();
                (resource.random_access_flag && resource.addr.is_some_and(|addr| addr.ssi == sender)).then_some(())
            })
            .count();
        assert_eq!(
            acknowledgements, 1,
            "MAC-ACCESS needs acknowledgement, including ack_only={ack_only}"
        );
    }
}

#[test]
fn individual_stch_acknowledges_only_a_matching_pending_random_access() {
    for (pending, expected) in [(None, false), (Some(1234), true), (Some(5678), false)] {
        let mut test = ComponentTest::new(StackMode::Bs, None);
        test.populate_entities(vec![TetraEntity::Umac], vec![TetraEntity::Lmac]);
        setup_call_on_ts2(&test, None);
        if let Some(issi) = pending {
            let umac = test
                .router
                .get_entity(TetraEntity::Umac)
                .unwrap()
                .as_any_mut()
                .downcast_mut::<tetra_entities::umac::umac_bs::UmacBs>()
                .unwrap();
            umac.channel_scheduler
                .dl_enqueue_random_access_ack(2, TetraAddress::new(issi, SsiType::Issi));
        }
        test.submit_message(build_stealing_req(40));
        test.deliver_all_messages();
        test.run_stack(Some(8));
        let mut block = test
            .dump_sinks()
            .into_iter()
            .find_map(|message| {
                let SapMsgInner::TmvUnitdataReq(slot) = message.msg else {
                    return None;
                };
                slot.blk1
                    .filter(|block| block.logical_channel == LogicalChannel::Stch)
                    .map(|block| block.mac_block)
            })
            .unwrap();
        block.seek(0);
        let resource = tetra_pdus::umac::pdus::mac_resource::MacResource::from_bitbuf(&mut block).unwrap();
        assert_eq!(resource.random_access_flag, expected);
    }
}

#[test]
fn channel_allocation_assigns_every_frame18_for_transmitting_parties() {
    let mut test = ComponentTest::new(StackMode::Bs, None);
    test.populate_entities(vec![TetraEntity::Umac], vec![TetraEntity::Lmac]);
    let mut request = build_stealing_req(0);
    if let SapMsgInner::TmaUnitdataReq(req) = &mut request.msg {
        req.stealing_permission = false;
        req.chan_alloc.as_mut().unwrap().usage = Some(4);
    }
    test.submit_message(request);
    test.run_stack(Some(8));
    let allocation = test
        .dump_sinks()
        .into_iter()
        .find_map(|message| {
            let SapMsgInner::TmvUnitdataReq(slot) = message.msg else {
                return None;
            };
            let mut block = slot.blk1.filter(|block| block.logical_channel == LogicalChannel::SchF)?.mac_block;
            block.seek(0);
            tetra_pdus::umac::pdus::mac_resource::MacResource::from_bitbuf(&mut block)
                .ok()?
                .chan_alloc_element
        })
        .unwrap();
    assert_eq!(allocation.mon_pattern, 3, "ETSI21.5.2: all three patterns cover STCH and frame18");
    assert_eq!(allocation.frame18_mon_pattern, None);
}

#[test]
fn active_over_reservation_request_never_grants_a_speech_slot() {
    use tetra_entities::umac::umac_bs::UmacBs;
    use tetra_pdus::umac::enums::{
        basic_slotgrant_cap_alloc::BasicSlotgrantCapAlloc, basic_slotgrant_granting_delay::BasicSlotgrantGrantingDelay,
    };
    use tetra_pdus::umac::{
        enums::reservation_requirement::ReservationRequirement,
        pdus::{mac_access::MacAccess, mac_resource::MacResource},
    };

    let mut test = ComponentTest::new(StackMode::Bs, Some(TdmaTime { h: 0, m: 2, f: 18, t: 4 }));
    test.populate_entities(vec![TetraEntity::Umac], vec![TetraEntity::Lmac, TetraEntity::Llc]);
    setup_call_on_ts2(&test, None);
    let mut pdu = BitBuffer::new(92);
    MacAccess {
        fill_bits: false,
        encrypted: false,
        addr: Some(TetraAddress::new(TALKER + 1, SsiType::Issi)),
        event_label: None,
        length_ind: None,
        frag_flag: Some(true),
        reservation_req: Some(ReservationRequirement::Req4Slots),
    }
    .to_bitbuf(&mut pdu);
    pdu.seek(0);
    test.submit_message(SapMsg {
        sap: Sap::TmvSap,
        src: TetraEntity::Lmac,
        dest: TetraEntity::Umac,
        msg: SapMsgInner::TmvUnitdataInd(TmvUnitdataInd {
            pdu,
            block_num: PhyBlockNum::Block1,
            logical_channel: LogicalChannel::SchHu,
            crc_pass: Some(true),
            scrambling_code: 0,
        }),
    });
    test.run_stack(Some(48));
    let grant = test
        .dump_sinks()
        .into_iter()
        .find_map(|message| {
            let SapMsgInner::TmvUnitdataReq(slot) = message.msg else {
                return None;
            };
            let mut block = slot.blk1.filter(|block| block.logical_channel == LogicalChannel::Stch)?.mac_block;
            block.seek(0);
            MacResource::from_bitbuf(&mut block).ok()?.slot_granting_element
        })
        .unwrap();
    assert_eq!(grant.capacity_allocation, BasicSlotgrantCapAlloc::Grant1Slot);
    assert_eq!(grant.granting_delay, BasicSlotgrantGrantingDelay::AllocStartsAtOpportunityInFr18);
    let umac = test
        .router
        .get_entity(TetraEntity::Umac)
        .unwrap()
        .as_any_mut()
        .downcast_mut::<UmacBs>()
        .unwrap();
    for frame in 1..18 {
        assert_eq!(
            umac.channel_scheduler.ul_get_slot_owner(
                TdmaTime {
                    h: 0,
                    m: 3,
                    f: frame,
                    t: 2
                },
                PhyBlockNum::Both
            ),
            None
        );
    }
    assert_eq!(
        umac.channel_scheduler
            .ul_get_slot_owner(TdmaTime { h: 0, m: 3, f: 18, t: 2 }, PhyBlockNum::Both),
        Some(TALKER + 1)
    );

    // Each non-final MAC-FRAG needs another grant; it has no reservation field.
    // A CLCH frame18 is skipped without losing the partial message.
    for multiframe in [3, 4] {
        let received_at = TdmaTime {
            h: 0,
            m: multiframe,
            f: 18,
            t: 4,
        };
        let ticks = received_at.diff(test.state.get_dl_time());
        test.run_stack(Some(ticks as usize));
        test.dump_sinks();
        let mut fragment = BitBuffer::new(268);
        tetra_pdus::umac::pdus::mac_frag_ul::MacFragUl { fill_bits: false }.to_bitbuf(&mut fragment);
        fragment.seek(0);
        test.submit_message(SapMsg {
            sap: Sap::TmvSap,
            src: TetraEntity::Lmac,
            dest: TetraEntity::Umac,
            msg: SapMsgInner::TmvUnitdataInd(TmvUnitdataInd {
                pdu: fragment,
                block_num: PhyBlockNum::Both,
                logical_channel: LogicalChannel::SchF,
                crc_pass: Some(true),
                scrambling_code: 0,
            }),
        });
        test.run_stack(Some(4));
        let umac = test
            .router
            .get_entity(TetraEntity::Umac)
            .unwrap()
            .as_any_mut()
            .downcast_mut::<UmacBs>()
            .unwrap();
        let target = TdmaTime {
            h: 0,
            m: multiframe + 1,
            f: 18,
            t: 2,
        };
        assert_eq!(
            umac.channel_scheduler.ul_get_slot_owner(target, PhyBlockNum::Both),
            (multiframe == 3).then_some(TALKER + 1)
        );
    }
    let after_clch = TdmaTime { h: 0, m: 6, f: 1, t: 4 };
    let ticks = after_clch.diff(test.state.get_dl_time());
    test.run_stack(Some(ticks as usize));
    let umac = test
        .router
        .get_entity(TetraEntity::Umac)
        .unwrap()
        .as_any_mut()
        .downcast_mut::<UmacBs>()
        .unwrap();
    assert_eq!(
        umac.channel_scheduler
            .ul_get_slot_owner(TdmaTime { h: 0, m: 6, f: 18, t: 2 }, PhyBlockNum::Both),
        Some(TALKER + 1)
    );
}

#[test]
fn test_in_fragmented_sch_hu_and_sch_f() {
    // Receive SCH/HU containing MAC-ACCESS with fragmentation start
    // Then receive SCH-F containing MAC-END (UL)
    debug::setup_logging_verbose();
    let test_vec1 = "00000000111111000001001111110111000100011001011100111000000011111100001000010000000000000000";
    let test_vec2 = "0110001110000000000010010000000000000000000000000100010000000000000000000000000110010000000000000000000000001000001000000111111000001001111110000000010000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000";
    let dltime_vec1 = TdmaTime::default().add_timeslots(2); // Downlink time: 0/1/1/3
    // let ultime_vec1 = dltime_vec1.add_timeslots(-2); // Uplink time: 0/1/1/1
    let test_prim1 = TmvUnitdataInd {
        pdu: BitBuffer::from_bitstr(test_vec1),
        block_num: PhyBlockNum::Block1,
        logical_channel: LogicalChannel::SchHu,
        crc_pass: Some(true),
        scrambling_code: 864282631,
    };
    let test_sapmsg1 = SapMsg {
        sap: Sap::TmvSap,
        src: TetraEntity::Lmac,
        dest: TetraEntity::Umac,
        msg: SapMsgInner::TmvUnitdataInd(test_prim1),
    };
    let test_prim2 = TmvUnitdataInd {
        pdu: BitBuffer::from_bitstr(test_vec2),
        block_num: PhyBlockNum::Both,
        logical_channel: LogicalChannel::SchF,
        crc_pass: Some(true),
        scrambling_code: 864282631,
    };
    let test_sapmsg2 = SapMsg {
        sap: Sap::TmvSap,
        src: TetraEntity::Lmac,
        dest: TetraEntity::Umac,
        msg: SapMsgInner::TmvUnitdataInd(test_prim2),
    };

    // Setup testing stack
    let mut test = ComponentTest::new(StackMode::Bs, Some(dltime_vec1));
    let components = vec![TetraEntity::Umac, TetraEntity::Llc, TetraEntity::Mle];
    let sinks: Vec<TetraEntity> = vec![
        // TetraEntity::Lmac, // Simply discard
        TetraEntity::Mm,
    ];
    test.populate_entities(components, sinks);

    // Submit and process message
    test.submit_message(test_sapmsg1);
    test.run_stack(Some(4));
    test.submit_message(test_sapmsg2);
    test.run_stack(Some(1));
    let sink_msgs = test.dump_sinks();

    // Evaluate results. We should have an MM message in the sink
    assert_eq!(sink_msgs.len(), 1);
    tracing::info!("We have the expected MM message, but full validation of result not implemented");
}

#[test]
fn test_in_fragmented_sch_hu_and_sch_hu() {
    // Receive SCH/HU containing MAC-ACCESS with fragmentation start
    // Then receive SCH-HU containing MAC-END-HU
    // Message ultimately contains CMCE SDS message
    debug::setup_logging_verbose();
    let test_vec1 = "00000000111110010001111101110111000000010010011110000010000001100010001001001111100001010100";
    let test_vec2 = "10011000000101000110000000000000000000000000000000000000000000000000111111111111110100000010";
    let dltime_vec1 = TdmaTime::default().add_timeslots(2); // Downlink time: 0/1/1/3
    // let ultime_vec1 = dltime_vec1.add_timeslots(-2); // Uplink time: 0/1/1/1
    let test_prim1 = TmvUnitdataInd {
        pdu: BitBuffer::from_bitstr(test_vec1),
        block_num: PhyBlockNum::Block1,
        logical_channel: LogicalChannel::SchHu,
        crc_pass: Some(true),
        scrambling_code: 864282631,
    };
    let test_sapmsg1 = SapMsg {
        sap: Sap::TmvSap,
        src: TetraEntity::Lmac,
        dest: TetraEntity::Umac,
        msg: SapMsgInner::TmvUnitdataInd(test_prim1),
    };
    let test_prim2 = TmvUnitdataInd {
        pdu: BitBuffer::from_bitstr(test_vec2),
        block_num: PhyBlockNum::Block1,
        logical_channel: LogicalChannel::SchHu,
        crc_pass: Some(true),
        scrambling_code: 864282631,
    };
    let test_sapmsg2 = SapMsg {
        sap: Sap::TmvSap,
        src: TetraEntity::Lmac,
        dest: TetraEntity::Umac,
        msg: SapMsgInner::TmvUnitdataInd(test_prim2),
    };

    // Setup testing stack. The sender must be registered for MLE to pass its SDS on.
    let mut test = ComponentTest::new(StackMode::Bs, Some(dltime_vec1));
    let components = vec![TetraEntity::Umac, TetraEntity::Llc, TetraEntity::Mle];
    let sinks: Vec<TetraEntity> = vec![
        // TetraEntity::Lmac, // Simply discard
        TetraEntity::Cmce,
    ];
    test.populate_entities(components, sinks);
    test.state.with_subscribers(|s| s.register(2040814, None, None));

    // Submit and process message
    test.submit_message(test_sapmsg1);
    test.run_stack(Some(4));
    test.submit_message(test_sapmsg2);
    test.run_stack(Some(1));

    // Evaluate results. We should have an CMCE message in the sink
    let sink_msgs = test.dump_sinks();
    assert_eq!(sink_msgs.len(), 1);
    tracing::info!("We have the expected CMCE message, but full validation of result not implemented");
}

#[test]
fn test_out_fragmented_resource() {
    // Test for UMAC (and LLC/MLE)
    // The vector is an MM DAttachDetachGroupIdentityAcknowledgement which contains a lot of groups.
    // As it is very large, it needs to be fragmented at the MAC layer.
    debug::setup_logging_verbose();
    let test_vec = "10110011011100110100110001101011100000000000011101010011001110110100000000000111010100111111101101000000000001110101010000000011010000000000011101010100000010110100000000000111010101000001001101000000000001110101010000011011010000000000011101010100001000110100000000000111010101000010101101000000000001110101010000110011010000000000011101010100001110110100000000000111010101000100001101000000000001110101010001001011010000000000011101010100010100";
    let dltime_vec = TdmaTime::default().add_timeslots(2); // Downlink time: 0/1/1/3
    // let ultime_vec = dltime_vec.add_timeslots(-2); // Uplink time: 0/1/1/1
    let test_prim = LmmMleUnitdataReq {
        sdu: BitBuffer::from_bitstr(test_vec),
        handle: 0,
        address: TetraAddress {
            ssi_type: SsiType::Issi,
            ssi: 30128,
        },
        layer2service: Layer2Service::Acknowledged,
        stealing_permission: false,
        stealing_repeats_flag: false,
        aie_encryption: false,
        is_null_pdu: false,
        tx_reporter: None,
    };
    let test_sapmsg = SapMsg {
        sap: Sap::LmmSap,
        src: TetraEntity::Mm,
        dest: TetraEntity::Mle,
        msg: SapMsgInner::LmmMleUnitdataReq(test_prim),
    };

    // Setup testing stack
    let mut test = ComponentTest::new(StackMode::Bs, Some(dltime_vec));
    let components = vec![TetraEntity::Umac, TetraEntity::Llc, TetraEntity::Mle];
    let sinks: Vec<TetraEntity> = vec![TetraEntity::Lmac];
    test.populate_entities(components, sinks);

    // Submit and process message
    test.submit_message(test_sapmsg);
    test.run_stack(Some(8));

    tracing::info!("Validation of result not implemented");
}

const TALKER: u32 = 1234;
const PLAIN_SDU: &str =
    "0010010110011100001111000001111101010110011001100101010100111100001110000111100001111000011110000111100001111000011110000";

/// Class 3 cell with TALKER registered with a DCK, transmitting on a group call on ts 2.
fn setup_call_on_ts2(test: &ComponentTest, aie: Option<AieAlg>) {
    test.state.with_crypto_state(|cs| {
        cs.cck_set_current(Cck {
            cck_id: 1,
            key: [0x22; 10],
        });
        cs.class_switch(SecurityClass::Class3).unwrap();
    });
    test.state.with_subscribers(|s| {
        s.register(
            TALKER,
            Some(Dck {
                issi: TALKER,
                key: [0x33; 10],
            }),
            Some(AieAlg::Tea2),
        )
    });
    let circuit = TetraCircuit {
        call_id: 1,
        state: CircuitState::new_tx(),
        setup_retrans: Default::default(),
        has_alerted: false,
        hangtime_at_release: false,
        dl1_source: CircuitStreamDest::Local(Some(2)),
        ul1_source: CircuitStreamSrc::Local(Some(2)),
        usage_id: 4,
        dl2_source: None,
        ul2_source: None,
        usage2_id: None,
        is_duplex: false,
        hook_on_off: false,
        comm_type: CommunicationType::P2mp,
        floor: Some(TALKER),
        caller: TALKER,
        callee: 870000,
        is_local_origin: true,
        is_mobile_terminated: false,
        brew_origin_uuid: None,
        is_etee_encrypted: false,
        aie,
        t_start: TdmaTime::default(),
    };
    test.state.with_circuits(|c| c.put_circuit(circuit));
}

/// Receives a MAC-U-SIGNAL on the STCH of ts 2, as sent by TALKER with or without encryption, in
/// the given half slot. Returns the TM-SDU, sender and AIE indication passed to the LLC.
fn receive_mac_u_signal(encrypted_call: bool, block_num: PhyBlockNum) -> (String, u32, bool) {
    // The uplink block is handled two timeslots after it was sent on ts 2
    let dltime = TdmaTime { h: 0, m: 1, f: 1, t: 4 };
    let ul_time = dltime.add_timeslots(-2);
    let mut test = ComponentTest::new(StackMode::Bs, Some(dltime));
    test.populate_entities(vec![TetraEntity::Umac], vec![TetraEntity::Llc]);
    let aie = encrypted_call.then_some(AieAlg::Tea2);
    setup_call_on_ts2(&test, aie);

    let mut sdu = BitBuffer::from_bitstr(PLAIN_SDU);
    if encrypted_call {
        let talker = TetraAddress::new(TALKER, SsiType::Issi);
        let (eck, alg) = UmacAieHelper::new(test.config.clone(), test.state.clone())
            .get_eck(&talker)
            .unwrap();
        // The second half slot is encrypted with KSS(216) onwards (TS 100 392-7 table 6.4)
        let kss_offset = if block_num == PhyBlockNum::Block2 { 216 } else { 0 };
        aie::crypt::crypt_kss(&mut sdu, PLAIN_SDU.len(), alg, &eck, ul_time, true, kss_offset);
        sdu.seek(0);
        assert_ne!(sdu.to_bitstr(), PLAIN_SDU);
    }
    let mut pdu = BitBuffer::new(3 + PLAIN_SDU.len());
    pdu.write_bits(0b11, 2); // MAC PDU type: MAC-U-SIGNAL
    pdu.write_bits(0, 1); // Second half slot not stolen
    pdu.copy_bits(&mut sdu, PLAIN_SDU.len());
    pdu.seek(0);
    test.submit_message(SapMsg {
        sap: Sap::TmvSap,
        src: TetraEntity::Lmac,
        dest: TetraEntity::Umac,
        msg: SapMsgInner::TmvUnitdataInd(TmvUnitdataInd {
            pdu,
            block_num,
            logical_channel: LogicalChannel::Stch,
            crc_pass: Some(true),
            scrambling_code: 864282631,
        }),
    });
    test.run_stack(Some(1));

    let msgs = test.dump_sinks();
    let [msg] = msgs.as_slice() else {
        panic!("expected one TM-SDU for the LLC, got {:?}", msgs);
    };
    let SapMsgInner::TmaUnitdataInd(prim) = &msg.msg else {
        panic!("expected TMA-UNITDATA indication, got {:?}", msg);
    };
    assert_eq!(prim.endpoint_id, 2, "received on ts 2");
    (prim.pdu.as_ref().unwrap().to_bitstr(), prim.main_address.ssi, prim.aie_encryption)
}

#[test]
fn test_in_mac_u_signal_decrypted_on_encrypted_channel() {
    tetra_crypto::require_aie!(Tea2);
    // MAC-U-SIGNAL carries no encryption flag. On an encrypted channel its TM-SDU is protected
    // like the traffic, with the keys of the transmitting MS (TS 100 392-7 clause 6.7.1.3).
    debug::setup_logging_verbose();
    assert_eq!(
        receive_mac_u_signal(true, PhyBlockNum::Block1),
        (PLAIN_SDU.to_string(), TALKER, true)
    );
}

#[test]
fn test_in_mac_u_signal_decrypted_in_second_half_slot() {
    tetra_crypto::require_aie!(Tea2);
    debug::setup_logging_verbose();
    assert_eq!(
        receive_mac_u_signal(true, PhyBlockNum::Block2),
        (PLAIN_SDU.to_string(), TALKER, true)
    );
}

#[test]
fn test_in_mac_u_signal_clear_on_clear_channel() {
    debug::setup_logging_verbose();
    assert_eq!(
        receive_mac_u_signal(false, PhyBlockNum::Block1),
        (PLAIN_SDU.to_string(), TALKER, false)
    );
}

/// 274 bits of speech, two frames of 137 bits, one bit per byte as received from the LMAC.
fn speech_bits() -> Vec<u8> {
    (0..274).map(|i| u8::from((i * 7 + i / 3) % 5 < 2)).collect()
}

/// Receives speech from TALKER on the encrypted ts 2, which loops it back to the downlink.
/// Returns the TCH/S blocks transmitted on ts 2, decrypted with the downlink key of the call.
fn loop_back_encrypted_speech(talker_has_keys: bool) -> Vec<Vec<u8>> {
    let dltime = TdmaTime { h: 0, m: 1, f: 1, t: 4 };
    let ul_time = dltime.add_timeslots(-2);
    let mut test = ComponentTest::new(StackMode::Bs, Some(dltime));
    test.populate_entities(vec![TetraEntity::Umac], vec![TetraEntity::Lmac]);
    setup_call_on_ts2(&test, Some(AieAlg::Tea2));
    let helper = UmacAieHelper::new(test.config.clone(), test.state.clone());
    let slot = test.state.with_circuits(|c| c.mac_slot(2)).unwrap();

    // The MS encrypts its traffic with its own DCK (TS 100 392-7 clause 6.5.0)
    let (ul_eck, ul_alg) = helper.traffic_key_ul(&slot).unwrap();
    let mut data = speech_bits();
    let mut buf = BitBuffer::from_bitarr(&data);
    aie::crypt::crypt(&mut buf, 274, ul_alg, &ul_eck, ul_time, true);
    buf.seek(0);
    buf.to_bitarr(&mut data);
    assert_ne!(data, speech_bits());
    if !talker_has_keys {
        test.state.with_subscribers(|s| s.deregister(TALKER));
    }

    test.submit_message(SapMsg {
        sap: Sap::TmdSap,
        src: TetraEntity::Lmac,
        dest: TetraEntity::Umac,
        msg: SapMsgInner::TmdCircuitDataInd(TmdCircuitDataInd { ts: 2, data }),
    });
    test.run_stack(Some(12));

    // Traffic to the group is encrypted with the CCK
    let (dl_eck, dl_alg) = helper.traffic_key_dl(&slot).unwrap();
    test.dump_sinks()
        .into_iter()
        .filter_map(|msg| match msg.msg {
            SapMsgInner::TmvUnitdataReq(slot) if slot.ts.t == 2 => Some((slot.ts, slot.blk1?)),
            _ => None,
        })
        .filter(|(_, blk)| blk.logical_channel == LogicalChannel::TchS)
        .map(|(ts, blk)| {
            let mut tch = blk.mac_block;
            tch.seek(0);
            aie::crypt::crypt(&mut tch, 274, dl_alg, &dl_eck, ts, false);
            tch.seek(0);
            let mut bits = vec![0u8; 274];
            tch.to_bitarr(&mut bits);
            bits
        })
        .collect()
}

#[test]
fn test_traffic_decrypted_and_reencrypted_on_encrypted_channel() {
    tetra_crypto::require_aie!(Tea2);
    // Uplink speech is decrypted with the talker's DCK, and the loopback to the group is
    // encrypted with the CCK. Idle frames on the encrypted channel are encrypted as well.
    debug::setup_logging_verbose();
    let blocks = loop_back_encrypted_speech(true);
    assert!(blocks.len() >= 2, "expected TCH/S on ts 2, got {}", blocks.len());
    assert!(
        blocks.contains(&speech_bits()),
        "looped back speech should decrypt with the group key"
    );
    assert!(blocks.iter().all(|b| *b == speech_bits() || b.iter().all(|&bit| bit == 0)));
}

#[test]
fn test_traffic_discarded_without_talker_keys() {
    tetra_crypto::require_aie!(Tea2);
    // Undecipherable uplink traffic is not passed on, so only (encrypted) silence is sent
    debug::setup_logging_verbose();
    let blocks = loop_back_encrypted_speech(false);
    assert!(!blocks.is_empty(), "expected TCH/S on ts 2");
    assert!(blocks.iter().all(|b| b.iter().all(|&bit| bit == 0)));
}
