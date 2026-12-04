//! Decoded Type-1 blocks and their `TBSW` encoding for the BlueStation Wireshark dissector.
//!
//! A [`Type1Record`] is one block handed from the decode LMAC to the upper MAC (a
//! `TmvUnitdataInd`), together with the direction and time of the slot it was received in.
//! [`Type1Record::encode_tbsw`] produces the UDP payload understood by
//! `contrib/wireshark/bluestation_type1.lua`:
//!
//! | Offset | Size | Field                                                        |
//! |--------|------|--------------------------------------------------------------|
//! | 0      | 4    | Magic `TBSW`                                                 |
//! | 4      | 1    | Version (1)                                                  |
//! | 5      | 1    | Direction: 0 = downlink, 1 = uplink                          |
//! | 6      | 1    | Logical channel (see [`logical_channel_to_u8`])              |
//! | 7      | 1    | Block: 0 = both, 1 = block 1, 2 = block 2, 255 = undefined   |
//! | 8      | 1    | CRC pass (1 for channels without a CRC, such as AACH)        |
//! | 9      | 1    | Reserved (0)                                                 |
//! | 10     | 2    | Hyperframe, big endian                                       |
//! | 12     | 3    | Multiframe, frame, timeslot                                  |
//! | 15     | 4    | Scrambling code, big endian                                  |
//! | 19     | 2    | Number of bits, big endian                                   |
//! | 21     | n    | Type-1 bits, one ASCII `'0'`/`'1'` character per bit         |

use tetra_core::{BitBuffer, TdmaTime};
use tetra_saps::PhyBlockNum;
use tetra_saps::tmv::TmvUnitdataInd;
use tetra_saps::tmv::enums::logical_chans::LogicalChannel;

use super::slot::MonDirection;

pub const TBSW_MAGIC: &[u8; 4] = b"TBSW";
pub const TBSW_VERSION: u8 = 1;
pub const TBSW_HEADER_LEN: usize = 21;

/// One decoded Type-1 block, with the direction and slot time it was received in.
#[derive(Debug, Clone)]
pub struct Type1Record {
    pub direction: MonDirection,
    /// Slot time; for the uplink this is the uplink slot time.
    pub time: TdmaTime,
    pub logical_channel: LogicalChannel,
    pub block_num: PhyBlockNum,
    /// None for channels without a CRC (AACH).
    pub crc_pass: Option<bool>,
    pub scrambling_code: u32,
    pub bits: BitBuffer,
}

impl Type1Record {
    pub fn from_tmv_ind(direction: MonDirection, time: TdmaTime, prim: TmvUnitdataInd) -> Self {
        Self {
            direction,
            time,
            logical_channel: prim.logical_channel,
            block_num: prim.block_num,
            crc_pass: prim.crc_pass,
            scrambling_code: prim.scrambling_code,
            bits: prim.pdu,
        }
    }

    /// Encodes this record as a `TBSW` datagram payload.
    pub fn encode_tbsw(&self) -> Vec<u8> {
        let bitstr = self.bits.to_bitstr();
        // Type-1 blocks are at most a few hundred bits, far below the u16 length field.
        let bit_len = u16::try_from(bitstr.len()).expect("type-1 block exceeds u16 bits");

        let mut out = Vec::with_capacity(TBSW_HEADER_LEN + bitstr.len());
        out.extend_from_slice(TBSW_MAGIC);
        out.push(TBSW_VERSION);
        out.push(match self.direction {
            MonDirection::Downlink => 0,
            MonDirection::Uplink => 1,
        });
        out.push(logical_channel_to_u8(self.logical_channel));
        out.push(block_num_to_u8(self.block_num));
        out.push(u8::from(self.crc_pass.unwrap_or(true)));
        out.push(0);
        out.extend_from_slice(&self.time.h.to_be_bytes());
        out.extend_from_slice(&[self.time.m, self.time.f, self.time.t]);
        out.extend_from_slice(&self.scrambling_code.to_be_bytes());
        out.extend_from_slice(&bit_len.to_be_bytes());
        out.extend_from_slice(bitstr.as_bytes());
        out
    }
}

/// Logical channel codes used by the `TBSW` format.
pub fn logical_channel_to_u8(lchan: LogicalChannel) -> u8 {
    match lchan {
        LogicalChannel::Aach => 1,
        LogicalChannel::Bsch => 2,
        LogicalChannel::Bnch => 3,
        LogicalChannel::SchHd => 4,
        LogicalChannel::SchF => 5,
        LogicalChannel::Stch => 6,
        LogicalChannel::SchHu => 7,
        LogicalChannel::TchS => 8,
        LogicalChannel::Tch24 => 9,
        LogicalChannel::Tch48 => 10,
        LogicalChannel::Tch72 => 11,
        LogicalChannel::Blch => 12,
        LogicalChannel::Clch => 13,
    }
}

fn block_num_to_u8(block_num: PhyBlockNum) -> u8 {
    match block_num {
        PhyBlockNum::Both => 0,
        PhyBlockNum::Block1 => 1,
        PhyBlockNum::Block2 => 2,
        PhyBlockNum::Undefined => 255,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_encode_tbsw_layout() {
        let rec = Type1Record {
            direction: MonDirection::Uplink,
            time: TdmaTime {
                h: 0x1234,
                m: 56,
                f: 18,
                t: 3,
            },
            logical_channel: LogicalChannel::SchHu,
            block_num: PhyBlockNum::Block2,
            crc_pass: Some(false),
            scrambling_code: 0xDEADBEEF,
            bits: BitBuffer::from_bitstr("10110"),
        };
        let expected: &[u8] = &[
            b'T', b'B', b'S', b'W', 1, 1, 7, 2, 0, 0, 0x12, 0x34, 56, 18, 3, 0xDE, 0xAD, 0xBE, 0xEF, 0, 5, b'1', b'0', b'1', b'1', b'0',
        ];
        assert_eq!(rec.encode_tbsw(), expected);
    }

    #[test]
    fn test_encode_tbsw_without_crc_reports_pass() {
        let rec = Type1Record {
            direction: MonDirection::Downlink,
            time: TdmaTime::default(),
            logical_channel: LogicalChannel::Aach,
            block_num: PhyBlockNum::Undefined,
            crc_pass: None,
            scrambling_code: 0,
            bits: BitBuffer::from_bitstr("1"),
        };
        let out = rec.encode_tbsw();
        assert_eq!(&out[5..9], &[0, 1, 255, 1]);
    }
}
