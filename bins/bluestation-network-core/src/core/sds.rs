//! SDS routing.
//!
//! A base station sends an SDS as a SHORT_TRANSFER header followed by an SDS_TRANSFER frame on
//! the same session. The core forwards it to the base station of the destination ISSI on a new
//! session and relays that base station's SDS_REPORT back to the sender. A destination that is
//! not a registered ISSI but a group with affiliated members is fanned out without reports.
//! A transfer that fails, including one that times out, is reported to the sender as failed.

use std::time::Instant;

use tetra_netcom::protocols::brew::codec;
use tetra_netcom::protocols::brew::protocol::BREW_SDS_MAX_BITS;
use tracing::{debug, info, warn};
use uuid::Uuid;

use super::{ConnId, Core, Leg};
use crate::config::ClientAuthorization;

/// Delivery status values reported to the sender, ETSI EN 300 392-2 table 29.16.
pub(crate) mod status {
    pub const SENT_TO_GROUP: u8 = 0b0000_0101;
    pub const SOURCE_NOT_AUTHORIZED: u8 = 0b0100_0011;
    pub const DESTINATION_NOT_AUTHORIZED: u8 = 0b0100_0100;
    pub const UNKNOWN_DESTINATION: u8 = 0b0100_0101;
    pub const DELIVERY_FAILED: u8 = 0b0100_1010;
}

/// SHORT_TRANSFER header awaiting its SDS_TRANSFER payload
#[derive(Debug)]
pub(super) struct PendingSds {
    source: u32,
    destination: u32,
    received_at: Instant,
}

/// Where to relay the report for a forwarded SDS
#[derive(Debug)]
pub(super) struct SdsRoute {
    origin: Leg,
    sent_at: Instant,
}

impl Core {
    pub(super) fn on_short_transfer(&mut self, leg: Leg, source: u32, destination: u32, now: Instant) {
        self.sds_pending.insert(
            leg,
            PendingSds {
                source,
                destination,
                received_at: now,
            },
        );
    }

    pub(super) fn on_sds_transfer(&mut self, leg: Leg, length_bits: u16, payload: &[u8], data: &[u8], now: Instant) {
        let Some(PendingSds { source, destination, .. }) = self.sds_pending.remove(&leg) else {
            warn!(
                "{}: SDS_TRANSFER uuid={} without SHORT_TRANSFER, dropping",
                self.name(leg.conn),
                leg.uuid
            );
            return;
        };
        let Some(profile) = self.profile(leg.conn) else { return };
        let report = |core: &mut Core, status: u8| core.send(leg.conn, codec::build_sds_report(&leg.uuid, status));

        if !profile.may(ClientAuthorization::Sds) {
            info!("{}: SDS from {} not allowed, refusing", profile.name, source);
            self.restricted(leg.conn, data);
            return report(self, status::SOURCE_NOT_AUTHORIZED);
        }
        if length_bits > BREW_SDS_MAX_BITS || payload.len() * 8 < length_bits as usize {
            warn!(
                "{}: SDS {} -> {} with invalid length {} bits",
                profile.name, source, destination, length_bits
            );
            return report(self, status::DELIVERY_FAILED);
        }

        if let Some(dest_conn) = self.registry.location(destination) {
            if !self.may(dest_conn, ClientAuthorization::Sds) {
                return report(self, status::DESTINATION_NOT_AUTHORIZED);
            }
            let uuid = self.deliver_sds(dest_conn, source, destination, length_bits, payload);
            info!(
                "SDS {} at {} -> {} at {} ({} bits)",
                source,
                profile.name,
                destination,
                self.name(dest_conn),
                length_bits
            );
            self.sds_routes
                .insert(Leg { conn: dest_conn, uuid }, SdsRoute { origin: leg, sent_at: now });
            return;
        }

        let members: Vec<ConnId> = self
            .registry
            .conns_for_group(destination)
            .into_iter()
            .filter(|c| *c != leg.conn && self.may(*c, ClientAuthorization::Sds))
            .collect();
        if members.is_empty() {
            info!("{}: SDS {} -> {}: unknown destination", profile.name, source, destination);
            return report(self, status::UNKNOWN_DESTINATION);
        }
        info!(
            "SDS {} at {} -> group {} at {} cell(s)",
            source,
            profile.name,
            destination,
            members.len()
        );
        for conn in members {
            self.deliver_sds(conn, source, destination, length_bits, payload);
        }
        report(self, status::SENT_TO_GROUP);
    }

    pub(super) fn on_sds_report(&mut self, leg: Leg, status: u8) {
        let Some(route) = self.sds_routes.remove(&leg) else {
            debug!("{}: SDS_REPORT uuid={} for no forwarded SDS", self.name(leg.conn), leg.uuid);
            return;
        };
        debug!("SDS report status {} from {} relayed", status, self.name(leg.conn));
        self.send(route.origin.conn, codec::build_sds_report(&route.origin.uuid, status));
    }

    /// A transfer that does not complete in time has failed, and the SwMI reports a failed
    /// transfer to the originator (ETSI EN 300 392-2 clause 29.3.3.6.3). The originator gets no
    /// further report for it: a late report from the destination is dropped.
    pub(super) fn expire_sds(&mut self, now: Instant) {
        let timeout = self.timers.sds_timeout;
        let mut failed = Vec::new();
        self.sds_pending.retain(|leg, p| {
            let keep = now.duration_since(p.received_at) < timeout;
            if !keep {
                warn!("SHORT_TRANSFER uuid={} on conn {} never got its payload", leg.uuid, leg.conn);
                failed.push(*leg);
            }
            keep
        });
        self.sds_routes.retain(|dest, r| {
            let keep = now.duration_since(r.sent_at) < timeout;
            if !keep {
                warn!("SDS uuid={} on conn {} never got a report", dest.uuid, dest.conn);
                failed.push(r.origin);
            }
            keep
        });
        for origin in failed {
            self.send(origin.conn, codec::build_sds_report(&origin.uuid, status::DELIVERY_FAILED));
        }
    }

    pub(super) fn detach_sds(&mut self, conn: ConnId) {
        self.sds_pending.retain(|leg, _| leg.conn != conn);
        let undeliverable: Vec<Leg> = self
            .sds_routes
            .iter()
            .filter(|(dest, _)| dest.conn == conn)
            .map(|(_, r)| r.origin)
            .collect();
        self.sds_routes.retain(|dest, r| dest.conn != conn && r.origin.conn != conn);
        for origin in undeliverable {
            self.send(origin.conn, codec::build_sds_report(&origin.uuid, status::DELIVERY_FAILED));
        }
    }

    /// Send an SDS to `conn` on a new session; returns the session.
    fn deliver_sds(&mut self, conn: ConnId, source: u32, destination: u32, length_bits: u16, payload: &[u8]) -> Uuid {
        let uuid = Uuid::new_v4();
        self.send(conn, codec::build_short_transfer(&uuid, source, destination));
        self.send(conn, codec::build_sds_frame(&uuid, length_bits, payload));
        uuid
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tetra_netcom::protocols::brew::protocol::*;

    use super::super::test_support::*;
    use super::*;

    fn send_sds(core: &mut Core, conn: ConnId, source: u32, destination: u32, now: Instant) -> Uuid {
        let uuid = Uuid::new_v4();
        core.handle(conn, &codec::build_short_transfer(&uuid, source, destination), now);
        core.handle(conn, &codec::build_sds_frame(&uuid, 16, &[0xab, 0xcd]), now);
        uuid
    }

    fn report_status(out: &[(ConnId, BrewMessage)], to: ConnId, uuid: Uuid) -> Option<u8> {
        out.iter().find_map(|(c, m)| match m {
            BrewMessage::Frame(f) if *c == to && f.frame_type == FRAME_TYPE_SDS_REPORT && f.identifier == uuid => Some(f.data[0]),
            _ => None,
        })
    }

    #[test]
    fn test_individual_sds_is_forwarded_and_report_relayed() {
        let now = Instant::now();
        let mut core = core();
        core.subscribe(A, 100, &[], now);
        core.subscribe(B, 200, &[], now);
        core.drain();

        let origin = send_sds(&mut core, A, 100, 200, now);
        let out = core.drain();
        let [(B, BrewMessage::CallControl(header)), (B, BrewMessage::Frame(frame))] = out.as_slice() else {
            panic!("{out:?}")
        };
        assert!(matches!(
            header.payload,
            BrewCallPayload::ShortTransfer {
                source: 100,
                destination: 200
            }
        ));
        assert_eq!(frame.identifier, header.identifier);
        assert_ne!(frame.identifier, origin);
        assert_eq!((frame.length_bits, frame.data.as_slice()), (16, [0xab, 0xcd].as_slice()));

        core.handle(B, &codec::build_sds_report(&frame.identifier, 0), now);
        assert_eq!(report_status(&core.drain(), A, origin), Some(0));
        assert!(core.sds_routes.is_empty());
    }

    #[test]
    fn test_unknown_destination_and_group_fan_out() {
        let now = Instant::now();
        let mut core = core();
        core.subscribe(A, 100, &[91], now);
        core.subscribe(B, 200, &[91], now);
        core.subscribe(C, 300, &[91], now);
        core.drain();

        let uuid = send_sds(&mut core, A, 100, 555, now);
        assert_eq!(report_status(&core.drain(), A, uuid), Some(status::UNKNOWN_DESTINATION));

        let uuid = send_sds(&mut core, A, 100, 91, now);
        let out = core.drain();
        let frames: Vec<ConnId> = out
            .iter()
            .filter(|(_, m)| matches!(m, BrewMessage::Frame(f) if f.frame_type == FRAME_TYPE_SDS_TRANSFER))
            .map(|(c, _)| *c)
            .collect();
        assert_eq!(frames, vec![B, C]);
        assert_eq!(report_status(&out, A, uuid), Some(status::SENT_TO_GROUP));
    }

    #[test]
    fn test_payload_without_header_and_expiry() {
        let now = Instant::now();
        let mut core = core();
        core.subscribe(B, 200, &[], now);
        core.drain();

        core.handle(A, &codec::build_sds_frame(&Uuid::new_v4(), 8, &[1]), now);
        assert!(core.drain().is_empty());

        let uuid = Uuid::new_v4();
        core.handle(A, &codec::build_short_transfer(&uuid, 100, 200), now);
        core.tick(now + Duration::from_secs(29));
        assert!(core.drain().is_empty());
        core.tick(now + Duration::from_secs(30));
        assert_eq!(report_status(&core.drain(), A, uuid), Some(status::DELIVERY_FAILED));
        core.handle(A, &codec::build_sds_frame(&uuid, 8, &[1]), now);
        assert!(core.drain().is_empty(), "expired header is forgotten");
    }

    #[test]
    fn test_missing_report_fails_delivery_and_late_report_is_dropped() {
        let now = Instant::now();
        let mut core = core();
        core.subscribe(B, 200, &[], now);
        core.drain();
        let origin = send_sds(&mut core, A, 100, 200, now);
        let forwarded = core
            .drain()
            .into_iter()
            .find_map(|(_, m)| match m {
                BrewMessage::Frame(f) => Some(f.identifier),
                _ => None,
            })
            .unwrap();

        core.tick(now + Duration::from_secs(30));
        assert_eq!(report_status(&core.drain(), A, origin), Some(status::DELIVERY_FAILED));

        core.handle(B, &codec::build_sds_report(&forwarded, 0), now);
        assert!(core.drain().is_empty());
    }

    #[test]
    fn test_destination_disconnect_fails_pending_report() {
        let now = Instant::now();
        let mut core = core();
        core.subscribe(B, 200, &[], now);
        core.drain();
        let origin = send_sds(&mut core, A, 100, 200, now);
        core.drain();
        core.detach(B);
        assert_eq!(report_status(&core.drain(), A, origin), Some(status::DELIVERY_FAILED));
    }
}
