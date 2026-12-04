//! Mixing of decoded voice streams at the 8 kHz codec rate, and conversion to the output rate.
//!
//! Voice arrives in 60 ms bursts paced by the TDMA frame (one per frame, none in frame 18), while
//! the sound card consumes samples continuously. Each stream is therefore prebuffered before it
//! starts playing, and starts rebuffering after it runs dry.

use std::collections::{BTreeMap, VecDeque};

/// Codec sample rate
pub const CODEC_RATE: u32 = 8000;

/// Audio a stream buffers before it starts playing (120 ms): covers the frame-18 gap
const PREBUFFER_SAMPLES: usize = 960;

/// Audio a stream may queue before the oldest is dropped (1 s), bounding latency
const MAX_QUEUED_SAMPLES: usize = 8000;

#[derive(Default)]
struct Stream {
    queue: VecDeque<i16>,
    playing: bool,
    /// Samples played out since the stream last received audio
    since_push: usize,
}

/// Mixes any number of streams, keyed by an id, into one.
#[derive(Default)]
pub struct Mixer {
    streams: BTreeMap<u8, Stream>,
}

impl Mixer {
    pub fn push(&mut self, id: u8, pcm: &[i16]) {
        let stream = self.streams.entry(id).or_default();
        stream.queue.extend(pcm);
        stream.since_push = 0;
        let excess = stream.queue.len().saturating_sub(MAX_QUEUED_SAMPLES);
        if excess > 0 {
            tracing::debug!("voice stream {} lags, dropping {} samples", id, excess);
            stream.queue.drain(..excess);
        }
    }

    /// The next mixed sample. A stream starts playing once prebuffered, or once no more audio
    /// came in for a prebuffer's worth of time (the tail of a transmission), and is dropped when
    /// it runs dry.
    pub fn next_sample(&mut self) -> i16 {
        let mut acc: i32 = 0;
        self.streams.retain(|_, s| {
            s.since_push += 1;
            if !s.playing && (s.queue.len() >= PREBUFFER_SAMPLES || s.since_push >= PREBUFFER_SAMPLES) {
                s.playing = true;
            }
            if !s.playing {
                return true;
            }
            match s.queue.pop_front() {
                Some(v) => {
                    acc += v as i32;
                    true
                }
                None => false,
            }
        });
        acc.clamp(i16::MIN as i32, i16::MAX as i32) as i16
    }
}

/// Linear-interpolating rate converter that pulls codec-rate samples on demand.
pub struct Resampler {
    /// Codec samples per output sample
    step: f64,
    pos: f64,
    prev: f32,
    next: f32,
}

impl Resampler {
    pub fn new(out_rate: u32) -> Self {
        Self {
            step: CODEC_RATE as f64 / out_rate as f64,
            pos: 0.0,
            prev: 0.0,
            next: 0.0,
        }
    }

    /// The next output sample, in the i16 range.
    pub fn next(&mut self, mut source: impl FnMut() -> i16) -> f32 {
        self.pos += self.step;
        while self.pos >= 1.0 {
            self.prev = self.next;
            self.next = source() as f32;
            self.pos -= 1.0;
        }
        self.prev + (self.next - self.prev) * self.pos as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pull(mixer: &mut Mixer, n: usize) -> Vec<i16> {
        (0..n).map(|_| mixer.next_sample()).collect()
    }

    #[test]
    fn test_stream_waits_for_prebuffer_then_plays_in_order() {
        let mut m = Mixer::default();
        m.push(1, &[7; 480]);
        assert!(pull(&mut m, 10).iter().all(|s| *s == 0), "still prebuffering");
        m.push(1, &(0..480).collect::<Vec<i16>>());
        let out = pull(&mut m, 960);
        assert!(out[..480].iter().all(|s| *s == 7));
        assert_eq!(out[480..], (0..480).collect::<Vec<i16>>()[..]);
        assert_eq!(m.next_sample(), 0);
        assert!(m.streams.is_empty(), "a dry stream is dropped");
    }

    #[test]
    fn test_short_tail_is_played_after_idle() {
        let mut m = Mixer::default();
        m.push(1, &[5; 100]);
        let out = pull(&mut m, PREBUFFER_SAMPLES + 100);
        assert_eq!(out.iter().filter(|s| **s == 5).count(), 100);
        assert!(m.streams.is_empty());
    }

    #[test]
    fn test_streams_are_mixed_with_saturation() {
        let mut m = Mixer::default();
        m.push(1, &[20000; PREBUFFER_SAMPLES]);
        m.push(2, &[20000; PREBUFFER_SAMPLES]);
        m.push(3, &[-100; PREBUFFER_SAMPLES]);
        assert_eq!(m.next_sample(), i16::MAX);
        m.push(4, &[1; PREBUFFER_SAMPLES]);
        let mut solo = Mixer::default();
        solo.push(3, &[-100; PREBUFFER_SAMPLES]);
        solo.push(4, &[1; PREBUFFER_SAMPLES]);
        assert_eq!(solo.next_sample(), -99);
    }

    #[test]
    fn test_queue_is_bounded() {
        let mut m = Mixer::default();
        for _ in 0..40 {
            m.push(1, &[1; 480]);
        }
        assert_eq!(m.streams[&1].queue.len(), MAX_QUEUED_SAMPLES);
    }

    #[test]
    fn test_resampler_rate_and_level() {
        let mut r = Resampler::new(48000);
        let mut pulled = 0;
        let out: Vec<f32> = (0..4800)
            .map(|_| {
                r.next(|| {
                    pulled += 1;
                    1000
                })
            })
            .collect();
        assert!((799..=801).contains(&pulled), "{pulled}");
        // Starts from silence: the first two codec samples ramp in over 12 output samples
        assert!(out[20..].iter().all(|v| (*v - 1000.0).abs() < 1e-3));
    }
}
