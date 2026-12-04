//! Per-base-station view of the active calls, kept up to date from call state
//! telemetry and fully replaced by every call state snapshot.

use std::collections::BTreeMap;

use tetra_netcom::protocols::netcom::telemetry::{CallInfo, TelemetryEvent};

#[derive(Debug, Default)]
pub struct CallMap {
    calls: BTreeMap<u16, CallInfo>,
}

impl CallMap {
    /// Apply a call state telemetry event. Other events are ignored.
    pub fn apply(&mut self, event: &TelemetryEvent) {
        match event {
            TelemetryEvent::CallStarted { call } => {
                if self.calls.insert(call.call_id, call.clone()).is_some() {
                    tracing::warn!("call_id {} started while still tracked; replacing stale call", call.call_id);
                }
            }
            TelemetryEvent::CallUpdated { call } => {
                self.calls.insert(call.call_id, call.clone());
            }
            TelemetryEvent::CallEnded { call_id, .. } => {
                self.calls.remove(call_id);
            }
            _ => {}
        }
    }

    /// Replace the whole map with an authoritative snapshot from the base station.
    pub fn replace(&mut self, calls: &[CallInfo]) {
        self.calls = calls.iter().map(|c| (c.call_id, c.clone())).collect();
    }

    pub fn calls(&self) -> Vec<CallInfo> {
        self.calls.values().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetra_netcom::protocols::netcom::telemetry::{CallKind, CallPhase};

    fn call(call_id: u16, caller: u32) -> CallInfo {
        CallInfo {
            call_id,
            kind: CallKind::Group,
            phase: CallPhase::Tx,
            caller,
            callee: 9000,
            floor: Some(caller),
            local_origin: true,
            mobile_terminated: false,
            duplex: false,
            hook_on_off: false,
            dl_slots: vec![2],
            ul_slots: vec![2],
            aie: None,
            e2ee: false,
            started_unix_ms: 0,
        }
    }

    #[test]
    fn started_replaces_hanging_call_with_same_id() {
        let mut map = CallMap::default();
        map.apply(&TelemetryEvent::CallStarted { call: call(5, 100) });
        map.apply(&TelemetryEvent::CallStarted { call: call(5, 200) });
        assert_eq!(map.calls(), vec![call(5, 200)]);
    }

    #[test]
    fn update_and_end() {
        let mut map = CallMap::default();
        map.apply(&TelemetryEvent::CallStarted { call: call(5, 100) });
        let mut updated = call(5, 100);
        updated.phase = CallPhase::Hangtime;
        updated.floor = None;
        map.apply(&TelemetryEvent::CallUpdated { call: updated.clone() });
        assert_eq!(map.calls(), vec![updated]);
        map.apply(&TelemetryEvent::CallEnded {
            call_id: 5,
            duration_ms: 10,
        });
        assert!(map.calls().is_empty());
    }

    #[test]
    fn snapshot_drops_calls_missing_from_it() {
        let mut map = CallMap::default();
        map.apply(&TelemetryEvent::CallStarted { call: call(5, 100) });
        map.apply(&TelemetryEvent::CallStarted { call: call(6, 101) });
        map.replace(&[call(6, 101), call(7, 102)]);
        assert_eq!(map.calls(), vec![call(6, 101), call(7, 102)]);
    }
}
