//! Per-base-station view of the registered MSes, kept up to date from MS state
//! telemetry and fully replaced by every MS state snapshot.

use std::collections::BTreeMap;

use tetra_netcom::protocols::netcom::telemetry::{MsInfo, TelemetryEvent};

#[derive(Debug, Default)]
pub struct MsMap {
    mses: BTreeMap<u32, MsInfo>,
}

impl MsMap {
    /// Apply an MS state telemetry event. Other events are ignored.
    pub fn apply(&mut self, event: &TelemetryEvent) {
        match event {
            TelemetryEvent::MsRegistration { ms } => {
                self.mses.insert(ms.issi, ms.clone());
            }
            TelemetryEvent::MsDeregistration { issi } => {
                self.mses.remove(issi);
            }
            TelemetryEvent::MsGroupAttach { issi, gssis } => match self.mses.get_mut(issi) {
                Some(ms) => {
                    ms.attached_groups.extend(gssis);
                    ms.attached_groups.sort_unstable();
                    ms.attached_groups.dedup();
                }
                None => tracing::warn!("group attach for untracked ISSI {}", issi),
            },
            TelemetryEvent::MsGroupDetach { issi, gssis } => match self.mses.get_mut(issi) {
                Some(ms) => ms.attached_groups.retain(|g| !gssis.contains(g)),
                None => tracing::warn!("group detach for untracked ISSI {}", issi),
            },
            _ => {}
        }
    }

    /// Replace the whole map with an authoritative snapshot from the base station.
    pub fn replace(&mut self, mses: &[MsInfo]) {
        self.mses = mses.iter().map(|m| (m.issi, m.clone())).collect();
    }

    pub fn len(&self) -> usize {
        self.mses.len()
    }

    pub fn mses(&self) -> Vec<MsInfo> {
        self.mses.values().cloned().collect()
    }

    pub fn contains(&self, issi: u32) -> bool {
        self.mses.contains_key(&issi)
    }

    /// ISSIs attached to a group, ascending.
    pub fn attached_to(&self, gssi: u32) -> Vec<u32> {
        self.mses
            .values()
            .filter(|ms| ms.attached_groups.contains(&gssi))
            .map(|ms| ms.issi)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetra_netcom::protocols::netcom::tetra::AieAlg;

    fn ms(issi: u32, groups: Vec<u32>) -> MsInfo {
        MsInfo {
            issi,
            authenticated: true,
            cipher: Some(AieAlg::Tea2),
            attached_groups: groups,
            registered_unix_ms: 0,
        }
    }

    #[test]
    fn registration_attach_detach_deregistration() {
        let mut map = MsMap::default();
        map.apply(&TelemetryEvent::MsRegistration { ms: ms(7, vec![]) });
        map.apply(&TelemetryEvent::MsGroupAttach {
            issi: 7,
            gssis: vec![300, 100],
        });
        map.apply(&TelemetryEvent::MsGroupAttach {
            issi: 7,
            gssis: vec![100, 200],
        });
        assert_eq!(map.mses(), vec![ms(7, vec![100, 200, 300])]);

        map.apply(&TelemetryEvent::MsGroupDetach { issi: 7, gssis: vec![200] });
        assert_eq!(map.mses(), vec![ms(7, vec![100, 300])]);

        map.apply(&TelemetryEvent::MsDeregistration { issi: 7 });
        assert!(map.mses().is_empty());
    }

    #[test]
    fn reregistration_replaces_tracked_state() {
        let mut map = MsMap::default();
        map.apply(&TelemetryEvent::MsRegistration { ms: ms(7, vec![100]) });
        let mut clear = ms(7, vec![]);
        clear.authenticated = false;
        clear.cipher = None;
        map.apply(&TelemetryEvent::MsRegistration { ms: clear.clone() });
        assert_eq!(map.mses(), vec![clear]);
    }

    #[test]
    fn snapshot_drops_mses_missing_from_it() {
        let mut map = MsMap::default();
        map.apply(&TelemetryEvent::MsRegistration { ms: ms(7, vec![]) });
        map.replace(&[ms(8, vec![1])]);
        assert_eq!(map.mses(), vec![ms(8, vec![1])]);
    }
}
