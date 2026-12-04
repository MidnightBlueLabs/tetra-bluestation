//! Dissection of demodulated monitor slots into lower-MAC blocks.
//!
//! Mirrors the receive side of a PHY: a demodulated downlink burst is split into its blocks
//! (BBK/AACH, SYNC SB1/SB2, or the normal downlink blocks) and handed to the decode LMAC as
//! `TpUnitdataInd` primitives, exactly as a real PHY would. The bit layout matches
//! [`crate::phy::components::slotter`], so these are the inverse of `build_sdb` / `build_ndb`.

use tetra_core::BitBuffer;
use tetra_core::tetra_entities::TetraEntity;
use tetra_saps::tmv::TmvConfigureReq;
use tetra_saps::tp::TpUnitdataInd;
use tetra_saps::{BurstType, PhyBlockNum, PhyBlockType, TrainingSequence};
use tetra_saps::{Sap, SapMsg, SapMsgInner};

use crate::MessageRouter;
use crate::phy::components::burst_consts::*;

use super::slot::MonSlot;

/// Splits the downlink burst of `slot` into blocks and submits them to the decode stack in
/// `router`, which is expected to hold an MS-style LMAC. The slot time and scrambling code are
/// pushed first so the LMAC can place broadcast blocks and descramble control channels.
pub fn dispatch_dl_slot(router: &mut MessageRouter, slot: &MonSlot, scrambling_code: u32) {
    // Seed the decode LMAC with the recovered time and the cell scrambling code.
    router.submit_message(SapMsg {
        sap: Sap::TmvSap,
        src: TetraEntity::Umac,
        dest: TetraEntity::Lmac,
        msg: SapMsgInner::TmvConfigureReq(TmvConfigureReq {
            time: Some(slot.time),
            scrambling_code: Some(scrambling_code),
            ..Default::default()
        }),
    });

    let burst = &slot.slot;
    let bits = &burst.bits;
    match burst.train_type {
        TrainingSequence::SyncTrainSeq if bits.len() >= SB_BLK2_OFFSET + SB_BLK2_BITS => {
            // Synchronization downlink burst: broadcast block, then SB1 (SYNC) and SB2 (BNCH).
            submit_block(
                router,
                BurstType::SDB,
                TrainingSequence::SyncTrainSeq,
                PhyBlockType::BBK,
                PhyBlockNum::Undefined,
                block_of(bits, SB_BBK_OFFSET, SB_BBK_BITS),
            );
            submit_block(
                router,
                BurstType::SDB,
                TrainingSequence::SyncTrainSeq,
                PhyBlockType::SB1,
                PhyBlockNum::Block1,
                block_of(bits, SB_BLK1_OFFSET, SB_BLK1_BITS),
            );
            submit_block(
                router,
                BurstType::SDB,
                TrainingSequence::SyncTrainSeq,
                PhyBlockType::SB2,
                PhyBlockNum::Block2,
                block_of(bits, SB_BLK2_OFFSET, SB_BLK2_BITS),
            );
        }
        train @ (TrainingSequence::NormalTrainSeq1 | TrainingSequence::NormalTrainSeq2) if bits.len() >= NDB_BLK2_OFFSET + NDB_BLK_BITS => {
            // Normal downlink burst: broadcast block spans two parts around the training sequence.
            let mut bbk = BitBuffer::new(NDB_BBK1_BITS + NDB_BBK2_BITS);
            bbk.copy_bits_from_bitarr(&bits[NDB_BBK1_OFFSET..NDB_BBK1_OFFSET + NDB_BBK1_BITS]);
            bbk.copy_bits_from_bitarr(&bits[NDB_BBK2_OFFSET..NDB_BBK2_OFFSET + NDB_BBK2_BITS]);
            bbk.seek(0);
            submit_block(router, BurstType::NDB, train, PhyBlockType::BBK, PhyBlockNum::Undefined, bbk);

            if train == TrainingSequence::NormalTrainSeq1 {
                // Full slot: the two half-blocks form one logical block.
                let mut full = BitBuffer::new(NDB_BLK_BITS * 2);
                full.copy_bits_from_bitarr(&bits[NDB_BLK1_OFFSET..NDB_BLK1_OFFSET + NDB_BLK_BITS]);
                full.copy_bits_from_bitarr(&bits[NDB_BLK2_OFFSET..NDB_BLK2_OFFSET + NDB_BLK_BITS]);
                full.seek(0);
                submit_block(router, BurstType::NDB, train, PhyBlockType::NDB, PhyBlockNum::Both, full);
            } else {
                // Two independent half slots.
                submit_block(
                    router,
                    BurstType::NDB,
                    train,
                    PhyBlockType::NDB,
                    PhyBlockNum::Block1,
                    block_of(bits, NDB_BLK1_OFFSET, NDB_BLK_BITS),
                );
                submit_block(
                    router,
                    BurstType::NDB,
                    train,
                    PhyBlockType::NDB,
                    PhyBlockNum::Block2,
                    block_of(bits, NDB_BLK2_OFFSET, NDB_BLK_BITS),
                );
            }
        }
        TrainingSequence::NotFound => {}
        other => {
            tracing::warn!(
                "dispatch_dl_slot: unexpected downlink training sequence {:?} ({} bits)",
                other,
                bits.len()
            );
        }
    }
    router.deliver_all_messages();
}

/// Split uplink normal and control bursts using the same layout and full-slot precedence as
/// `PhyBs`. Both control subslots are independent and must be delivered when no full burst exists.
pub fn dispatch_ul_slot(router: &mut MessageRouter, slot: &MonSlot) {
    // The demodulator has already applied the -2-slot UL offset. LmacBs expects DL time and
    // subtracts two itself. Tick also resets its per-burst state when slots without bursts are skipped.
    router.set_dl_time(slot.time.add_timeslots(2));
    router.tick_start();

    let burst = &slot.slot;
    let bits = &burst.bits;
    match burst.train_type {
        train @ (TrainingSequence::NormalTrainSeq1 | TrainingSequence::NormalTrainSeq2) if bits.len() == NUB_BITS => {
            if train == TrainingSequence::NormalTrainSeq1 {
                let mut full = BitBuffer::new(NUB_BLK_BITS * 2);
                full.copy_bits_from_bitarr(&bits[NUB_BLK1_OFFSET..NUB_BLK1_OFFSET + NUB_BLK_BITS]);
                full.copy_bits_from_bitarr(&bits[NUB_BLK2_OFFSET..NUB_BLK2_OFFSET + NUB_BLK_BITS]);
                full.seek(0);
                submit_block(router, BurstType::NUB, train, PhyBlockType::NUB, PhyBlockNum::Both, full);
            } else {
                submit_block(
                    router,
                    BurstType::NUB,
                    train,
                    PhyBlockType::NUB,
                    PhyBlockNum::Block1,
                    block_of(bits, NUB_BLK1_OFFSET, NUB_BLK_BITS),
                );
                submit_block(
                    router,
                    BurstType::NUB,
                    train,
                    PhyBlockType::NUB,
                    PhyBlockNum::Block2,
                    block_of(bits, NUB_BLK2_OFFSET, NUB_BLK_BITS),
                );
            }
        }
        _ => {
            if burst.is_present() {
                tracing::warn!("Unexpected uplink full-slot burst {:?} ({} bits)", burst.train_type, bits.len());
            }
            for (burst, num) in [(&slot.subslot1, PhyBlockNum::Block1), (&slot.subslot2, PhyBlockNum::Block2)] {
                if !burst.is_present() {
                    continue;
                }
                if burst.train_type != TrainingSequence::ExtendedTrainSeq || burst.bits.len() != CUB_BITS {
                    tracing::warn!("Unexpected uplink subslot {:?} ({} bits)", burst.train_type, burst.bits.len());
                    continue;
                }
                let mut block = BitBuffer::new(CUB_BLK_BITS * 2);
                block.copy_bits_from_bitarr(&burst.bits[CUB_BLK1_OFFSET..CUB_BLK1_OFFSET + CUB_BLK_BITS]);
                block.copy_bits_from_bitarr(&burst.bits[CUB_BLK2_OFFSET..CUB_BLK2_OFFSET + CUB_BLK_BITS]);
                block.seek(0);
                submit_block(router, BurstType::CUB, burst.train_type, PhyBlockType::SSN, num, block);
            }
        }
    }
    router.deliver_all_messages();
}

fn block_of(bits: &[u8], offset: usize, len: usize) -> BitBuffer {
    BitBuffer::from_bitarr(&bits[offset..offset + len])
}

fn submit_block(
    router: &mut MessageRouter,
    burst_type: BurstType,
    train_type: TrainingSequence,
    block_type: PhyBlockType,
    block_num: PhyBlockNum,
    block: BitBuffer,
) {
    router.submit_message(SapMsg {
        sap: Sap::TpSap,
        src: TetraEntity::Phy,
        dest: TetraEntity::Lmac,
        msg: SapMsgInner::TpUnitdataInd(TpUnitdataInd {
            train_type,
            burst_type,
            block_type,
            block_num,
            block,
        }),
    });
}
