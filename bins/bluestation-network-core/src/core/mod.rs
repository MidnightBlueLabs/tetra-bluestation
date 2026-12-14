//! The switching core: an I/O-free state machine that tracks where subscribers are and routes
//! group calls, individual calls and SDS between connected base stations.
//!
//! Inputs are raw Brew messages per connection, outputs are raw Brew messages per connection,
//! collected in an outbox. Every session the core opens towards a base station gets a fresh
//! UUID, so sessions are always looked up by (connection, UUID) and one base station can never
//! address another's sessions.

mod group_call;
mod indiv_call;
mod registry;
mod sds;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use tetra_netcom::protocols::brew::codec::{self, parse_brew_message};
use tetra_netcom::protocols::brew::protocol::*;
use tracing::{debug, info, trace, warn};
use uuid::Uuid;

use crate::config::{ClientAuthorization, ClientProfile, Timers};
use group_call::GroupCall;
use indiv_call::IndivCall;
use registry::Registry;
use sds::{PendingSds, SdsRoute};

pub type ConnId = u64;

/// Disconnect cause values, ETSI EN 300 392-2 clause 14.8.18.
pub(crate) mod cause {
    pub const CALLED_PARTY_BUSY: u8 = 2;
    pub const CALLED_PARTY_NOT_REACHABLE: u8 = 3;
    pub const REQUESTED_SERVICE_NOT_AVAILABLE: u8 = 8;
    pub const EXPIRY_OF_TIMER: u8 = 13;
    pub const SWMI_REQUESTED_DISCONNECTION: u8 = 14;
    pub const CONCURRENT_SET_UP_NOT_SUPPORTED: u8 = 21;
}

/// One end of a session: a connection and the UUID the session has on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Leg {
    pub conn: ConnId,
    pub uuid: Uuid,
}

/// What a (connection, UUID) session belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Session {
    /// The base station feeding a group transmission
    GroupTalker(u32),
    /// A base station receiving a group transmission
    GroupLeg(u32),
    /// One side of an individual call
    Individual { call: u64, side: usize },
}

pub struct Core {
    timers: Timers,
    conns: HashMap<ConnId, Arc<ClientProfile>>,
    registry: Registry,
    sessions: HashMap<Leg, Session>,
    group_calls: HashMap<u32, GroupCall>,
    indiv_calls: HashMap<u64, IndivCall>,
    next_call_id: u64,
    sds_pending: HashMap<Leg, PendingSds>,
    sds_routes: HashMap<Leg, SdsRoute>,
    outbox: Vec<(ConnId, Vec<u8>)>,
    dtmf_signalling: HashSet<ConnId>,
}

impl Core {
    pub fn new(timers: Timers) -> Self {
        Self {
            timers,
            conns: HashMap::new(),
            registry: Registry::default(),
            sessions: HashMap::new(),
            group_calls: HashMap::new(),
            indiv_calls: HashMap::new(),
            next_call_id: 1,
            sds_pending: HashMap::new(),
            sds_routes: HashMap::new(),
            outbox: Vec::new(),
            dtmf_signalling: HashSet::new(),
        }
    }

    /// A base station authenticated as `profile` connected.
    pub fn attach(&mut self, conn: ConnId, profile: Arc<ClientProfile>) {
        debug!("{} attached as conn {}", profile.name, conn);
        self.conns.insert(conn, profile);
        self.dtmf_signalling.remove(&conn);
    }

    /// A base station disconnected: forget its subscribers and tear down what it took part in.
    pub fn detach(&mut self, conn: ConnId) {
        let Some(profile) = self.conns.remove(&conn) else {
            return;
        };
        self.dtmf_signalling.remove(&conn);
        let lost_groups = self.registry.purge(conn);
        debug!(
            "{} detached (conn {}), {} subscriber(s) remain registered",
            profile.name,
            conn,
            self.registry.len()
        );

        let talking: Vec<u32> = self
            .group_calls
            .iter()
            .filter(|(_, c)| c.talker.conn == conn)
            .map(|(g, _)| *g)
            .collect();
        for gssi in talking {
            self.end_group_call(gssi, 0);
        }
        self.groups_changed(lost_groups);

        let calls: Vec<u64> = self
            .indiv_calls
            .iter()
            .filter(|(_, c)| c.legs.iter().any(|l| l.conn == conn))
            .map(|(id, _)| *id)
            .collect();
        for id in calls {
            self.release_individual(id, cause::SWMI_REQUESTED_DISCONNECTION);
        }

        self.detach_sds(conn);
        self.sessions.retain(|leg, _| leg.conn != conn);
    }

    /// Handle one raw Brew message from `conn`.
    pub fn handle(&mut self, conn: ConnId, data: &[u8], now: Instant) {
        if !self.conns.contains_key(&conn) {
            return;
        }
        let msg = match parse_brew_message(data) {
            Ok(msg) => msg,
            Err(e) => {
                warn!("{}: malformed message ({} bytes): {}", self.name(conn), data.len(), e);
                self.send(conn, codec::build_error(BREW_TYPE_MALFORMED, error_context(data)));
                return;
            }
        };

        match msg {
            BrewMessage::Subscriber(sub) => self.on_subscriber(conn, sub),
            BrewMessage::CallControl(cc) => {
                let leg = Leg { conn, uuid: cc.identifier };
                match (cc.call_state, cc.payload) {
                    (CALL_STATE_GROUP_TX, BrewCallPayload::GroupTransmission(gt)) => self.on_group_tx(leg, gt, data, now),
                    (CALL_STATE_GROUP_IDLE, payload) => {
                        let cause = if let BrewCallPayload::Cause(c) = payload { c } else { 0 };
                        self.on_group_idle(leg, cause)
                    }
                    (CALL_STATE_SHORT_TRANSFER, BrewCallPayload::ShortTransfer { source, destination }) => {
                        self.on_short_transfer(leg, source, destination, now)
                    }
                    (CALL_STATE_SETUP_REQUEST, BrewCallPayload::CircularCall(call)) => self.on_setup_request(leg, &call, data, now),
                    _ => self.relay_individual(leg, data),
                }
            }
            BrewMessage::Frame(frame) => {
                let leg = Leg {
                    conn,
                    uuid: frame.identifier,
                };
                match frame.frame_type {
                    FRAME_TYPE_TRAFFIC_CHANNEL => self.on_voice(leg, data, now),
                    FRAME_TYPE_SDS_TRANSFER => self.on_sds_transfer(leg, frame.length_bits, &frame.data, data, now),
                    FRAME_TYPE_SDS_REPORT => self.on_sds_report(leg, frame.data.first().copied().unwrap_or(0)),
                    FRAME_TYPE_DTMF_DATA => self.relay_individual(leg, data),
                    FRAME_TYPE_DTMF_SIGNALLING => self.on_dtmf_signalling(leg, &frame, data),
                    other => debug!("{}: ignoring frame type {} uuid={}", self.name(conn), other, frame.identifier),
                }
            }
            BrewMessage::Error(err) => {
                warn!(
                    "{}: reported error type {} ({} bytes)",
                    self.name(conn),
                    err.error_type,
                    err.data.len()
                )
            }
            BrewMessage::Service(svc) => match codec::is_dtmf_capability(&svc) {
                Ok(true) => {
                    self.dtmf_signalling.insert(conn);
                }
                Ok(false) => debug!("{}: ignoring service message {}", self.name(conn), svc.service_type),
                Err(error) => {
                    warn!("{}: {error}", self.name(conn));
                    self.send(conn, codec::build_error(BREW_TYPE_MALFORMED, error_context(data)));
                }
            },
        }
    }

    /// Run timers.
    pub fn tick(&mut self, now: Instant) {
        self.expire_group_calls(now);
        self.expire_individual_calls(now);
        self.expire_sds(now);
    }

    /// Messages produced since the last call, in order, with their destination connection.
    pub fn take_outbox(&mut self) -> Vec<(ConnId, Vec<u8>)> {
        std::mem::take(&mut self.outbox)
    }

    fn send(&mut self, conn: ConnId, data: Vec<u8>) {
        if self.conns.contains_key(&conn) {
            self.outbox.push((conn, data));
        }
    }

    /// Forward a raw call control or frame message onto another session.
    fn relay(&mut self, data: &[u8], to: Leg) {
        let mut data = data.to_vec();
        if codec::rewrite_session(&mut data, &to.uuid) {
            self.send(to.conn, data);
        }
    }

    fn name(&self, conn: ConnId) -> String {
        self.conns.get(&conn).map_or_else(|| format!("conn {}", conn), |p| p.name.clone())
    }

    fn profile(&self, conn: ConnId) -> Option<Arc<ClientProfile>> {
        self.conns.get(&conn).cloned()
    }

    fn may(&self, conn: ConnId, authorization: ClientAuthorization) -> bool {
        self.conns.get(&conn).is_some_and(|p| p.may(authorization))
    }

    /// Tell `conn` that the message `data` was refused for lack of authorization.
    fn restricted(&mut self, conn: ConnId, data: &[u8]) {
        self.send(conn, codec::build_error(BREW_TYPE_RESTRICTED, error_context(data)));
    }

    fn new_session(&mut self, conn: ConnId, session: Session) -> Leg {
        let leg = Leg {
            conn,
            uuid: Uuid::new_v4(),
        };
        self.sessions.insert(leg, session);
        leg
    }

    fn on_voice(&mut self, leg: Leg, data: &[u8], now: Instant) {
        match self.sessions.get(&leg).copied() {
            Some(Session::GroupTalker(gssi)) => self.relay_group_voice(gssi, data, now),
            Some(Session::Individual { .. }) => self.relay_individual(leg, data),
            _ => trace!(
                "{}: dropping voice on uuid={} without a routed session",
                self.name(leg.conn),
                leg.uuid
            ),
        }
    }

    fn on_subscriber(&mut self, conn: ConnId, msg: BrewSubscriberMessage) {
        let Some(profile) = self.profile(conn) else { return };
        let issi = msg.number;
        match msg.msg_type {
            BREW_SUBSCRIBER_REGISTER | BREW_SUBSCRIBER_REREGISTER => {
                let moved = self.registry.location(issi) != Some(conn);
                let lost = self.registry.register(issi, conn, msg.msg_type == BREW_SUBSCRIBER_REGISTER);
                if moved {
                    info!("ISSI {} registered at {}", issi, profile.name);
                } else {
                    debug!("ISSI {} re-registered at {}", issi, profile.name);
                }
                self.groups_changed(lost);
            }
            BREW_SUBSCRIBER_DEREGISTER => {
                if let Some(lost) = self.registry.deregister(issi, conn) {
                    info!("ISSI {} deregistered from {}", issi, profile.name);
                    self.groups_changed(lost);
                }
            }
            BREW_SUBSCRIBER_AFFILIATE => {
                if self.registry.location(issi) != Some(conn) {
                    // Affiliation implies presence; take over a registration held elsewhere.
                    let lost = self.registry.register(issi, conn, true);
                    self.groups_changed(lost);
                }
                let added = self.registry.affiliate(issi, conn, &msg.groups);
                if !added.is_empty() {
                    info!("ISSI {} at {} affiliated to {:?}", issi, profile.name, added);
                }
                self.groups_changed(added);
            }
            BREW_SUBSCRIBER_DEAFFILIATE => {
                let removed = self.registry.deaffiliate(issi, conn, &msg.groups);
                if !removed.is_empty() {
                    info!("ISSI {} at {} deaffiliated from {:?}", issi, profile.name, removed);
                }
                self.groups_changed(removed);
            }
            other => debug!("{}: ignoring subscriber message type {}", profile.name, other),
        }
    }

    /// Affiliations to these groups changed: bring active calls on them up to date.
    fn groups_changed(&mut self, groups: impl IntoIterator<Item = u32>) {
        for gssi in groups {
            self.refresh_group_legs(gssi);
        }
    }
}

/// The part of a refused message echoed in an error: its class, type and session, if any.
fn error_context(data: &[u8]) -> &[u8] {
    &data[..data.len().min(18)]
}

#[cfg(test)]
pub(crate) mod test_support {
    use std::time::Duration;

    use super::*;

    pub const A: ConnId = 1;
    pub const B: ConnId = 2;
    pub const C: ConnId = 3;

    pub fn timers() -> Timers {
        Timers {
            group_tx_timeout: Duration::from_secs(10),
            setup_timeout: Duration::from_secs(60),
            sds_timeout: Duration::from_secs(30),
        }
    }

    /// A core with unrestricted connections A, B and C.
    pub fn core() -> Core {
        let mut core = Core::new(timers());
        for (conn, name) in [(A, "A"), (B, "B"), (C, "C")] {
            core.attach(conn, ClientProfile::unrestricted(name));
        }
        core
    }

    impl Core {
        /// Parsed outbox, emptied.
        pub fn drain(&mut self) -> Vec<(ConnId, BrewMessage)> {
            self.take_outbox()
                .into_iter()
                .map(|(conn, data)| (conn, parse_brew_message(&data).expect("core sends valid messages")))
                .collect()
        }

        /// Register `issi` on `conn` and affiliate it to `groups`.
        pub fn subscribe(&mut self, conn: ConnId, issi: u32, groups: &[u32], now: Instant) {
            self.handle(conn, &codec::build_subscriber_register(issi, &[]), now);
            if !groups.is_empty() {
                self.handle(conn, &codec::build_subscriber_affiliate(issi, groups), now);
            }
        }
    }

    pub fn call_states(out: &[(ConnId, BrewMessage)]) -> Vec<(ConnId, u8, Uuid)> {
        out.iter()
            .filter_map(|(conn, m)| match m {
                BrewMessage::CallControl(cc) => Some((*conn, cc.call_state, cc.identifier)),
                _ => None,
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;

    #[test]
    fn test_malformed_message_is_answered_with_error() {
        let mut core = core();
        core.handle(A, &[0x99, 0x01], Instant::now());
        let out = core.drain();
        assert!(matches!(out.as_slice(), [(A, BrewMessage::Error(e))] if e.error_type == BREW_TYPE_MALFORMED));
    }

    #[test]
    fn test_unauthorized_group_call_is_refused() {
        let mut core = Core::new(timers());
        for (conn, name, authorizations) in [(A, "A", [ClientAuthorization::Sds].into()), (B, "B", Default::default())] {
            core.attach(
                conn,
                Arc::new(ClientProfile {
                    username: name.into(),
                    name: name.into(),
                    authorizations,
                }),
            );
        }
        let now = Instant::now();
        core.subscribe(A, 1000, &[91], now);
        core.subscribe(B, 2000, &[91], now);
        assert_eq!(core.registry.conns_for_group(91).len(), 2, "any ISSI and group may register");
        core.drain();

        let tx = codec::build_group_tx(&Uuid::new_v4(), 1000, 91, 0, 0);
        core.handle(A, &tx, now);
        let out = core.drain();
        assert!(matches!(out.as_slice(), [(A, BrewMessage::Error(e))] if e.error_type == BREW_TYPE_RESTRICTED));
    }

    #[test]
    fn test_unattached_connection_is_ignored() {
        let mut core = core();
        core.handle(99, &codec::build_subscriber_register(100, &[]), Instant::now());
        assert!(!core.registry.location(100).is_some());
        assert!(core.drain().is_empty());
    }
}
