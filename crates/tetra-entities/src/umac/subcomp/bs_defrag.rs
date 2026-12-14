use std::collections::HashMap;

use tetra_core::{BitBuffer, TdmaTime, TetraAddress};

use crate::umac::subcomp::aie::UmacAieHelper;
use crate::umac::subcomp::bs_sched::MACSCHED_NUM_FRAMES;
use crate::umac::subcomp::defrag::{DefragBuffer, DefragBufferState};

const DEFRAG_BUF_MAX_LEN: usize = 4096;

/// Annex B T.202 fragmentation time-out, default 9 downlink signalling frames.
const T202_FRAMES: i32 = 9;

/// Clause 23.4.3.1.2 iii): the BS discards a partially reconstructed TM-SDU once T.202 has elapsed since
/// the last slot granted to the MS. A granted slot may lie up to the scheduler horizon after the last
/// received fragment, so we count T.202 from the end of that horizon.
const DEFRAG_TS_BEFORE_TIMEOUT: i32 = (MACSCHED_NUM_FRAMES as i32 + T202_FRAMES) * 4;

/// Defragmenter suitable for BS use
/// Maintains a set of DefragBuffers per timeslot, indexed by SSI.
/// This allows multiple MSes to send fragmented data in the same timeslot.
pub struct UmacBsDefrag {
    pub buffers: [HashMap<u32, DefragBuffer>; 4],
}

impl UmacBsDefrag {
    pub fn new() -> Self {
        Self {
            buffers: [HashMap::new(), HashMap::new(), HashMap::new(), HashMap::new()],
        }
    }

    pub fn reset(&mut self) {
        for map in &mut self.buffers {
            map.clear();
        }
    }

    /// Discards partially reconstructed TM-SDUs whose last fragment was received more than
    /// DEFRAG_TS_BEFORE_TIMEOUT timeslots before `t`. `t` is in the same (uplink) time base as the
    /// fragment timestamps passed to insert_first/insert_next.
    pub fn age_buffers(&mut self, t: TdmaTime) {
        self.age_buffers_on_channels(t, |_| false);
    }

    /// T.202 counts signalling opportunities, not traffic frames (23.4.2.1.5 b).
    pub fn age_buffers_on_channels(&mut self, t: TdmaTime, sacch: impl Fn(u8) -> bool) {
        for (index, map) in self.buffers.iter_mut().enumerate() {
            let timeout = if sacch((index + 1) as u8) {
                (1 + T202_FRAMES) * 18 * 4
            } else {
                DEFRAG_TS_BEFORE_TIMEOUT
            };
            map.retain(|ssi, buffer| {
                if buffer.state != DefragBufferState::Active {
                    return false;
                }
                if t.diff(buffer.t_last) > timeout {
                    tracing::info!(
                        "defrag_buffer for ts {} ssi {} timed out after {} fragments, discarding",
                        buffer.t_last.t,
                        ssi,
                        buffer.num_frags
                    );
                    return false;
                }
                true
            });
        }
    }

    /// Inserts a first fragment into a fragbuffer. The fragment must already be decrypted, and `addr`
    /// resolved to the ISSI. `encrypted` applies to all subsequent fragments.
    pub fn insert_first(&mut self, bitbuffer: &mut BitBuffer, t: TdmaTime, addr: TetraAddress, encrypted: bool) {
        // Check if buffer already exists for this ssi/timeslot
        // Remove and discard, if so.
        let ts = (t.t - 1) as usize;
        let ssi = addr.ssi;
        let mut buf = if let Some(mut buf) = self.buffers[ts].remove(&ssi) {
            tracing::warn!("defrag_buffer for ts {} ssi {} in not inactive (state: {:?})", t.t, ssi, buf.state);
            buf.reset();
            buf
        } else {
            DefragBuffer::new()
        };

        // Initialize target buffer
        buf.state = DefragBufferState::Active;
        buf.addr = addr;
        buf.t_first = t;
        buf.t_last = t;
        buf.num_frags = 1;
        buf.encrypted = encrypted;

        // Copy the bitbuffer data from pos to end into our fragbuffer
        buf.buffer.copy_bits(bitbuffer, bitbuffer.get_len_remaining());

        tracing::debug!(
            "defrag_buffer for ts {} ssi: {}, t: {}-{}, frags: {}: {}",
            t.t,
            buf.addr.ssi,
            buf.t_first,
            buf.t_last,
            buf.num_frags,
            buf.buffer.dump_bin()
        );

        self.buffers[ts].insert(ssi, buf);
    }

    /// Inserts a subsequent fragment, decrypting it first if the first fragment was encrypted.
    pub fn insert_next(&mut self, bitbuffer: &mut BitBuffer, ssi: u32, t: TdmaTime, aie: &Option<UmacAieHelper>) {
        let ts = (t.t - 1) as usize;
        let buf = match self.buffers[ts].get_mut(&ssi) {
            Some(b) => b,
            None => {
                tracing::warn!("defrag_buffer for ts {} ssi {} not found", t.t, ssi);
                return;
            }
        };

        if buf.state != DefragBufferState::Active {
            tracing::warn!("defrag_buffer for ts {} ssi {} not active", t.t, ssi);
            return;
        }

        if buf.buffer.get_len() + bitbuffer.get_len_remaining() > DEFRAG_BUF_MAX_LEN {
            tracing::warn!("defrag_buffer for ts {} ssi {} would exceed max len", t.t, ssi);
            buf.reset();
            return;
        }

        if buf.encrypted && aie.as_ref().and_then(|aie| aie.decrypt_ul_frag(ssi, bitbuffer, t, 0)).is_none() {
            tracing::warn!("defrag_buffer for ts {} ssi {} could not decrypt fragment, discarding", t.t, ssi);
            buf.reset();
            return;
        }

        buf.t_last = t;
        buf.num_frags += 1;

        // Copy the bitbuffer data from pos to end into our fragbuffer
        buf.buffer.copy_bits(bitbuffer, bitbuffer.get_len_remaining());

        tracing::debug!(
            "defrag_buffer for ts {} ssi: {}, t: {}-{}, frags: {}: {}",
            t.t,
            ssi,
            buf.t_first,
            buf.t_last,
            buf.num_frags,
            buf.buffer.dump_bin()
        );
    }

    /// Inserts the last fragment into a DefragBuffer, and returns the completed object
    pub fn insert_last(&mut self, bitbuffer: &mut BitBuffer, ssi: u32, t: TdmaTime, aie: &Option<UmacAieHelper>) -> Option<DefragBuffer> {
        // First, insert the last fragment, then reset buffer pos to start
        self.insert_next(bitbuffer, ssi, t, aie);

        // Now take the buffer out of the map. If the last fragment could not be appended
        // (buffer inactive or max length exceeded), there is no valid TM-SDU to return.
        let ts = (t.t - 1) as usize;
        let mut buf = match self.buffers[ts].remove(&ssi) {
            Some(b) => b,
            None => {
                tracing::warn!("defrag_buffer for ts {} ssi {} not found", t.t, ssi);
                return None;
            }
        };
        if buf.state != DefragBufferState::Active {
            tracing::warn!("defrag_buffer for ts {} ssi {} not active, discarding", t.t, ssi);
            return None;
        }

        // Update state to complete and return
        buf.state = DefragBufferState::Complete;
        buf.buffer.set_raw_pos(0);
        Some(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetra_core::{address::SsiType, bitbuffer::BitBuffer, debug};

    #[test]
    fn sacch_timeout_counts_frame18_opportunities_not_speech_frames() {
        let first = TdmaTime { h: 0, m: 2, f: 18, t: 2 };
        let mut defragger = UmacBsDefrag::new();
        start_buffer(&mut defragger, 1234, first);
        defragger.age_buffers_on_channels(first.add_timeslots(2 * 18 * 4), |slot| slot == 2);
        assert!(defragger.buffers[1].contains_key(&1234));
        defragger.age_buffers_on_channels(first.add_timeslots(11 * 18 * 4), |slot| slot == 2);
        assert!(!defragger.buffers[1].contains_key(&1234));
    }

    #[test]
    fn test_3_chunks() {
        debug::setup_logging_verbose();

        let ssi = 1234;
        let mut buf1 = BitBuffer::from_bitstr("000");
        let t1 = TdmaTime::default().add_timeslots(2); // UL time 0
        let mut buf2 = BitBuffer::from_bitstr("111");
        let t2 = t1.add_timeslots(4);
        let mut buf3 = BitBuffer::from_bitstr("0011");
        let t3 = t2.add_timeslots(4);

        let mut defragger = UmacBsDefrag::new();
        let addr = TetraAddress {
            ssi,
            ssi_type: SsiType::Issi,
        };
        defragger.insert_first(&mut buf1, t1, addr, false);
        defragger.insert_next(&mut buf2, ssi, t2, &None);
        let out = defragger.insert_last(&mut buf3, ssi, t3, &None).unwrap();
        assert_eq!(out.buffer.to_bitstr(), "0001110011");
        assert_eq!(out.buffer.get_pos(), 0);
    }

    fn start_buffer(defragger: &mut UmacBsDefrag, ssi: u32, t: TdmaTime) {
        let addr = TetraAddress {
            ssi,
            ssi_type: SsiType::Issi,
        };
        defragger.insert_first(&mut BitBuffer::from_bitstr("000"), t, addr, false);
    }

    #[test]
    fn test_aging_keeps_buffer_within_timeout() {
        debug::setup_logging_verbose();
        let ssi = 1234;
        let t1 = TdmaTime::default().add_timeslots(2);
        let mut defragger = UmacBsDefrag::new();
        start_buffer(&mut defragger, ssi, t1);

        defragger.age_buffers(t1.add_timeslots(DEFRAG_TS_BEFORE_TIMEOUT));
        let t2 = t1.add_timeslots(DEFRAG_TS_BEFORE_TIMEOUT);
        let out = defragger.insert_last(&mut BitBuffer::from_bitstr("11"), ssi, t2, &None).unwrap();
        assert_eq!(out.buffer.to_bitstr(), "00011");
    }

    #[test]
    fn test_aging_discards_stale_buffer() {
        debug::setup_logging_verbose();
        let ssi = 1234;
        let t1 = TdmaTime::default().add_timeslots(2);
        let mut defragger = UmacBsDefrag::new();
        start_buffer(&mut defragger, ssi, t1);

        let t2 = t1.add_timeslots(DEFRAG_TS_BEFORE_TIMEOUT + 4);
        defragger.age_buffers(t2);
        assert!(defragger.buffers[(t1.t - 1) as usize].is_empty());
        assert!(defragger.insert_last(&mut BitBuffer::from_bitstr("11"), ssi, t2, &None).is_none());
    }

    #[test]
    fn test_insert_last_on_overflowed_buffer_returns_none() {
        debug::setup_logging_verbose();
        let ssi = 1234;
        let t1 = TdmaTime::default().add_timeslots(2);
        let mut defragger = UmacBsDefrag::new();
        start_buffer(&mut defragger, ssi, t1);

        let mut too_long = BitBuffer::new(DEFRAG_BUF_MAX_LEN);
        assert!(defragger.insert_last(&mut too_long, ssi, t1.add_timeslots(4), &None).is_none());
    }

    #[test]
    fn test_3_chunks_encrypted() {
        tetra_crypto::require_aie!(Tea2);
        use crate::umac::subcomp::aie::tests::{class3_helper, issi_addr};
        use tetra_crypto::components::aie;
        debug::setup_logging_verbose();

        let (helper, _state) = class3_helper();
        let addr = issi_addr();
        let (eck, alg) = helper.get_eck(&addr).unwrap();
        let helper = Some(helper);

        // Encrypt each fragment with the keystream of its own slot, as the MS would
        let encrypt = |bits: &str, t: TdmaTime| {
            let mut buf = BitBuffer::from_bitstr(bits);
            let len = buf.get_len();
            aie::crypt::crypt(&mut buf, len, alg, &eck, t, true);
            buf.seek(0);
            buf
        };
        let t1 = TdmaTime { h: 0, m: 1, f: 1, t: 1 };
        let t2 = t1.add_timeslots(4);
        let t3 = t2.add_timeslots(4);

        let mut defragger = UmacBsDefrag::new();
        // First fragment is decrypted by the caller
        defragger.insert_first(&mut BitBuffer::from_bitstr("000"), t1, addr, true);
        defragger.insert_next(&mut encrypt("1110110", t2), addr.ssi, t2, &helper);
        let out = defragger.insert_last(&mut encrypt("0011", t3), addr.ssi, t3, &helper).unwrap();
        assert!(out.encrypted);
        assert_eq!(out.buffer.to_bitstr(), "00011101100011");
    }

    #[test]
    fn test_encrypted_buffer_discarded_without_key() {
        use crate::umac::subcomp::aie::tests::{class3_helper, issi_addr};
        debug::setup_logging_verbose();

        let (helper, state) = class3_helper();
        let addr = issi_addr();
        let t1 = TdmaTime { h: 0, m: 1, f: 1, t: 1 };

        let mut defragger = UmacBsDefrag::new();
        defragger.insert_first(&mut BitBuffer::from_bitstr("000"), t1, addr, true);
        state.with_subscribers(|s| s.deregister(addr.ssi));
        let t2 = t1.add_timeslots(4);
        assert!(
            defragger
                .insert_last(&mut BitBuffer::from_bitstr("11"), addr.ssi, t2, &Some(helper))
                .is_none()
        );
    }
}
