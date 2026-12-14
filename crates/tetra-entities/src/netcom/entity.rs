//! Entity-facing channel primitives.
//!
//! Each participating [`TetraEntity`] holds one [`NetcomEntityLink`]. Entities interface with the network in one of three ways:
//! - Receive [`NetcomRequest`]s, handle it, and send a [`NetcomResponse`] back to a networked component
//! - Send [`NetcomRequest`] to request info from a networked component, and after a while, receive a [`NetcomResponse`].
//! - Submit [`TelemetryEvent`]s for forwarding to a networked telemetry server.
//! - Receive the [`TelemetryEvent`]s an endpoint pushes and the broker routes to the entity,
//!   such as the subscriber provisioning updates for MM.

use crossbeam_channel::{Receiver, RecvTimeoutError, Sender};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use crate::netcom::telemetry::{SubscriptionRegistry, TelemetrySink, TelemetrySource};
use tetra_config::bluestation_bs::SharedProvisioningVersion;
use tetra_core::SharedTdmaTime;
use tetra_core::tetra_entities::TetraEntity;
use tetra_netcom::protocols::netcom::telemetry::TelemetryEvent;
use tetra_netcom::protocols::netcom::{request::NetcomRequest, response::NetcomResponse};

/// NetcomEntityLink — given to each relevant TetraEntity
pub struct NetcomEntityLink {
    cmd_rx: Receiver<NetcomRequest>,
    cmd_resp_tx: Sender<NetcomResponse>,
    query_tx: Sender<NetcomRequest>,
    query_resp_rx: Receiver<NetcomResponse>,
    telemetry_tx: Sender<TelemetryEvent>,
    telemetry_registry: Arc<SubscriptionRegistry>,
    remote_telemetry_rx: Receiver<TelemetryEvent>,
}

impl NetcomEntityLink {
    pub fn new(
        cmd_rx: Receiver<NetcomRequest>,
        cmd_resp_tx: Sender<NetcomResponse>,
        query_tx: Sender<NetcomRequest>,
        query_resp_rx: Receiver<NetcomResponse>,
        telemetry_tx: Sender<TelemetryEvent>,
        telemetry_registry: Arc<SubscriptionRegistry>,
        remote_telemetry_rx: Receiver<TelemetryEvent>,
    ) -> Self {
        Self {
            cmd_rx,
            cmd_resp_tx,
            query_tx,
            query_resp_rx,
            telemetry_tx,
            telemetry_registry,
            remote_telemetry_rx,
        }
    }

    /// Non-blocking: receive telemetry an endpoint pushed for this entity, if any.
    #[inline]
    pub fn try_recv_remote_telemetry(&self) -> Option<TelemetryEvent> {
        self.remote_telemetry_rx.try_recv().ok()
    }
    /// Non-blocking: receive a pending command, if any.
    #[inline]
    pub fn try_recv(&self) -> Option<NetcomRequest> {
        self.cmd_rx.try_recv().ok()
    }

    /// Blocking receive. Returns `None` when the dispatcher has been dropped.
    #[inline]
    pub fn recv(&self) -> Option<NetcomRequest> {
        self.cmd_rx.recv().ok()
    }

    /// Send a response back to the broker. Fire-and-forget.
    ///
    /// The handle must be the one the [`NetcomRequest`] arrived with; the broker
    /// uses it to find the endpoint that issued the command.
    #[inline]
    pub fn put_response(&self, response: NetcomResponse) {
        let _ = self.cmd_resp_tx.send(response);
    }

    /// Ask the network a question.
    ///
    /// The handle is the entity's own; the broker rewrites it for the wire and
    /// restores it on the way back. Exactly one [`NetcomResponse`] will
    /// follow, even if no endpoint can answer or none answers in time — in
    /// those cases it is a `NetcomResponse::Error`.
    #[inline]
    pub fn put_query(&self, query: NetcomRequest) {
        let _ = self.query_tx.send(query);
    }

    /// Non-blocking: collect an answer to an earlier [`Self::put_query`].
    #[inline]
    pub fn try_recv_query_response(&self) -> Option<NetcomResponse> {
        self.query_resp_rx.try_recv().ok()
    }

    /// Blocking with timeout: collect an answer to an earlier [`Self::put_query`]. Only for use
    /// outside the realtime stack, such as at startup.
    pub fn recv_query_response_timeout(&self, timeout: Duration) -> Result<NetcomResponse, RecvTimeoutError> {
        self.query_resp_rx.recv_timeout(timeout)
    }

    /// Emit a telemetry event. Fire-and-forget, lock-free.
    #[inline]
    pub fn put_telemetry(&self, event: TelemetryEvent) {
        let _ = self.telemetry_tx.send(event);
    }

    /// Cloneable sub-handle for subcomponents that only need to emit telemetry.
    pub fn telemetry_sink(&self) -> TelemetrySink {
        TelemetrySink::from_parts(self.telemetry_tx.clone(), Arc::clone(&self.telemetry_registry))
    }
}

/// Struct for control system construction and initialization
///
/// - `endpoints` is consumed by entities (one per TetraEntity).
/// - `cmd_senders` and `query_receivers` contain one element per TetraEntity, to be
///   provided in the TetraEntity constructor.
/// - `cmd_resp_receivers` and `query_senders` contain one element per TetraENtity,
///   to be provided in the TetraEntity constructor
/// - `telemetry_source` is owned solely by the ControlManager; entities push
///   into the matching sinks held inside their `NetcomEntityLink`s.
/// - `remote_telemetry_senders` deliver the telemetry endpoints push to the entity it is for.
/// - `dl_time` is a mirror of the stack's downlink time, to be attached to the
///   stack state by the stack and read by the ControlManager.
/// - `provisioning_version` is a mirror of the subscriber provisioning version the stack
///   applied, likewise attached by the stack and reported in `SystemState`.
pub struct NetcomEntityLinkCollection {
    pub endpoints: HashMap<TetraEntity, NetcomEntityLink>,
    pub cmd_senders: HashMap<TetraEntity, Sender<NetcomRequest>>,
    pub cmd_resp_receivers: HashMap<TetraEntity, Receiver<NetcomResponse>>,
    pub query_receivers: HashMap<TetraEntity, Receiver<NetcomRequest>>,
    pub query_resp_senders: HashMap<TetraEntity, Sender<NetcomResponse>>,
    pub telemetry_source: TelemetrySource,
    pub remote_telemetry_senders: HashMap<TetraEntity, Sender<TelemetryEvent>>,
    pub dl_time: SharedTdmaTime,
    pub provisioning_version: SharedProvisioningVersion,
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use crate::netcom::helpers;

    use super::*;

    fn take_endpoint(links: &mut NetcomEntityLinkCollection, entity: TetraEntity) -> NetcomEntityLink {
        links.endpoints.remove(&entity).expect("endpoint missing")
    }

    #[test]
    fn test_send_command_and_receive_response() {
        let mut links = helpers::build_all_links();
        let cmd_tx = links.cmd_senders.get(&TetraEntity::Mm).unwrap().clone();
        let resp_rx = links.cmd_resp_receivers.remove(&TetraEntity::Mm).unwrap();
        let endpoint = take_endpoint(&mut links, TetraEntity::Mm);

        cmd_tx
            .send(NetcomRequest::ControlLst {
                handle: 1,
                enter_lst: false,
            })
            .unwrap();

        let cmd = endpoint.try_recv().unwrap();
        assert!(matches!(
            cmd,
            NetcomRequest::ControlLst {
                handle: 1,
                enter_lst: false
            }
        ));

        endpoint.put_response(NetcomResponse::Ok { handle: 1 });
        let resp = resp_rx.try_recv().unwrap();
        let NetcomResponse::Ok { handle } = resp else {
            panic!("expected ControlLstResponse");
        };
        assert_eq!(handle, 1);
    }

    #[test]
    fn test_put_telemetry_reaches_source() {
        let mut links = helpers::build_all_links();
        let endpoint = take_endpoint(&mut links, TetraEntity::Mm);

        endpoint.put_telemetry(TelemetryEvent::MsDeregistration { issi: 999 });

        let ev = links.telemetry_source.try_recv().expect("event");
        assert!(matches!(ev, TelemetryEvent::MsDeregistration { issi: 999 }));
    }

    #[test]
    fn test_telemetry_sink_clone() {
        let mut links = helpers::build_all_links();
        let endpoint = take_endpoint(&mut links, TetraEntity::Cmce);

        let sink = endpoint.telemetry_sink();
        let sink2 = sink.clone();
        sink.send(TelemetryEvent::MsDeregistration { issi: 2 });
        sink2.send(TelemetryEvent::MsDeregistration { issi: 1 });

        assert!(matches!(
            links.telemetry_source.try_recv().unwrap(),
            TelemetryEvent::MsDeregistration { issi: 2 }
        ));
        assert!(matches!(
            links.telemetry_source.try_recv().unwrap(),
            TelemetryEvent::MsDeregistration { issi: 1 }
        ));
    }
}
