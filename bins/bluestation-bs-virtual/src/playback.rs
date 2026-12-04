//! Voice playback: decodes the downlink voice Brew plays out towards the air interface, and
//! hands the audio to the mixer.
//!
//! Brew plays out one TCH/S block per TDMA frame on the timeslot of each call fed by the backend,
//! as a `TmdCircuitDataReq` to UMAC. Without a radio, this entity takes UMAC's place. A block is
//! 274 bits packed MSB-first: two 137-bit ACELP frames in codec order (B1..B137 each), as carried
//! in the Brew STE format, decoding to 2 × 240 samples (60 ms) at 8 kHz.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tetra_acelp::{Decoder, FRAME_BITS, FRAME_SAMPLES, FrameQuality, SpeechFrame};
use tetra_config::bluestation_bs::StackState;
use tetra_core::tetra_entities::TetraEntity;
use tetra_entities::{MessageQueue, TetraEntityTrait};
use tetra_saps::{SapMsg, SapMsgInner};

use crate::mixer::Mixer;

/// Bytes of a packed TCH/S block (274 bits)
const BLOCK_BYTES: usize = (2 * FRAME_BITS).div_ceil(8);

/// Decoder of the call on one timeslot
struct SlotDecoder {
    call_id: Option<u16>,
    decoder: Decoder,
}

pub struct VoicePlayback {
    state: StackState,
    slots: HashMap<u8, SlotDecoder>,
    mixer: Arc<Mutex<Mixer>>,
}

impl VoicePlayback {
    pub fn new(state: StackState, mixer: Arc<Mutex<Mixer>>) -> Self {
        Self {
            state,
            slots: HashMap::new(),
            mixer,
        }
    }

    fn play(&mut self, ts: u8, block: &[u8]) {
        // The codec carries state from frame to frame: a new call on the slot starts afresh.
        let call_id = self.state.with_circuits(|c| c.get_circuit_by_dl_ts(ts).map(|c| c.call_id));
        let slot = self.slots.entry(ts).or_insert_with(|| SlotDecoder {
            call_id,
            decoder: Decoder::new(),
        });
        if slot.call_id != call_id {
            slot.call_id = call_id;
            slot.decoder = Decoder::new();
        }

        match decode_block(&mut slot.decoder, block) {
            Some(pcm) => self.mixer.lock().unwrap_or_else(|e| e.into_inner()).push(ts, &pcm),
            None => tracing::warn!("voice block on ts {} too short: {} bytes", ts, block.len()),
        }
    }
}

/// Decode one packed TCH/S block into 60 ms of PCM.
fn decode_block(decoder: &mut Decoder, block: &[u8]) -> Option<[i16; 2 * FRAME_SAMPLES]> {
    if block.len() < BLOCK_BYTES {
        return None;
    }
    let bit = |i: usize| (block[i / 8] >> (7 - i % 8)) & 1 != 0;
    let mut pcm = [0i16; 2 * FRAME_SAMPLES];
    for (n, out) in pcm.chunks_exact_mut(FRAME_SAMPLES).enumerate() {
        let bits: [bool; FRAME_BITS] = std::array::from_fn(|i| bit(n * FRAME_BITS + i));
        out.copy_from_slice(&decoder.decode(&SpeechFrame::from_bits(&bits), FrameQuality::good()));
    }
    Some(pcm)
}

impl TetraEntityTrait for VoicePlayback {
    fn entity(&self) -> TetraEntity {
        TetraEntity::Umac
    }

    fn rx_prim(&mut self, _queue: &mut MessageQueue, message: SapMsg) {
        match message.msg {
            SapMsgInner::TmdCircuitDataReq(req) => self.play(req.ts, &req.data),
            _ => tracing::trace!("no air interface, discarding {:?} -> {:?}", message.src, message.dest),
        }
    }
}

#[cfg(test)]
mod tests {
    use tetra_acelp::Encoder;

    use super::*;

    /// Pack two frames as Brew carries them: 274 bits MSB-first.
    fn pack(frames: [SpeechFrame; 2]) -> Vec<u8> {
        let mut block = vec![0u8; BLOCK_BYTES];
        for (i, bit) in frames.iter().flat_map(|f| f.to_bits()).enumerate() {
            if bit {
                block[i / 8] |= 0x80 >> (i % 8);
            }
        }
        block
    }

    #[test]
    fn test_block_decodes_as_two_consecutive_frames() {
        let mut encoder = Encoder::new();
        let tone = |k: usize| -> [i16; FRAME_SAMPLES] { std::array::from_fn(|i| (((i + k) as f32 * 0.3).sin() * 8000.0) as i16) };
        let frames = [encoder.encode(&tone(0)), encoder.encode(&tone(FRAME_SAMPLES))];

        let mut reference = Decoder::new();
        let expected: Vec<i16> = frames.iter().flat_map(|f| reference.decode(f, FrameQuality::good())).collect();

        let pcm = decode_block(&mut Decoder::new(), &pack(frames)).unwrap();
        assert_eq!(pcm.to_vec(), expected);
        assert!(pcm.iter().any(|s| *s != 0));
    }

    #[test]
    fn test_short_block_is_refused() {
        assert!(decode_block(&mut Decoder::new(), &[0; BLOCK_BYTES - 1]).is_none());
    }
}
