//! Group call routing.
//!
//! A group call in the core is one network transmission: a talker session on the base station
//! feeding it, and one leg per other base station with subscribers affiliated to the group.
//! The floor is first-come: while a transmission is active, transmissions on the group from
//! other base stations are not routed. Hangtime is left to the base stations, so the call ends
//! with the transmission.

use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use tetra_netcom::protocols::brew::codec;
use tetra_netcom::protocols::brew::protocol::BrewGroupTransmission;
use tracing::{debug, info, warn};
use uuid::Uuid;

use super::{ConnId, Core, Leg, Session, cause};
use crate::config::ClientAuthorization;

#[derive(Debug)]
pub(super) struct GroupCall {
    pub talker: Leg,
    pub source: u32,
    pub priority: u8,
    pub service: u16,
    /// Receiving base stations and the session each one knows this transmission by
    pub legs: BTreeMap<ConnId, Uuid>,
    pub last_activity: Instant,
}

impl Core {
    pub(super) fn on_group_tx(&mut self, leg: Leg, gt: BrewGroupTransmission, data: &[u8], now: Instant) {
        let Some(profile) = self.profile(leg.conn) else { return };
        let gssi = gt.destination;
        if !profile.may(ClientAuthorization::GroupCall) {
            info!(
                "{}: group transmission {} -> {} not allowed, refusing",
                profile.name, gt.source, gssi
            );
            self.restricted(leg.conn, data);
            return;
        }

        match self.sessions.get(&leg).copied() {
            Some(Session::GroupTalker(g)) if g == gssi => {
                let call = self.group_calls.get_mut(&gssi).expect("talker session has a call");
                call.last_activity = now;
                if call.source != gt.source {
                    info!("GSSI {}: talker {} -> {} at {}", gssi, call.source, gt.source, profile.name);
                    call.source = gt.source;
                    call.priority = gt.priority;
                    self.restart_group_legs(gssi);
                }
                return;
            }
            Some(other) => {
                warn!(
                    "{}: GROUP_TX on uuid={} already used for {:?}, ignoring",
                    profile.name, leg.uuid, other
                );
                return;
            }
            None => {}
        }

        if let Some(call) = self.group_calls.get_mut(&gssi) {
            if call.talker.conn != leg.conn {
                info!(
                    "GSSI {}: floor held by {} for {}, not routing transmission of {} from {}",
                    gssi,
                    call.source,
                    self.conns.get(&call.talker.conn).map_or("?", |p| p.name.as_str()),
                    gt.source,
                    profile.name
                );
                return;
            }
            // The talking base station opened a new session for the group: it takes over.
            info!(
                "GSSI {}: {} continues transmission as {} on uuid={}",
                gssi, profile.name, gt.source, leg.uuid
            );
            let old = std::mem::replace(&mut call.talker, leg);
            call.source = gt.source;
            call.priority = gt.priority;
            call.service = gt.service;
            call.last_activity = now;
            self.sessions.remove(&old);
            self.sessions.insert(leg, Session::GroupTalker(gssi));
            self.restart_group_legs(gssi);
            return;
        }

        info!(
            "GSSI {}: transmission from {} at {} uuid={}",
            gssi, gt.source, profile.name, leg.uuid
        );
        self.group_calls.insert(
            gssi,
            GroupCall {
                talker: leg,
                source: gt.source,
                priority: gt.priority,
                service: gt.service,
                legs: BTreeMap::new(),
                last_activity: now,
            },
        );
        self.sessions.insert(leg, Session::GroupTalker(gssi));
        self.refresh_group_legs(gssi);
    }

    pub(super) fn on_group_idle(&mut self, leg: Leg, cause: u8) {
        match self.sessions.get(&leg).copied() {
            Some(Session::GroupTalker(gssi)) => {
                info!("GSSI {}: transmission ended by {} (cause {})", gssi, self.name(leg.conn), cause);
                self.end_group_call(gssi, cause);
            }
            Some(Session::GroupLeg(gssi)) => {
                debug!("GSSI {}: {} closed its leg", gssi, self.name(leg.conn));
                self.sessions.remove(&leg);
                if let Some(call) = self.group_calls.get_mut(&gssi) {
                    call.legs.remove(&leg.conn);
                }
            }
            _ => debug!("{}: GROUP_IDLE for unknown uuid={}", self.name(leg.conn), leg.uuid),
        }
    }

    pub(super) fn relay_group_voice(&mut self, gssi: u32, data: &[u8], now: Instant) {
        let Some(call) = self.group_calls.get_mut(&gssi) else { return };
        call.last_activity = now;
        let legs: Vec<Leg> = call.legs.iter().map(|(conn, uuid)| Leg { conn: *conn, uuid: *uuid }).collect();
        for leg in legs {
            self.relay(data, leg);
        }
    }

    /// Bring the legs of the call on `gssi`, if any, in line with the current affiliations:
    /// late entry for base stations that gained members, release for those that lost them.
    pub(super) fn refresh_group_legs(&mut self, gssi: u32) {
        let Some(call) = self.group_calls.get(&gssi) else { return };
        let talker_conn = call.talker.conn;
        let wanted: BTreeSet<ConnId> = self
            .registry
            .conns_for_group(gssi)
            .into_iter()
            .filter(|c| *c != talker_conn && self.may(*c, ClientAuthorization::GroupCall))
            .collect();
        let stale: Vec<(ConnId, Uuid)> = call
            .legs
            .iter()
            .filter(|(c, _)| !wanted.contains(c))
            .map(|(c, u)| (*c, *u))
            .collect();
        let missing: Vec<ConnId> = wanted.into_iter().filter(|c| !call.legs.contains_key(c)).collect();
        let (source, priority, service) = (call.source, call.priority, call.service);

        for (conn, uuid) in stale {
            self.group_calls.get_mut(&gssi).unwrap().legs.remove(&conn);
            self.sessions.remove(&Leg { conn, uuid });
            self.send(conn, codec::build_group_idle(&uuid, 0));
        }
        for conn in missing {
            let leg = self.new_session(conn, Session::GroupLeg(gssi));
            self.group_calls.get_mut(&gssi).unwrap().legs.insert(conn, leg.uuid);
            debug!("GSSI {}: leg to {} uuid={}", gssi, self.name(conn), leg.uuid);
            self.send(conn, codec::build_group_tx(&leg.uuid, source, gssi, priority, service));
        }
    }

    /// Announce a new talker. Base stations expect every talker on a fresh session, so the
    /// current legs are closed and reopened.
    fn restart_group_legs(&mut self, gssi: u32) {
        let Some(call) = self.group_calls.get_mut(&gssi) else { return };
        let legs = std::mem::take(&mut call.legs);
        for (conn, uuid) in legs {
            self.sessions.remove(&Leg { conn, uuid });
            self.send(conn, codec::build_group_idle(&uuid, 0));
        }
        self.refresh_group_legs(gssi);
    }

    pub(super) fn end_group_call(&mut self, gssi: u32, cause: u8) {
        let Some(call) = self.group_calls.remove(&gssi) else { return };
        self.sessions.remove(&call.talker);
        for (conn, uuid) in call.legs {
            self.sessions.remove(&Leg { conn, uuid });
            self.send(conn, codec::build_group_idle(&uuid, cause));
        }
    }

    pub(super) fn expire_group_calls(&mut self, now: Instant) {
        let timeout = self.timers.group_tx_timeout;
        let expired: Vec<u32> = self
            .group_calls
            .iter()
            .filter(|(_, c)| now.duration_since(c.last_activity) >= timeout)
            .map(|(g, _)| *g)
            .collect();
        for gssi in expired {
            warn!("GSSI {}: no traffic from talker for {:?}, ending transmission", gssi, timeout);
            self.end_group_call(gssi, cause::EXPIRY_OF_TIMER);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tetra_netcom::protocols::brew::protocol::*;

    use super::super::test_support::*;
    use super::*;

    const GSSI: u32 = 91;

    /// A, B and C each have a member of GSSI; returns the core with an empty outbox.
    fn setup(now: Instant) -> Core {
        let mut core = core();
        core.subscribe(A, 100, &[GSSI], now);
        core.subscribe(B, 200, &[GSSI], now);
        core.subscribe(C, 300, &[GSSI], now);
        core.drain();
        core
    }

    fn group_tx(core: &mut Core, conn: ConnId, uuid: Uuid, source: u32, now: Instant) -> Vec<(ConnId, u8, Uuid)> {
        core.handle(conn, &codec::build_group_tx(&uuid, source, GSSI, 0, 0), now);
        call_states(&core.drain())
    }

    #[test]
    fn test_transmission_fans_out_to_affiliated_cells_with_own_sessions() {
        let now = Instant::now();
        let mut core = setup(now);
        let talk = Uuid::new_v4();
        let out = group_tx(&mut core, A, talk, 100, now);

        let conns: Vec<ConnId> = out.iter().map(|(c, _, _)| *c).collect();
        assert_eq!(conns, vec![B, C]);
        assert!(out.iter().all(|(_, s, u)| *s == CALL_STATE_GROUP_TX && *u != talk));

        // Voice follows on each leg's own session
        core.handle(A, &codec::build_voice_frame(&talk, 288, &[0; 36]), now);
        let voice: Vec<(ConnId, Uuid)> = core
            .drain()
            .into_iter()
            .map(|(c, m)| match m {
                BrewMessage::Frame(f) => (c, f.identifier),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(voice, out.iter().map(|(c, _, u)| (*c, *u)).collect::<Vec<_>>());

        // GROUP_IDLE ends every leg
        core.handle(A, &codec::build_group_idle(&talk, 0), now);
        let idle = call_states(&core.drain());
        assert_eq!(
            idle,
            out.iter().map(|(c, _, u)| (*c, CALL_STATE_GROUP_IDLE, *u)).collect::<Vec<_>>()
        );
        assert!(core.group_calls.is_empty() && core.sessions.is_empty());
    }

    #[test]
    fn test_floor_is_first_come() {
        let now = Instant::now();
        let mut core = setup(now);
        group_tx(&mut core, A, Uuid::new_v4(), 100, now);

        let late = Uuid::new_v4();
        assert!(group_tx(&mut core, B, late, 200, now).is_empty());
        core.handle(B, &codec::build_voice_frame(&late, 288, &[0; 36]), now);
        assert!(core.drain().is_empty(), "voice of the refused talker is not routed");
    }

    #[test]
    fn test_repeated_group_tx_is_idempotent_and_talker_change_reopens_legs() {
        let now = Instant::now();
        let mut core = setup(now);
        let talk = Uuid::new_v4();
        let first = group_tx(&mut core, A, talk, 100, now);
        assert!(group_tx(&mut core, A, talk, 100, now).is_empty());

        core.subscribe(A, 101, &[GSSI], now);
        core.drain();
        let out = group_tx(&mut core, A, talk, 101, now);
        let idles: Vec<_> = out
            .iter()
            .filter(|(_, s, _)| *s == CALL_STATE_GROUP_IDLE)
            .map(|(c, _, u)| (*c, *u))
            .collect();
        assert_eq!(idles, first.iter().map(|(c, _, u)| (*c, *u)).collect::<Vec<_>>());
        let reopened: Vec<_> = out.iter().filter(|(_, s, _)| *s == CALL_STATE_GROUP_TX).collect();
        assert_eq!(reopened.len(), 2);
        assert!(reopened.iter().all(|(_, _, u)| first.iter().all(|(_, _, f)| f != u)));
    }

    #[test]
    fn test_late_entry_and_leaving_members() {
        let now = Instant::now();
        let mut core = core();
        core.subscribe(A, 100, &[GSSI], now);
        core.drain();
        assert!(group_tx(&mut core, A, Uuid::new_v4(), 100, now).is_empty());

        core.subscribe(B, 200, &[GSSI], now);
        let joined = call_states(&core.drain());
        assert!(matches!(joined.as_slice(), [(B, CALL_STATE_GROUP_TX, _)]));

        core.handle(B, &codec::build_subscriber_deaffiliate(200, &[GSSI]), now);
        let left = call_states(&core.drain());
        assert_eq!(left, vec![(B, CALL_STATE_GROUP_IDLE, joined[0].2)]);
    }

    #[test]
    fn test_silent_talker_times_out_and_disconnect_ends_call() {
        let now = Instant::now();
        let mut core = setup(now);
        group_tx(&mut core, A, Uuid::new_v4(), 100, now);
        core.tick(now + Duration::from_secs(9));
        assert!(core.drain().is_empty());
        core.tick(now + Duration::from_secs(10));
        assert_eq!(call_states(&core.drain()).len(), 2);
        assert!(core.group_calls.is_empty());

        group_tx(&mut core, B, Uuid::new_v4(), 200, now);
        core.detach(B);
        let out = call_states(&core.drain());
        assert!(out.iter().all(|(c, s, _)| *s == CALL_STATE_GROUP_IDLE && *c != B));
        assert_eq!(out.len(), 2);
        assert!(core.group_calls.is_empty() && core.sessions.is_empty());
    }
}
