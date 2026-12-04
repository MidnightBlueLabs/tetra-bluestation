//! MM-side subscriber state management.
//!
//! Keeps no bookkeeping of its own: every subscriber fact lives in the shared
//! [`SubscriberStore`](tetra_config::bluestation_bs::SubscriberStore). Together
//! with the auth flow, which adds subscribers once they are accepted, this
//! type is the only place MM touches that store, so the telemetry that goes
//! with subscriber changes stays in one spot instead of being spread across
//! the PDU handlers.

use std::collections::HashSet;
use std::time::UNIX_EPOCH;

use tetra_config::bluestation_bs::{StackState, Subscriber};
use tetra_pdus::mm::enums::energy_saving_mode::EnergySavingMode;
use tetra_pdus::mm::fields::class_of_ms::ClassOfMs;

use crate::netcom::telemetry::TelemetrySink;
use crate::send_telemetry_if_needed;
use tetra_netcom::protocols::netcom::convert::ToWire;
use tetra_netcom::protocols::netcom::telemetry::{MsInfo, TelemetryEvent, TelemetryEventType};

pub struct MmClientMgr {
    state: StackState,
    telemetry_sink: Option<TelemetrySink>,
}

impl MmClientMgr {
    pub fn new(state: StackState, telemetry_sink: Option<TelemetrySink>) -> Self {
        Self { state, telemetry_sink }
    }

    // -----------------------------------------------------------------------
    // Lookups
    // -----------------------------------------------------------------------

    pub fn is_registered(&self, issi: u32) -> bool {
        self.state.with_subscribers(|s| s.is_registered(issi))
    }

    pub fn attached_groups(&self, issi: u32) -> Option<HashSet<u32>> {
        self.state.with_subscribers(|s| s.get_attached_groups(issi))
    }

    pub fn group_has_local_attached_mses(&self, gssi: u32) -> bool {
        self.state.with_subscribers(|s| s.group_has_local_attached_mses(gssi))
    }

    fn ms_info(subscriber: &Subscriber) -> MsInfo {
        let mut attached_groups: Vec<u32> = subscriber.attached_groups.iter().copied().collect();
        attached_groups.sort_unstable();
        MsInfo {
            issi: subscriber.issi,
            authenticated: subscriber.authenticated,
            cipher: subscriber.get_cipher().to_wire(),
            attached_groups,
            registered_unix_ms: subscriber
                .registered_at
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_millis() as u64),
        }
    }

    /// State of every registered subscriber, sorted by ISSI, for a full MS state snapshot.
    pub fn ms_infos(&self) -> Vec<MsInfo> {
        let mut infos: Vec<MsInfo> = self
            .state
            .with_subscribers(|s| s.get_subscribers().values().map(Self::ms_info).collect());
        infos.sort_by_key(|i| i.issi);
        infos
    }

    // -----------------------------------------------------------------------
    // Registration
    // -----------------------------------------------------------------------

    /// Announce a registration the auth flow accepted into the store, either of a new
    /// subscriber or a re-registration of a known one.
    pub fn announce_registration(&mut self, issi: u32) {
        let Some(sink) = &self.telemetry_sink else {
            return;
        };
        if !sink.event_has_subscribers(TelemetryEventType::MsState) {
            return;
        }
        match self.state.with_subscribers(|s| s.get_subscriber(issi).map(Self::ms_info)) {
            Some(ms) => sink.send(TelemetryEvent::MsRegistration { ms }),
            None => tracing::warn!("announce_registration: ISSI {} not in subscriber store", issi),
        }
    }

    /// Remove a subscriber. Returns its last state, or `None` if it was not
    /// registered.
    pub fn deregister(&mut self, issi: u32) -> Option<Subscriber> {
        let subscriber = self.state.with_subscribers(|s| s.deregister(issi))?;
        send_telemetry_if_needed!(
            self.telemetry_sink,
            TelemetryEventType::MsState,
            TelemetryEvent::MsDeregistration { issi }
        );
        Some(subscriber)
    }

    // -----------------------------------------------------------------------
    // Group attachment
    // -----------------------------------------------------------------------

    /// Returns true if the subscriber is now newly attached to the group.
    pub fn group_attach(&mut self, issi: u32, gssi: u32) -> bool {
        match self.state.with_subscribers(|s| s.group_attach(issi, gssi)) {
            None => {
                tracing::warn!("group_attach: could not attach SSI {} to GSSI {}", issi, gssi);
                return false;
            }
            Some(false) => {
                tracing::warn!("group_attach: SSI {} already attached to GSSI {}", issi, gssi);
                return false;
            }
            Some(true) => {}
        }

        send_telemetry_if_needed!(
            self.telemetry_sink,
            TelemetryEventType::MsState,
            TelemetryEvent::MsGroupAttach { issi, gssis: vec![gssi] }
        );
        true
    }

    /// Returns true if the subscriber was attached and is now detached.
    pub fn group_detach(&mut self, issi: u32, gssi: u32) -> bool {
        if self.state.with_subscribers(|s| s.group_detach(issi, gssi)).is_none() {
            tracing::warn!("group_detach: SSI {} either not registered or not attached to GSSI {}", issi, gssi);
            return false;
        }

        send_telemetry_if_needed!(
            self.telemetry_sink,
            TelemetryEventType::MsState,
            TelemetryEvent::MsGroupDetach { issi, gssis: vec![gssi] }
        );
        true
    }

    /// Detach from every group. Returns the groups that were attached, or
    /// `None` if the subscriber is not known.
    pub fn group_detach_all(&mut self, issi: u32) -> Option<HashSet<u32>> {
        let groups = self.state.with_subscribers(|s| {
            let groups = s.get_attached_groups(issi);
            s.group_detach_all(issi);
            groups
        });

        let Some(groups) = groups else {
            tracing::warn!("group_detach_all: SSI {} not registered", issi);
            return None;
        };

        if !groups.is_empty() {
            send_telemetry_if_needed!(
                self.telemetry_sink,
                TelemetryEventType::MsState,
                TelemetryEvent::MsGroupDetach {
                    issi,
                    gssis: groups.iter().copied().collect(),
                }
            );
        }
        Some(groups)
    }

    // -----------------------------------------------------------------------
    // Per-subscriber properties
    // -----------------------------------------------------------------------

    /// Returns false if the subscriber is not known.
    pub fn set_energy_saving_mode(&mut self, issi: u32, mode: EnergySavingMode) -> bool {
        let ok = self.state.with_subscribers(|s| s.set_energy_saving_mode(issi, mode));
        if !ok {
            tracing::warn!("set_energy_saving_mode: ISSI {} not found in subscriber store", issi);
        }
        ok
    }

    /// Returns false if the subscriber is not known.
    pub fn set_class_of_ms(&mut self, issi: u32, class: Option<ClassOfMs>) -> bool {
        let ok = self.state.with_subscribers(|s| s.set_class_of_ms(issi, class));
        if !ok {
            tracing::warn!("set_class_of_ms: ISSI {} not found in subscriber store", issi);
        }
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mgr() -> MmClientMgr {
        MmClientMgr::new(StackState::new(), None)
    }

    fn registered(issi: u32) -> MmClientMgr {
        let m = mgr();
        m.state.with_subscribers(|s| s.register(issi, None, None));
        m
    }

    #[test]
    fn test_group_attach_and_detach() {
        let mut m = registered(7);

        assert!(m.group_attach(7, 100));
        assert!(!m.group_attach(7, 100), "second attach is a no-op");
        assert!(m.group_has_local_attached_mses(100));

        assert!(m.group_detach(7, 100));
        assert!(!m.group_detach(7, 100), "second detach is a no-op");
        assert!(!m.group_has_local_attached_mses(100));
    }

    #[test]
    fn test_group_operations_on_unknown_subscriber_are_refused() {
        let mut m = mgr();
        assert!(!m.group_attach(7, 100));
        assert!(!m.group_detach(7, 100));
        assert_eq!(m.group_detach_all(7), None);
        assert_eq!(m.attached_groups(7), None);
    }

    #[test]
    fn test_group_detach_all_reports_prior_groups() {
        let mut m = registered(7);
        m.group_attach(7, 100);
        m.group_attach(7, 101);

        assert_eq!(m.group_detach_all(7), Some(HashSet::from([100, 101])));
        assert_eq!(m.attached_groups(7), Some(HashSet::new()));
        assert_eq!(m.group_detach_all(7), Some(HashSet::new()), "idempotent");
    }

    #[test]
    fn test_deregister_returns_last_state() {
        let mut m = registered(7);
        m.group_attach(7, 100);

        let subscriber = m.deregister(7).expect("was registered");
        assert_eq!(subscriber.issi, 7);
        assert_eq!(subscriber.attached_groups, HashSet::from([100]));
        assert!(!m.is_registered(7));
        assert!(!m.group_has_local_attached_mses(100));

        assert!(m.deregister(7).is_none());
    }

    #[test]
    fn test_registration_telemetry_and_snapshot_carry_ms_info() {
        use crate::netcom::telemetry::telemetry_channel;
        use std::sync::atomic::Ordering;
        use tetra_crypto::components::aie::{AieAlg, keys::Dck};

        let (sink, source) = telemetry_channel();
        let slot = source.registry().register();
        slot.store(TelemetryEventType::MsState.bit(), Ordering::Relaxed);
        source.registry().republish();
        let mut m = MmClientMgr::new(StackState::new(), Some(sink));

        let dck = Dck { issi: 7, key: [1; 10] };
        m.state.with_subscribers(|s| s.register(7, Some(dck), Some(AieAlg::Tea2)));
        m.announce_registration(7);
        m.group_attach(7, 200);
        m.group_attach(7, 100);

        let Some(TelemetryEvent::MsRegistration { ms }) = source.try_recv() else {
            panic!("expected MsRegistration");
        };
        assert_eq!(ms.issi, 7);
        assert!(ms.authenticated);
        assert_eq!(ms.cipher, Some(AieAlg::Tea2.to_wire()));
        assert!(ms.attached_groups.is_empty());
        assert!(matches!(source.try_recv(), Some(TelemetryEvent::MsGroupAttach { issi: 7, .. })));
        assert!(matches!(source.try_recv(), Some(TelemetryEvent::MsGroupAttach { issi: 7, .. })));

        // An unauthenticated re-registration keeps the MS and its groups, but is reported as such.
        m.state.with_subscribers(|s| s.register(7, None, None));
        m.announce_registration(7);
        let Some(TelemetryEvent::MsRegistration { ms }) = source.try_recv() else {
            panic!("expected MsRegistration");
        };
        assert!(!ms.authenticated);
        assert_eq!(ms.cipher, None);
        assert_eq!(ms.attached_groups, vec![100, 200]);
        assert_eq!(m.ms_infos(), vec![ms]);
    }

    #[test]
    fn test_properties_are_persisted() {
        let mut m = registered(7);

        assert!(m.set_energy_saving_mode(7, EnergySavingMode::StayAlive));
        assert!(m.set_class_of_ms(7, None));

        assert!(!m.set_energy_saving_mode(8, EnergySavingMode::StayAlive));
        assert!(!m.set_class_of_ms(8, None));
    }
}
