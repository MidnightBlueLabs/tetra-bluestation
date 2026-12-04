mod common;

use tetra_config::bluestation_bs::StackMode;
use tetra_config::bluestation_bs::{SharedConfig, StackState};
use tetra_core::tetra_entities::TetraEntity;
use tetra_core::{BitBuffer, TdmaTime, debug};
use tetra_entities::MessageRouter;
use tetra_entities::lmac::components::{errorcontrol, errorcontrol_params, scrambler};
use tetra_entities::lmac::{lmac_bs::LmacBs, lmac_ms::LmacMs};
use tetra_entities::mon::slot::{MonBurst, MonDirection, MonSlot};
use tetra_entities::mon::{MonRxSource, MonSink, MonitorDriver, PcapWriter, SdrMonSource};
use tetra_entities::phy::components::burst_consts::*;
use tetra_entities::phy::components::slotter;
use tetra_pdus::phy::traits::rxtx_dev::{RxBurstBits, RxSlotBits, RxTxDev, RxTxDevError, TxSlotBits};
use tetra_saps::SapMsgInner;
use tetra_saps::tmv::{TmvUnitdataInd, TmvUnitdataReq, enums::logical_chans::LogicalChannel};
use tetra_saps::tp::TpUnitdataInd;
use tetra_saps::{PhyBlockNum, PhyBlockType, TrainingSequence};

use crate::common::ComponentTest;
use crate::common::sink::Sink;

/// A fixed, distinguishable bit pattern of `len` bits (one bit per byte).
fn pattern(len: usize, seed: usize) -> Vec<u8> {
    (0..len).map(|i| ((i * 7 + seed) % 3 == 0) as u8).collect()
}

fn mon_router() -> MessageRouter {
    let config = SharedConfig::from_parts(ComponentTest::get_default_test_config(StackMode::Bs));
    let mut router = MessageRouter::new(config, StackState::new());
    router.register_entity(Box::new(Sink::new(TetraEntity::Lmac)));
    router
}

fn take_tp_inds(router: &mut MessageRouter) -> Vec<TpUnitdataInd> {
    let sink = router
        .get_entity(TetraEntity::Lmac)
        .unwrap()
        .as_any_mut()
        .downcast_mut::<Sink>()
        .unwrap();
    sink.take_msgqueue()
        .into_iter()
        .filter_map(|m| match m.msg {
            SapMsgInner::TpUnitdataInd(prim) => Some(prim),
            _ => None,
        })
        .collect()
}

fn bits_of(block: &BitBuffer) -> Vec<u8> {
    let mut b = block.clone();
    b.seek(0);
    let mut out = vec![0u8; b.get_len()];
    b.to_bitarr(&mut out);
    out
}

fn dl_slot(train: TrainingSequence, bits: Vec<u8>) -> MonSlot {
    MonSlot {
        carrier: 0,
        direction: MonDirection::Downlink,
        time: TdmaTime { h: 0, m: 1, f: 7, t: 1 },
        slot: MonBurst { train_type: train, bits },
        subslot1: MonBurst::default(),
        subslot2: MonBurst::default(),
    }
}

#[test]
fn test_dissect_sync_burst_round_trip() {
    debug::setup_logging_default(None);
    let blk1: [u8; SB_BLK1_BITS] = pattern(SB_BLK1_BITS, 1).try_into().unwrap();
    let bbk: [u8; SB_BBK_BITS] = pattern(SB_BBK_BITS, 2).try_into().unwrap();
    let blk2: [u8; SB_BLK2_BITS] = pattern(SB_BLK2_BITS, 3).try_into().unwrap();
    let burst = slotter::build_sdb(&blk1, &bbk, &blk2);

    let mut router = mon_router();
    tetra_entities::mon::dissect::dispatch_dl_slot(&mut router, &dl_slot(TrainingSequence::SyncTrainSeq, burst.to_vec()), 42);

    let inds = take_tp_inds(&mut router);
    assert_eq!(inds.len(), 3, "BBK + SB1 + SB2");
    assert_eq!(inds[0].block_type, PhyBlockType::BBK);
    assert_eq!(bits_of(&inds[0].block), bbk.to_vec());
    assert_eq!(inds[1].block_type, PhyBlockType::SB1);
    assert_eq!(inds[1].block_num, PhyBlockNum::Block1);
    assert_eq!(bits_of(&inds[1].block), blk1.to_vec());
    assert_eq!(inds[2].block_type, PhyBlockType::SB2);
    assert_eq!(bits_of(&inds[2].block), blk2.to_vec());
}

#[test]
fn test_dissect_ndb_full_slot_round_trip() {
    debug::setup_logging_default(None);
    let blk1: [u8; NDB_BLK_BITS] = pattern(NDB_BLK_BITS, 4).try_into().unwrap();
    let bbk: [u8; NDB_BBK_BITS] = pattern(NDB_BBK_BITS, 5).try_into().unwrap();
    let blk2: [u8; NDB_BLK_BITS] = pattern(NDB_BLK_BITS, 6).try_into().unwrap();
    let burst = slotter::build_ndb(TrainingSequence::NormalTrainSeq1, &blk1, &bbk, &blk2);

    let mut router = mon_router();
    tetra_entities::mon::dissect::dispatch_dl_slot(&mut router, &dl_slot(TrainingSequence::NormalTrainSeq1, burst.to_vec()), 42);

    let inds = take_tp_inds(&mut router);
    assert_eq!(inds.len(), 2, "BBK + one full block");
    assert_eq!(inds[0].block_type, PhyBlockType::BBK);
    assert_eq!(bits_of(&inds[0].block), bbk.to_vec());
    assert_eq!(inds[1].block_type, PhyBlockType::NDB);
    assert_eq!(inds[1].block_num, PhyBlockNum::Both);
    let mut expected = blk1.to_vec();
    expected.extend_from_slice(&blk2);
    assert_eq!(bits_of(&inds[1].block), expected);
}

#[test]
fn test_dissect_ndb_half_slots_round_trip() {
    debug::setup_logging_default(None);
    let blk1: [u8; NDB_BLK_BITS] = pattern(NDB_BLK_BITS, 7).try_into().unwrap();
    let bbk: [u8; NDB_BBK_BITS] = pattern(NDB_BBK_BITS, 8).try_into().unwrap();
    let blk2: [u8; NDB_BLK_BITS] = pattern(NDB_BLK_BITS, 9).try_into().unwrap();
    let burst = slotter::build_ndb(TrainingSequence::NormalTrainSeq2, &blk1, &bbk, &blk2);

    let mut router = mon_router();
    tetra_entities::mon::dissect::dispatch_dl_slot(&mut router, &dl_slot(TrainingSequence::NormalTrainSeq2, burst.to_vec()), 42);

    let inds = take_tp_inds(&mut router);
    assert_eq!(inds.len(), 3, "BBK + two half blocks");
    assert_eq!(bits_of(&inds[0].block), bbk.to_vec());
    assert_eq!(inds[1].block_num, PhyBlockNum::Block1);
    assert_eq!(bits_of(&inds[1].block), blk1.to_vec());
    assert_eq!(inds[2].block_num, PhyBlockNum::Block2);
    assert_eq!(bits_of(&inds[2].block), blk2.to_vec());
}

/// Yields pre-built batches of slots, standing in for the SDR.
struct VecSource(std::collections::VecDeque<Vec<MonSlot>>);

impl VecSource {
    /// One batch per slot, as each slot here has a distinct time.
    fn new(slots: &[&MonSlot]) -> Box<Self> {
        Box::new(Self(slots.iter().map(|s| vec![(*s).clone()]).collect()))
    }
}

impl MonRxSource for VecSource {
    fn next_batch(&mut self) -> std::io::Result<Option<Vec<MonSlot>>> {
        Ok(self.0.pop_front())
    }
}

#[test]
fn test_driver_dispatches_only_configured_directions() {
    debug::setup_logging_default(None);
    // Two downlink slots and an uplink slot with uplink decoding disabled: the downlink blocks
    // must reach the stack and the uplink slot must be skipped.

    let blk1: [u8; NDB_BLK_BITS] = pattern(NDB_BLK_BITS, 11).try_into().unwrap();
    let bbk: [u8; NDB_BBK_BITS] = pattern(NDB_BBK_BITS, 12).try_into().unwrap();
    let blk2: [u8; NDB_BLK_BITS] = pattern(NDB_BLK_BITS, 13).try_into().unwrap();
    let burst = slotter::build_ndb(TrainingSequence::NormalTrainSeq1, &blk1, &bbk, &blk2);

    let mut dl1 = dl_slot(TrainingSequence::NormalTrainSeq1, burst.to_vec());
    dl1.time = TdmaTime { h: 0, m: 1, f: 1, t: 1 };
    let mut ul = dl1.clone();
    ul.direction = MonDirection::Uplink;
    let mut dl2 = dl_slot(TrainingSequence::NormalTrainSeq1, burst.to_vec());
    dl2.time = TdmaTime { h: 0, m: 1, f: 1, t: 3 };

    let mut driver = MonitorDriver::new(VecSource::new(&[&dl1, &ul, &dl2]), 42).with_dl_router(mon_router());
    driver.run(None).unwrap();

    let inds = take_tp_inds(driver.dl_router_mut().unwrap());
    // Two downlink slots, each BBK + one full block; no UL router was configured.
    assert_eq!(inds.len(), 4);
    assert_eq!(inds[0].block_type, PhyBlockType::BBK);
    assert_eq!(bits_of(&inds[0].block), bbk.to_vec());
    assert_eq!(inds[1].block_type, PhyBlockType::NDB);
    assert_eq!(inds[2].block_type, PhyBlockType::BBK);
    assert_eq!(inds[3].block_type, PhyBlockType::NDB);
}

fn ul_burst(train: TrainingSequence, block: &[u8]) -> MonBurst {
    let (len, half, offset1, offset2) = if train == TrainingSequence::ExtendedTrainSeq {
        (CUB_BITS, CUB_BLK_BITS, CUB_BLK1_OFFSET, CUB_BLK2_OFFSET)
    } else {
        (NUB_BITS, NUB_BLK_BITS, NUB_BLK1_OFFSET, NUB_BLK2_OFFSET)
    };
    assert_eq!(block.len(), half * 2);
    let mut bits = vec![0; len];
    bits[offset1..offset1 + half].copy_from_slice(&block[..half]);
    bits[offset2..offset2 + half].copy_from_slice(&block[half..]);
    MonBurst { train_type: train, bits }
}

#[test]
fn test_ul_dissection_full_split_and_independent_subslots() {
    let mut slot = dl_slot(TrainingSequence::NotFound, vec![]);
    slot.direction = MonDirection::Uplink;
    let control1 = pattern(CUB_BLK_BITS * 2, 1);
    let control2 = pattern(CUB_BLK_BITS * 2, 2);
    slot.subslot1 = ul_burst(TrainingSequence::ExtendedTrainSeq, &control1);
    slot.subslot2 = ul_burst(TrainingSequence::ExtendedTrainSeq, &control2);
    let mut router = mon_router();
    tetra_entities::mon::dissect::dispatch_ul_slot(&mut router, &slot);
    let inds = take_tp_inds(&mut router);
    assert_eq!(inds.len(), 2);
    assert_eq!(inds[0].block_num, PhyBlockNum::Block1);
    assert_eq!(inds[1].block_num, PhyBlockNum::Block2);
    assert_eq!(bits_of(&inds[0].block), control1);
    assert_eq!(bits_of(&inds[1].block), control2);

    let full = pattern(NUB_BLK_BITS * 2, 3);
    for train in [TrainingSequence::NormalTrainSeq1, TrainingSequence::NormalTrainSeq2] {
        slot.slot = ul_burst(train, &full);
        tetra_entities::mon::dissect::dispatch_ul_slot(&mut router, &slot);
        let inds = take_tp_inds(&mut router);
        if train == TrainingSequence::NormalTrainSeq1 {
            assert_eq!(inds.len(), 1, "full burst takes precedence over overlapping subslot detections");
            assert_eq!(inds[0].block_num, PhyBlockNum::Both);
            assert_eq!(bits_of(&inds[0].block), full);
        } else {
            assert_eq!(inds.len(), 2);
            assert_eq!(inds[0].block_num, PhyBlockNum::Block1);
            assert_eq!(inds[1].block_num, PhyBlockNum::Block2);
            assert_eq!(bits_of(&inds[0].block), full[..NUB_BLK_BITS]);
            assert_eq!(bits_of(&inds[1].block), full[NUB_BLK_BITS..]);
        }
    }

    // A malformed full slot must not hide valid control subslots or panic on slicing.
    slot.slot.bits.clear();
    tetra_entities::mon::dissect::dispatch_ul_slot(&mut router, &slot);
    assert_eq!(take_tp_inds(&mut router).len(), 2);
}

fn decode_router(config: &SharedConfig, uplink: bool) -> MessageRouter {
    let state = StackState::from_config(config.clone());
    let mut router = MessageRouter::new(config.clone(), state.clone());
    if uplink {
        router.register_entity(Box::new(LmacBs::new(config.clone(), state.clone())));
    } else {
        router.register_entity(Box::new(LmacMs::new(config.clone(), state.clone())));
    }
    router.register_entity(Box::new(Sink::new(TetraEntity::Umac)));
    router
}

fn take_decoded(router: &mut MessageRouter) -> Vec<TmvUnitdataInd> {
    router
        .get_entity(TetraEntity::Umac)
        .unwrap()
        .as_any_mut()
        .downcast_mut::<Sink>()
        .unwrap()
        .take_msgqueue()
        .into_iter()
        .filter_map(|msg| match msg.msg {
            SapMsgInner::TmvUnitdataInd(prim) => Some(prim),
            _ => None,
        })
        .collect()
}

fn encoded(lchan: LogicalChannel, code: u32, seed: usize) -> (Vec<u8>, Vec<u8>) {
    let payload = pattern(errorcontrol_params::get_params(lchan).type1_bits, seed);
    let block = errorcontrol::encode_cp(TmvUnitdataReq {
        mac_block: BitBuffer::from_bitarr(&payload),
        logical_channel: lchan,
        scrambling_code: code,
    });
    (payload, bits_of(&block))
}

#[test]
fn test_driver_decodes_payloads_through_both_lmacs() {
    let mut stack = ComponentTest::get_default_test_config(StackMode::Bs);
    stack.stack_mode = StackMode::Mon;
    let code = scrambler::tetra_scramb_get_init(stack.net.mcc, stack.net.mnc, stack.cell.colour_code);
    let config = SharedConfig::from_parts(stack);
    let (full_payload, full) = encoded(LogicalChannel::SchF, code, 1);
    let bbk = bits_of(&errorcontrol::encode_aach(BitBuffer::from_bitarr(&[0; 14]), code));
    let burst = slotter::build_ndb(
        TrainingSequence::NormalTrainSeq1,
        full[..NDB_BLK_BITS].try_into().unwrap(),
        bbk.as_slice().try_into().unwrap(),
        full[NDB_BLK_BITS..].try_into().unwrap(),
    );
    let dl = dl_slot(TrainingSequence::NormalTrainSeq1, burst.to_vec());
    let mut ul = dl.clone();
    ul.direction = MonDirection::Uplink;
    ul.time = dl.time.add_timeslots(-2);
    ul.slot = ul_burst(TrainingSequence::NormalTrainSeq1, &full);
    let (hu_payload1, hu1) = encoded(LogicalChannel::SchHu, code, 2);
    let (hu_payload2, hu2) = encoded(LogicalChannel::SchHu, code, 3);
    let mut control = ul.clone();
    control.time = ul.time.add_timeslots(9); // Empty slots are skipped.
    control.slot = MonBurst::default();
    control.subslot1 = ul_burst(TrainingSequence::ExtendedTrainSeq, &hu1);
    control.subslot2 = ul_burst(TrainingSequence::ExtendedTrainSeq, &hu2);

    let mut driver = MonitorDriver::new(VecSource::new(&[&dl, &ul, &control]), code)
        .with_dl_router(decode_router(&config, false))
        .with_ul_router(decode_router(&config, true));
    driver.run(None).unwrap();
    let dl = take_decoded(driver.dl_router_mut().unwrap());
    let ul = take_decoded(driver.ul_router_mut().unwrap());
    assert_eq!(dl.len(), 2, "AACH and SCH/F");
    assert_eq!(dl[0].crc_pass, None, "AACH has no CRC");
    assert_eq!(dl[1].logical_channel, LogicalChannel::SchF);
    assert_eq!(bits_of(&dl[1].pdu), full_payload);
    assert_eq!(dl[1].crc_pass, Some(true));
    assert_eq!(ul.len(), 3, "SCH/F and two independent SCH/HU blocks");
    assert_eq!(bits_of(&ul[0].pdu), full_payload);
    assert_eq!(bits_of(&ul[1].pdu), hu_payload1);
    assert_eq!(bits_of(&ul[2].pdu), hu_payload2);
    assert_eq!(ul[1].block_num, PhyBlockNum::Block1);
    assert_eq!(ul[2].block_num, PhyBlockNum::Block2);
    assert!(ul.iter().all(|p| p.crc_pass == Some(true)));
}

fn pcap_router(config: &SharedConfig, uplink: bool) -> MessageRouter {
    let state = StackState::from_config(config.clone());
    let mut router = MessageRouter::new(config.clone(), state.clone());
    if uplink {
        router.register_entity(Box::new(LmacBs::new(config.clone(), state)));
    } else {
        router.register_entity(Box::new(LmacMs::new(config.clone(), state)));
    }
    router.register_entity(Box::new(MonSink::new(TetraEntity::Umac)));
    router
}

/// A `TBSW` datagram, parsed at the offsets read by the Wireshark dissector.
#[derive(Debug, PartialEq)]
struct Tbsw {
    direction: u8,
    lchan: u8,
    block: u8,
    crc: u8,
    time: TdmaTime,
    scrambling_code: u32,
    bits: Vec<u8>,
}

fn read_pcap_tbsw(bytes: &[u8]) -> Vec<Tbsw> {
    use tetra_entities::mon::pcap::PCAP_PAYLOAD_OFFSET;
    let mut out = Vec::new();
    let mut pos = 24; // Global header
    while pos < bytes.len() {
        let incl_len = u32::from_le_bytes(bytes[pos + 8..pos + 12].try_into().unwrap()) as usize;
        let p = &bytes[pos + 16 + PCAP_PAYLOAD_OFFSET..pos + 16 + incl_len];
        pos += 16 + incl_len;
        assert_eq!(&p[..5], b"TBSW\x01");
        let bit_len = u16::from_be_bytes([p[19], p[20]]) as usize;
        assert_eq!(p.len(), 21 + bit_len);
        out.push(Tbsw {
            direction: p[5],
            lchan: p[6],
            block: p[7],
            crc: p[8],
            time: TdmaTime {
                h: u16::from_be_bytes([p[10], p[11]]),
                m: p[12],
                f: p[13],
                t: p[14],
            },
            scrambling_code: u32::from_be_bytes(p[15..19].try_into().unwrap()),
            bits: p[21..].iter().map(|c| c - b'0').collect(),
        });
    }
    out
}

#[test]
fn test_driver_writes_decoded_blocks_to_pcap() {
    debug::setup_logging_default(None);
    let mut stack = ComponentTest::get_default_test_config(StackMode::Bs);
    stack.stack_mode = StackMode::Mon;
    let code = scrambler::tetra_scramb_get_init(stack.net.mcc, stack.net.mnc, stack.cell.colour_code);
    let config = SharedConfig::from_parts(stack);

    let (full_payload, full) = encoded(LogicalChannel::SchF, code, 1);
    let aach = [1, 0, 1, 1, 0, 0, 1, 0, 0, 0, 1, 1, 0, 1];
    let bbk = bits_of(&errorcontrol::encode_aach(BitBuffer::from_bitarr(&aach), code));
    let burst = slotter::build_ndb(
        TrainingSequence::NormalTrainSeq1,
        full[..NDB_BLK_BITS].try_into().unwrap(),
        bbk.as_slice().try_into().unwrap(),
        full[NDB_BLK_BITS..].try_into().unwrap(),
    );
    let dl = dl_slot(TrainingSequence::NormalTrainSeq1, burst.to_vec());
    let mut ul = dl.clone();
    ul.direction = MonDirection::Uplink;
    ul.time = dl.time.add_timeslots(-2);
    ul.slot = ul_burst(TrainingSequence::NormalTrainSeq1, &full);
    let mut corrupt = ul.clone();
    corrupt.time = ul.time.add_timeslots(4);
    corrupt.slot = ul_burst(TrainingSequence::NormalTrainSeq1, &[0; NUB_BLK_BITS * 2]);

    let path = std::env::temp_dir().join(format!("tetra-mon-pcap-{}.pcap", std::process::id()));
    let mut driver = MonitorDriver::new(VecSource::new(&[&dl, &ul, &corrupt]), code)
        .with_dl_router(pcap_router(&config, false))
        .with_ul_router(pcap_router(&config, true))
        .with_pcap(PcapWriter::create(&path).unwrap());
    driver.run(None).unwrap();

    let records = read_pcap_tbsw(&std::fs::read(&path).unwrap());
    std::fs::remove_file(&path).unwrap();
    let rec = |direction, lchan, block, crc, time, bits: &[u8]| Tbsw {
        direction,
        lchan,
        block,
        crc,
        time,
        scrambling_code: code,
        bits: bits.to_vec(),
    };
    assert_eq!(
        records,
        [
            rec(0, 1, 255, 1, dl.time, &aach), // AACH has no CRC
            rec(0, 5, 0, 1, dl.time, &full_payload),
            rec(1, 5, 0, 1, ul.time, &full_payload),
            rec(1, 5, 0, 0, corrupt.time, &records[3].bits), // Failed CRC is retained
        ]
    );
}

#[test]
fn test_monitor_retains_crc_failures_and_unexpected_sync_slot() {
    let mut stack = ComponentTest::get_default_test_config(StackMode::Bs);
    stack.stack_mode = StackMode::Mon;
    let config = SharedConfig::from_parts(stack);
    let mut dl = dl_slot(TrainingSequence::NormalTrainSeq2, vec![0; NDB_BITS]);
    dl.time = TdmaTime { h: 0, m: 1, f: 18, t: 2 };
    assert!(dl.time.is_mandatory_bsch());
    let mut router = decode_router(&config, false);
    tetra_entities::mon::dissect::dispatch_dl_slot(&mut router, &dl, 42);
    let decoded = take_decoded(&mut router);
    assert_eq!(decoded.len(), 3);
    assert_eq!(decoded[1].crc_pass, Some(false));
    assert_eq!(decoded[2].crc_pass, Some(false));

    dl.direction = MonDirection::Uplink;
    dl.slot = ul_burst(TrainingSequence::NormalTrainSeq1, &[0; NUB_BLK_BITS * 2]);
    let mut router = decode_router(&config, true);
    tetra_entities::mon::dissect::dispatch_ul_slot(&mut router, &dl);
    let decoded = take_decoded(&mut router);
    assert_eq!(decoded.len(), 1);
    assert_eq!(decoded[0].crc_pass, Some(false));
}

#[test]
fn test_sdr_source_is_receive_only_and_preserves_uplink_subslots() {
    struct FakeSdr;
    impl RxTxDev for FakeSdr {
        fn rxtx_timeslot(&mut self, tx: &[TxSlotBits]) -> Result<Vec<Option<RxSlotBits<'_>>>, RxTxDevError> {
            assert!(tx.is_empty(), "monitor must never request transmit");
            Ok(vec![
                None, // No downlink burst this time; the next entry must still be uplink.
                Some(RxSlotBits {
                    time: TdmaTime { h: 0, m: 1, f: 7, t: 3 },
                    subslot1: RxBurstBits {
                        train_type: TrainingSequence::ExtendedTrainSeq,
                        bits: &[1, 0],
                    },
                    subslot2: RxBurstBits {
                        train_type: TrainingSequence::ExtendedTrainSeq,
                        bits: &[0, 1],
                    },
                    ..Default::default()
                }),
            ])
        }
    }
    let mut source = SdrMonSource::new(FakeSdr);
    let slots = source.next_batch().unwrap().unwrap();
    assert_eq!(slots.len(), 1);
    assert_eq!(slots[0].carrier, 0);
    assert_eq!(slots[0].direction, MonDirection::Uplink);
    assert_eq!(slots[0].time.t, 3);
    assert_eq!(slots[0].subslot1.bits, [1, 0]);
    assert_eq!(slots[0].subslot2.bits, [0, 1]);
}

#[test]
fn test_monitor_reports_source_errors() {
    struct FailedSource;
    impl MonRxSource for FailedSource {
        fn next_batch(&mut self) -> std::io::Result<Option<Vec<MonSlot>>> {
            Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "truncated capture"))
        }
    }
    let error = MonitorDriver::new(Box::new(FailedSource), 42).run(None).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::UnexpectedEof);
}

#[test]
fn test_cancellation_reaches_sdr_and_flushes_pcap() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    struct InterruptingSdr {
        calls: usize,
    }
    impl RxTxDev for InterruptingSdr {
        fn rxtx_timeslot(&mut self, _: &[TxSlotBits]) -> Result<Vec<Option<RxSlotBits<'_>>>, RxTxDevError> {
            panic!("monitor must use the interruptible receive path");
        }

        fn rxtx_timeslot_interruptible(
            &mut self,
            _: &[TxSlotBits],
            running: Option<&AtomicBool>,
        ) -> Result<Vec<Option<RxSlotBits<'_>>>, RxTxDevError> {
            let running = running.expect("stop flag must reach the SDR");
            self.calls += 1;
            if self.calls == 2 {
                // Simulate Ctrl+C while the monitor is inside the SDR call.
                running.store(false, Ordering::Relaxed);
                return Err(RxTxDevError::Cancelled);
            }
            Ok(vec![Some(RxSlotBits {
                slot: RxBurstBits {
                    train_type: TrainingSequence::NormalTrainSeq1,
                    bits: &[1, 0],
                },
                ..Default::default()
            })])
        }
    }

    let path = std::env::temp_dir().join(format!("tetra-mon-cancel-{}.pcap", std::process::id()));
    let running = Arc::new(AtomicBool::new(true));
    let mut driver =
        MonitorDriver::new(Box::new(SdrMonSource::new(InterruptingSdr { calls: 0 })), 42).with_pcap(PcapWriter::create(&path).unwrap());
    driver.run(Some(running)).expect("cancellation is a normal exit");
    // Read while the driver still owns the writer: run() must have flushed the pcap header.
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(bytes.len(), 24, "pcap global header only; no decode stacks configured");
    assert_eq!(&bytes[..4], &0xA1B2_C3D4u32.to_le_bytes());
    std::fs::remove_file(path).unwrap();
}
