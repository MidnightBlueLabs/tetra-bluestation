use std::collections::{HashMap, VecDeque};

use tetra_core::TdmaTime;
use tetra_pdus::cmce::fields::dtmf::{Dtmf, MAX_DTMF_DIGITS};
use tetra_saps::{TxLifetime, TxReporter, TxState};

// Legacy Brew carries digits without timing. Reconstruct a 170 ms tone and at least 57 ms gap.
const TONE_TIMESLOTS: i32 = 12;
const GAP_TIMESLOTS: i32 = 4;

#[derive(Default)]
pub struct DtmfState {
    received: HashMap<(u16, u32), Option<Vec<u8>>>,
    playback: HashMap<u16, Playback>,
    transmissions: HashMap<u16, TxLifetime>,
}

#[derive(Default)]
struct Playback {
    digits: VecDeque<u8>,
    phase: Phase,
    sent: bool,
    unavailable: bool,
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Sending {
        receipt: TxReporter,
        start: bool,
    },
    ToneUntil(TdmaTime),
    GapUntil(TdmaTime),
}

impl DtmfState {
    pub fn receipt(&mut self, call_id: u16) -> TxReporter {
        TxReporter::new_scoped(self.transmissions.entry(call_id).or_default())
    }

    /// TS 100 392-2 14.5.1.2.5: suppress repeated starts/ends, but not different starts.
    pub fn accept(&mut self, call_id: u16, sender: u32, dtmf: &Dtmf) -> bool {
        let key = (call_id, sender);
        match dtmf {
            Dtmf::Start(digits) => {
                if self.received.get(&key).and_then(Option::as_ref) == Some(digits) {
                    return false;
                }
                self.received.insert(key, Some(digits.clone()));
            }
            Dtmf::End => match self.received.get_mut(&key) {
                Some(held) if held.is_some() => *held = None,
                _ => return false,
            },
            Dtmf::Legacy(_) => {
                self.received.insert(key, None);
            }
            Dtmf::NotSupported | Dtmf::NotSubscribed => {}
        }
        true
    }

    pub fn originated(&self, call_id: u16, sender: u32) -> bool {
        self.received.contains_key(&(call_id, sender))
    }

    pub fn network_originated(&self, call_id: u16) -> bool {
        self.received.contains_key(&(call_id, 0)) || self.playback.get(&call_id).is_some_and(|playback| playback.sent)
    }

    pub fn accept_network(&mut self, call_id: u16, signal: &Dtmf) -> bool {
        // Zero cannot be a local subscriber identity.
        self.accept(call_id, 0, signal)
    }

    pub fn enqueue(&mut self, call_id: u16, digit: u8) {
        let playback = self.playback.entry(call_id).or_default();
        if playback.unavailable {
            tracing::warn!("DTMF call_id={call_id}: DTMF unavailable for this call, dropping network digit");
        } else if playback.digits.len() >= MAX_DTMF_DIGITS {
            tracing::warn!("DTMF call_id={call_id}: network digit queue full");
        } else {
            playback.digits.push_back(digit);
        }
    }

    pub fn reject_network(&mut self, call_id: u16) {
        if let Some(playback) = self.playback.get_mut(&call_id) {
            playback.digits.clear();
            playback.phase = Phase::Idle;
            playback.unavailable = true;
        }
    }

    pub fn clear_call(&mut self, call_id: u16) {
        if let Some(lifetime) = self.transmissions.remove(&call_id) {
            lifetime.cancel();
        }
        self.received.retain(|&(id, _), _| id != call_id);
        self.playback.remove(&call_id);
    }

    pub fn retain_calls(&mut self, mut live: impl FnMut(u16) -> bool) {
        self.transmissions.retain(|&id, lifetime| {
            if live(id) {
                true
            } else {
                lifetime.cancel();
                false
            }
        });
        self.received.retain(|&(id, _), _| live(id));
        self.playback.retain(|&id, _| live(id));
    }

    pub fn tick(&mut self, now: TdmaTime) -> Vec<(u16, Dtmf, TxReporter)> {
        let mut output = Vec::new();
        for (&call_id, playback) in &mut self.playback {
            let dtmf = match &playback.phase {
                Phase::Idle => playback.digits.pop_front().map(|digit| Dtmf::Start(vec![digit])),
                Phase::Sending { receipt, start } => {
                    match receipt.get_state() {
                        // LLC can retry a discarded attempt; only ACK or exhausted retries settles it.
                        TxState::Pending | TxState::Transmitted | TxState::Discarded => None,
                        TxState::Acknowledged => {
                            playback.phase = if *start {
                                Phase::ToneUntil(now.add_timeslots(TONE_TIMESLOTS))
                            } else {
                                Phase::GapUntil(now.add_timeslots(GAP_TIMESLOTS))
                            };
                            None
                        }
                        TxState::Lost => {
                            tracing::warn!("DTMF call_id={call_id}: downlink signalling failed, discarding queued digits");
                            let stop = *start;
                            playback.digits.clear();
                            playback.phase = Phase::GapUntil(now.add_timeslots(GAP_TIMESLOTS));
                            // The MS may have heard the start even if its ACK was lost.
                            stop.then_some(Dtmf::End)
                        }
                    }
                }
                Phase::ToneUntil(deadline) if now.diff(*deadline) >= 0 => Some(Dtmf::End),
                Phase::GapUntil(deadline) if now.diff(*deadline) >= 0 => {
                    playback.phase = Phase::Idle;
                    None
                }
                Phase::ToneUntil(_) | Phase::GapUntil(_) => None,
            };
            if let Some(dtmf) = dtmf {
                let start = matches!(dtmf, Dtmf::Start(_));
                let receipt = TxReporter::new_scoped(self.transmissions.entry(call_id).or_default());
                playback.sent |= start;
                playback.phase = Phase::Sending {
                    receipt: receipt.clone(),
                    start,
                };
                output.push((call_id, dtmf, receipt));
            }
        }
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_filter_is_per_sender_and_resets_at_end() {
        let mut state = DtmfState::default();
        let one = Dtmf::Start(b"1".to_vec());
        let two = Dtmf::Start(b"2".to_vec());
        assert!(state.accept(4, 1, &one));
        assert!(!state.accept(4, 1, &one));
        assert!(state.accept(4, 2, &one));
        assert!(state.accept(4, 1, &two));
        assert!(state.accept(4, 1, &Dtmf::End));
        assert!(!state.accept(4, 1, &Dtmf::End));
        assert!(state.accept(4, 1, &one));
        state.clear_call(4);
        assert!(!state.originated(4, 1));
        assert!(!state.accept(4, 1, &Dtmf::End));
    }

    #[test]
    fn network_digits_wait_for_ack_and_have_separate_start_end_and_gap() {
        let mut state = DtmfState::default();
        let now = TdmaTime::default();
        state.enqueue(4, b'1');
        state.enqueue(4, b'1');
        let start = state.tick(now).pop().unwrap();
        assert_eq!(start.1, Dtmf::Start(b"1".to_vec()));
        assert!(state.tick(now.add_timeslots(100)).is_empty());
        start.2.mark_transmitted();
        assert!(state.tick(now.add_timeslots(100)).is_empty());
        start.2.mark_acknowledged();
        assert!(state.tick(now.add_timeslots(101)).is_empty());
        assert!(state.tick(now.add_timeslots(112)).is_empty());
        let end = state.tick(now.add_timeslots(113)).pop().unwrap();
        assert_eq!(end.1, Dtmf::End);
        assert!(state.tick(now.add_timeslots(200)).is_empty());
        end.2.mark_transmitted();
        end.2.mark_acknowledged();
        assert!(state.tick(now.add_timeslots(201)).is_empty());
        assert!(state.tick(now.add_timeslots(204)).is_empty());
        assert!(state.tick(now.add_timeslots(205)).is_empty());
        assert_eq!(state.tick(now.add_timeslots(206)).pop().unwrap().1, Dtmf::Start(b"1".to_vec()));
        state.clear_call(4);
        assert!(state.tick(now.add_timeslots(300)).is_empty());
    }

    #[test]
    fn lost_start_stops_the_tone_but_later_digits_can_recover() {
        let mut state = DtmfState::default();
        let now = TdmaTime::default();
        state.enqueue(4, b'1');
        state.enqueue(4, b'2');
        let start = state.tick(now).pop().unwrap();
        start.2.mark_discarded();
        assert!(state.tick(now.add_timeslots(1)).is_empty());
        start.2.mark_lost();
        let stop = state.tick(now.add_timeslots(2)).pop().unwrap();
        assert_eq!(stop.1, Dtmf::End);
        stop.2.mark_transmitted();
        stop.2.mark_acknowledged();
        state.tick(now.add_timeslots(3));
        state.tick(now.add_timeslots(7));
        state.enqueue(4, b'3');
        assert_eq!(state.tick(now.add_timeslots(20)).pop().unwrap().1, Dtmf::Start(b"3".to_vec()));
    }

    #[test]
    fn lost_end_waits_for_a_gap_and_explicit_rejection_stays_unavailable() {
        let mut state = DtmfState::default();
        let now = TdmaTime::default();
        state.enqueue(4, b'1');
        let start = state.tick(now).pop().unwrap();
        start.2.mark_transmitted();
        start.2.mark_acknowledged();
        state.tick(now.add_timeslots(1));
        let end = state.tick(now.add_timeslots(13)).pop().unwrap();
        end.2.mark_transmitted();
        end.2.mark_lost();
        assert!(state.tick(now.add_timeslots(14)).is_empty());
        state.enqueue(4, b'2');
        assert!(state.tick(now.add_timeslots(17)).is_empty());
        assert!(state.tick(now.add_timeslots(18)).is_empty());
        assert_eq!(state.tick(now.add_timeslots(19)).pop().unwrap().1, Dtmf::Start(b"2".to_vec()));
        state.reject_network(4);
        state.enqueue(4, b'3');
        assert!(state.tick(now.add_timeslots(100)).is_empty());
    }
}
