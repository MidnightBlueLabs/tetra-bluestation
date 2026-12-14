//! Individual call routing.
//!
//! The calling and the called base station speak mirror images of the same procedure
//! (SETUP_REQUEST, SETUP_ACCEPT, CALL_ALERT, CONNECT_REQUEST, CONNECT_CONFIRM, CALL_RELEASE),
//! so once the called party is located the core relays every call control message, voice
//! frame and DTMF frame to the other side, onto that side's session.

use std::time::Instant;

use tetra_netcom::protocols::brew::codec;
use tetra_netcom::protocols::brew::protocol::*;
use tracing::{debug, info, warn};

use super::{Core, Leg, Session, cause};
use crate::config::ClientAuthorization;

const CALLING: usize = 0;
const CALLED: usize = 1;

#[derive(Debug)]
pub(super) struct IndivCall {
    /// Calling and called side
    pub legs: [Leg; 2],
    pub calling: u32,
    pub called: u32,
    /// Release the call if it is not through-connected by then
    pub deadline: Option<Instant>,
    /// Pin the negotiated format for this call; never change semantics mid-press.
    pub dtmf_signalling: bool,
}

impl Core {
    pub(super) fn on_setup_request(&mut self, leg: Leg, call: &BrewCircularCall, data: &[u8], now: Instant) {
        if self.sessions.contains_key(&leg) {
            debug!("{}: repeated SETUP_REQUEST uuid={}, ignoring", self.name(leg.conn), leg.uuid);
            return;
        }
        let Some(profile) = self.profile(leg.conn) else { return };
        if !profile.may(ClientAuthorization::IndividualCall) {
            info!("{}: individual call from {} not allowed, refusing", profile.name, call.source);
            self.restricted(leg.conn, data);
            return self.reject_setup(leg, cause::REQUESTED_SERVICE_NOT_AVAILABLE);
        }
        if call.destination == 0 {
            // No gateway to external (PABX/PSTN) numbers.
            info!(
                "{}: call from {} to external number '{}' not supported",
                profile.name, call.source, call.number
            );
            return self.reject_setup(leg, cause::REQUESTED_SERVICE_NOT_AVAILABLE);
        }
        let Some(dest_conn) = self.registry.location(call.destination) else {
            info!(
                "{}: call from {} to unregistered ISSI {}",
                profile.name, call.source, call.destination
            );
            return self.reject_setup(leg, cause::CALLED_PARTY_NOT_REACHABLE);
        };
        if !self.may(dest_conn, ClientAuthorization::IndividualCall) {
            info!("{}: ISSI {} is at a cell without individual calls", profile.name, call.destination);
            return self.reject_setup(leg, cause::REQUESTED_SERVICE_NOT_AVAILABLE);
        }
        if self.in_individual_call(call.source) {
            return self.reject_setup(leg, cause::CONCURRENT_SET_UP_NOT_SUPPORTED);
        }
        if self.in_individual_call(call.destination) {
            info!("{}: call from {} to busy ISSI {}", profile.name, call.source, call.destination);
            return self.reject_setup(leg, cause::CALLED_PARTY_BUSY);
        }

        let id = self.next_call_id;
        self.next_call_id += 1;
        self.sessions.insert(leg, Session::Individual { call: id, side: CALLING });
        let called = self.new_session(dest_conn, Session::Individual { call: id, side: CALLED });
        info!(
            "individual call {}: {} at {} -> {} at {} (duplex={})",
            id,
            call.source,
            profile.name,
            call.destination,
            self.name(dest_conn),
            call.duplex
        );
        self.indiv_calls.insert(
            id,
            IndivCall {
                legs: [leg, called],
                calling: call.source,
                called: call.destination,
                deadline: Some(now + self.timers.setup_timeout),
                dtmf_signalling: self.dtmf_signalling.contains(&leg.conn) && self.dtmf_signalling.contains(&dest_conn),
            },
        );
        self.relay(data, called);
    }

    /// Relay a message on an individual call session to the other side.
    pub(super) fn relay_individual(&mut self, leg: Leg, data: &[u8]) {
        let Some(Session::Individual { call: id, side }) = self.sessions.get(&leg).copied() else {
            debug!("{}: no individual call for uuid={}, dropping", self.name(leg.conn), leg.uuid);
            return;
        };
        let Some(call) = self.indiv_calls.get_mut(&id) else { return };
        let peer = call.legs[1 - side];

        let call_state = (data[0] == BREW_CLASS_CALL_CONTROL).then(|| data[1]);
        match call_state {
            Some(CALL_STATE_CONNECT_CONFIRM) => {
                info!("individual call {}: {} <-> {} connected", id, call.calling, call.called);
                call.deadline = None;
            }
            Some(CALL_STATE_CALL_RELEASE | CALL_STATE_SETUP_REJECT) => {
                info!("individual call {}: cleared by {}", id, self.name(leg.conn));
                self.remove_individual(id);
            }
            _ => {}
        }
        self.relay(data, peer);
    }

    pub(super) fn on_dtmf_signalling(&mut self, leg: Leg, frame: &BrewFrameMessage, data: &[u8]) {
        if !self.dtmf_signalling.contains(&leg.conn) {
            warn!("{}: DTMF extension not negotiated", self.name(leg.conn));
            self.restricted(leg.conn, data);
            return;
        }
        let signal = match codec::parse_dtmf_signalling(frame) {
            Ok(signal) => signal,
            Err(error) => {
                warn!("{}: {error}", self.name(leg.conn));
                self.send(leg.conn, codec::build_error(BREW_TYPE_MALFORMED, super::error_context(data)));
                return;
            }
        };
        let Some(Session::Individual { call, side }) = self.sessions.get(&leg).copied() else {
            debug!("{}: dropping DTMF without an individual session", self.name(leg.conn));
            return;
        };
        let Some(call) = self.indiv_calls.get(&call) else { return };
        let peer = call.legs[1 - side];
        if call.dtmf_signalling {
            self.relay(data, peer);
        } else {
            match signal {
                DtmfSignal::Start(digits) | DtmfSignal::Legacy(digits) => {
                    for digit in digits {
                        self.send(peer.conn, codec::build_dtmf_frame(&peer.uuid, 8, &[digit]));
                    }
                }
                DtmfSignal::End => {}
                DtmfSignal::NotSupported | DtmfSignal::NotSubscribed => {
                    warn!(
                        "individual call to {}: legacy DTMF cannot convey a failure result",
                        self.name(peer.conn)
                    );
                }
            }
        }
    }

    /// Clear a call towards both sides.
    pub(super) fn release_individual(&mut self, id: u64, cause: u8) {
        let Some(call) = self.remove_individual(id) else { return };
        for leg in call.legs {
            self.send(leg.conn, codec::build_call_release(&leg.uuid, cause));
        }
    }

    pub(super) fn expire_individual_calls(&mut self, now: Instant) {
        let expired: Vec<u64> = self
            .indiv_calls
            .iter()
            .filter(|(_, c)| c.deadline.is_some_and(|d| now >= d))
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            warn!("individual call {}: not connected in time, releasing", id);
            self.release_individual(id, cause::EXPIRY_OF_TIMER);
        }
    }

    fn remove_individual(&mut self, id: u64) -> Option<IndivCall> {
        let call = self.indiv_calls.remove(&id)?;
        for leg in &call.legs {
            self.sessions.remove(leg);
        }
        Some(call)
    }

    fn reject_setup(&mut self, leg: Leg, cause: u8) {
        self.send(leg.conn, codec::build_setup_reject(&leg.uuid, cause));
    }

    fn in_individual_call(&self, issi: u32) -> bool {
        self.indiv_calls.values().any(|c| c.calling == issi || c.called == issi)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use uuid::Uuid;

    use super::super::ConnId;
    use super::super::test_support::*;
    use super::*;

    #[test]
    fn transparent_dtmf_is_bidirectional_and_legacy_calls_do_not_change_format() {
        let now = Instant::now();
        let mut core = setup(now);
        for conn in [A, B] {
            core.handle(conn, &codec::build_dtmf_capability(), now);
        }
        let (a, b) = place_call(&mut core, now);
        for (from, source, to, target, signal) in [
            (A, a, B, b, DtmfSignal::Start(b"55#".to_vec())),
            (A, a, B, b, DtmfSignal::End),
            (B, b, A, a, DtmfSignal::NotSupported),
            (B, b, A, a, DtmfSignal::Start(b"12".to_vec())),
            (B, b, A, a, DtmfSignal::End),
            (A, a, B, b, DtmfSignal::NotSubscribed),
        ] {
            core.handle(from, &codec::build_dtmf_signalling(&source, &signal).unwrap(), now);
            let output = core.drain();
            let [(conn, BrewMessage::Frame(frame))] = output.as_slice() else {
                panic!("{output:?}")
            };
            assert_eq!((*conn, frame.identifier), (to, target));
            assert_eq!(codec::parse_dtmf_signalling(frame).unwrap(), signal);
        }
        core.detach(B);
        core.drain();
        core.attach(B, crate::config::ClientProfile::unrestricted("B"));
        core.subscribe(B, 200, &[], now);
        core.drain();
        let (a, b) = place_call(&mut core, now);
        // A late capability acknowledgement cannot change this call halfway through a press.
        core.handle(B, &codec::build_dtmf_capability(), now);
        core.handle(
            A,
            &codec::build_dtmf_signalling(&a, &DtmfSignal::Start(b"55".to_vec())).unwrap(),
            now,
        );
        let output = core.drain();
        assert_eq!(output.len(), 2);
        for (conn, frame) in output {
            let BrewMessage::Frame(frame) = frame else { panic!() };
            assert_eq!(
                (conn, frame.identifier, frame.frame_type, frame.length_bits, frame.data),
                (B, b, FRAME_TYPE_DTMF_DATA, 8, b"5".to_vec())
            );
        }
        core.handle(A, &codec::build_dtmf_signalling(&a, &DtmfSignal::End).unwrap(), now);
        assert!(core.drain().is_empty());
        core.handle(B, &codec::build_dtmf_frame(&b, 8, b"#"), now);
        let output = core.drain();
        assert!(
            matches!(output.as_slice(), [(A, BrewMessage::Frame(frame))] if frame.identifier == a && frame.data == b"#" && frame.frame_type == FRAME_TYPE_DTMF_DATA)
        );
    }

    #[test]
    fn dtmf_extension_requires_negotiation_and_a_live_individual_session() {
        let now = Instant::now();
        let mut core = setup(now);
        let (a, _) = place_call(&mut core, now);
        let signal = DtmfSignal::Start(b"5".to_vec());
        core.handle(A, &codec::build_dtmf_signalling(&a, &signal).unwrap(), now);
        assert!(matches!(core.drain().as_slice(), [(A, BrewMessage::Error(_))]));
        core.handle(A, &codec::build_dtmf_capability(), now);
        core.handle(A, &codec::build_dtmf_signalling(&Uuid::new_v4(), &signal).unwrap(), now);
        assert!(core.drain().is_empty());
        core.handle(A, &codec::build_call_release(&a, 1), now);
        core.drain();
        core.handle(A, &codec::build_dtmf_signalling(&a, &signal).unwrap(), now);
        assert!(core.drain().is_empty());
    }

    fn request(source: u32, destination: u32) -> BrewCircularCall {
        BrewCircularCall {
            source,
            destination,
            number: String::new(),
            priority: 0,
            service: 0,
            mode: 0,
            duplex: 1,
            method: 1,
            communication: 0,
            grant: 0,
            permission: 0,
            timeout: 0,
            ownership: 1,
            queued: 0,
        }
    }

    fn setup(now: Instant) -> Core {
        let mut core = core();
        core.subscribe(A, 100, &[], now);
        core.subscribe(B, 200, &[], now);
        core.drain();
        core
    }

    /// A calls 200 at B; returns the calling session and the session B was offered.
    fn place_call(core: &mut Core, now: Instant) -> (Uuid, Uuid) {
        let a = Uuid::new_v4();
        core.handle(A, &codec::build_setup_request(&a, &request(100, 200)), now);
        let out = call_states(&core.drain());
        let [(B, CALL_STATE_SETUP_REQUEST, b)] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert_ne!(*b, a);
        (a, *b)
    }

    fn single(core: &mut Core) -> (ConnId, u8, Uuid) {
        let out = call_states(&core.drain());
        assert_eq!(out.len(), 1, "{out:?}");
        out[0]
    }

    #[test]
    fn test_call_flow_is_relayed_between_sessions() {
        let now = Instant::now();
        let mut core = setup(now);
        let (a, b) = place_call(&mut core, now);

        core.handle(B, &codec::build_setup_accept(&b), now);
        assert_eq!(single(&mut core), (A, CALL_STATE_SETUP_ACCEPT, a));
        core.handle(B, &codec::build_call_alert(&b), now);
        assert_eq!(single(&mut core), (A, CALL_STATE_CALL_ALERT, a));
        core.handle(B, &codec::build_connect_request(&b, &request(200, 100)), now);
        assert_eq!(single(&mut core), (A, CALL_STATE_CONNECT_REQUEST, a));
        core.handle(A, &codec::build_connect_confirm(&a, 0, 0), now);
        assert_eq!(single(&mut core), (B, CALL_STATE_CONNECT_CONFIRM, b));

        // Connected calls are not subject to the setup timer
        core.tick(now + Duration::from_secs(120));
        assert!(core.drain().is_empty());

        core.handle(A, &codec::build_voice_frame(&a, 288, &[1; 36]), now);
        core.handle(B, &codec::build_dtmf_frame(&b, 8, b"5"), now);
        let frames: Vec<(ConnId, Uuid, u16, Vec<u8>)> = core
            .drain()
            .into_iter()
            .map(|(c, m)| match m {
                BrewMessage::Frame(f) => (c, f.identifier, f.length_bits, f.data),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(frames, vec![(B, b, 288, vec![1; 36]), (A, a, 8, b"5".to_vec())]);

        core.handle(B, &codec::build_call_release(&b, 1), now);
        assert_eq!(single(&mut core), (A, CALL_STATE_CALL_RELEASE, a));
        assert!(core.indiv_calls.is_empty() && core.sessions.is_empty());
    }

    #[test]
    fn test_unreachable_busy_and_external_calls_are_rejected() {
        let now = Instant::now();
        let mut core = setup(now);
        let rejected = |core: &mut Core, source: u32, destination: u32| {
            let u = Uuid::new_v4();
            core.handle(A, &codec::build_setup_request(&u, &request(source, destination)), now);
            let out = core.take_outbox();
            assert_eq!(out.len(), 1);
            assert_eq!(out[0].1[1], CALL_STATE_SETUP_REJECT);
            out[0].1[18]
        };
        assert_eq!(rejected(&mut core, 100, 999), cause::CALLED_PARTY_NOT_REACHABLE);
        assert_eq!(rejected(&mut core, 100, 0), cause::REQUESTED_SERVICE_NOT_AVAILABLE);

        place_call(&mut core, now);
        core.subscribe(A, 101, &[], now);
        core.drain();
        assert_eq!(rejected(&mut core, 101, 200), cause::CALLED_PARTY_BUSY);
        assert_eq!(rejected(&mut core, 100, 101), cause::CONCURRENT_SET_UP_NOT_SUPPORTED);
    }

    #[test]
    fn test_reject_from_called_side_clears_call() {
        let now = Instant::now();
        let mut core = setup(now);
        let (a, b) = place_call(&mut core, now);
        core.handle(B, &codec::build_setup_reject(&b, cause::CALLED_PARTY_BUSY), now);
        assert_eq!(single(&mut core), (A, CALL_STATE_SETUP_REJECT, a));
        assert!(core.indiv_calls.is_empty());
    }

    #[test]
    fn test_setup_timeout_and_disconnect_release_the_other_side() {
        let now = Instant::now();
        let mut core = setup(now);
        let (a, b) = place_call(&mut core, now);
        core.tick(now + Duration::from_secs(60));
        let mut out = call_states(&core.drain());
        out.sort();
        assert_eq!(out, vec![(A, CALL_STATE_CALL_RELEASE, a), (B, CALL_STATE_CALL_RELEASE, b)]);

        let (a, _) = place_call(&mut core, now);
        core.detach(B);
        assert_eq!(single(&mut core), (A, CALL_STATE_CALL_RELEASE, a));
        assert!(core.indiv_calls.is_empty() && core.sessions.is_empty());
    }

    #[test]
    fn test_messages_on_foreign_sessions_are_dropped() {
        let now = Instant::now();
        let mut core = setup(now);
        let (_, b) = place_call(&mut core, now);
        // C guesses B's session: nothing is relayed
        core.handle(C, &codec::build_call_release(&b, 1), now);
        assert!(core.drain().is_empty());
        assert_eq!(core.indiv_calls.len(), 1);
    }
}
