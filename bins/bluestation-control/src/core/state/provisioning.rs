//! What the control service holds of a subscriber service: a mirror of the subscriber
//! provisioning it serves, kept current through its telemetry, and its CCK identifiers. Both
//! live in memory only, for the current session, and are fetched again after a reconnect.
//!
//! The mirror is bounded by the provisioning the subscriber service holds; the CCK list by
//! [`CCK_LIST_MAX`].

use tetra_netcom::protocols::netcom::subscriber_provisioning::{
    SubscriberProvisioning, SubscriberProvisioningChange, SubscriberProvisioningSnapshot, SubscriberProvisioningVersion, UpdateOutcome,
};
use tetra_netcom::protocols::netcom::subscriber_service::CckInfo;
use tetra_netcom::protocols::netcom::tetra::AieAlg;

/// Most CCKs listed per subscriber service; the newest are kept.
pub const CCK_LIST_MAX: usize = 256;

/// A `GetSubscriberProvisioning { known }` request the session must send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProvisioningFetch {
    pub known: Option<SubscriberProvisioningVersion>,
}

/// What a mirror operation did.
#[derive(Debug, Default, PartialEq)]
pub struct MirrorUpdate {
    /// The mirrored provisioning changed
    pub changed: bool,
    /// The provisioning must be fetched (again)
    pub fetch: Option<ProvisioningFetch>,
    /// The subscriber service sent provisioning that can't be used
    pub error: Option<String>,
}

#[derive(Debug, Default)]
pub struct ProvisioningMirror {
    data: Option<SubscriberProvisioning>,
    fetching: bool,
    /// Latest version announced while the mirror could not follow it: before the first
    /// snapshot, or while a fetch is in flight
    pending: Option<SubscriberProvisioningVersion>,
}

impl ProvisioningMirror {
    pub fn get(&self) -> Option<&SubscriberProvisioning> {
        self.data.as_ref()
    }

    pub fn version(&self) -> Option<SubscriberProvisioningVersion> {
        self.data.as_ref().map(SubscriberProvisioning::version)
    }

    /// Start a fetch, unless one is in flight.
    pub fn start_fetch(&mut self) -> Option<ProvisioningFetch> {
        if self.fetching {
            return None;
        }
        self.fetching = true;
        Some(ProvisioningFetch { known: self.version() })
    }

    /// Follow a `SubscriberProvisioning` telemetry event.
    pub fn on_update(&mut self, version: SubscriberProvisioningVersion, change: Option<SubscriberProvisioningChange>) -> MirrorUpdate {
        let data = match self.data.as_mut() {
            Some(data) if !self.fetching => data,
            _ => {
                self.pending = Some(version);
                return MirrorUpdate {
                    fetch: self.start_fetch(),
                    ..Default::default()
                };
            }
        };
        match data.apply_update(version, change) {
            UpdateOutcome::Applied => MirrorUpdate {
                changed: true,
                ..Default::default()
            },
            UpdateOutcome::Known => MirrorUpdate::default(),
            UpdateOutcome::Resync => {
                self.pending = Some(version);
                MirrorUpdate {
                    fetch: self.start_fetch(),
                    ..Default::default()
                }
            }
        }
    }

    /// The answer to a fetch arrived. `snapshot` None means the mirror holds the current
    /// version already. Fetches again if a newer version was announced meanwhile.
    pub fn on_snapshot(&mut self, snapshot: Option<SubscriberProvisioningSnapshot>) -> MirrorUpdate {
        self.fetching = false;
        let pending = self.pending.take();
        let changed = match snapshot {
            Some(snapshot) => match SubscriberProvisioning::from_snapshot(snapshot) {
                Ok(provisioning) => {
                    self.data = Some(provisioning);
                    true
                }
                Err(e) => {
                    let changed = self.data.take().is_some();
                    return MirrorUpdate {
                        changed,
                        fetch: None,
                        error: Some(format!("invalid subscriber provisioning: {e}")),
                    };
                }
            },
            None if self.data.is_none() => {
                return MirrorUpdate {
                    error: Some("subscriber provisioning answer without a snapshot".to_string()),
                    ..Default::default()
                };
            }
            None => false,
        };
        let behind = match (pending, self.version()) {
            (Some(p), Some(v)) => p != v && !(p.generation == v.generation && p.revision < v.revision),
            _ => false,
        };
        MirrorUpdate {
            changed,
            fetch: if behind { self.start_fetch() } else { None },
            error: None,
        }
    }

    /// A fetch was refused or failed; the next announcement starts another.
    pub fn on_fetch_failed(&mut self) {
        self.fetching = false;
        self.pending = None;
    }
}

/// State of a subscriber service node.
#[derive(Debug, Default)]
pub struct SubscriberServiceState {
    pub provisioning: ProvisioningMirror,
    /// CCK identifiers, oldest first; None until listed
    pub ccks: Option<Vec<CckInfo>>,
    /// Air interface encryption algorithms talkgroups may require; none: encryption is disabled
    pub aie_algs: Vec<AieAlg>,
}

impl SubscriberServiceState {
    pub fn set_ccks(&mut self, mut ccks: Vec<CckInfo>) {
        if ccks.len() > CCK_LIST_MAX {
            ccks.drain(..ccks.len() - CCK_LIST_MAX);
        }
        self.ccks = Some(ccks);
    }
}

#[cfg(test)]
mod tests {
    use tetra_netcom::protocols::netcom::subscriber_provisioning::TgProfile;

    use super::*;

    fn v(generation: u64, revision: u64) -> SubscriberProvisioningVersion {
        SubscriberProvisioningVersion { generation, revision }
    }

    fn snapshot(version: SubscriberProvisioningVersion) -> SubscriberProvisioningSnapshot {
        SubscriberProvisioning::new(version).to_snapshot()
    }

    fn put_tg(gssi: u32) -> Option<SubscriberProvisioningChange> {
        Some(SubscriberProvisioningChange::PutTgProfile(TgProfile {
            gssi,
            label: format!("TG{gssi}"),
            encryption: None,
            etee: false,
            enabled: true,
        }))
    }

    fn fetch(known: Option<SubscriberProvisioningVersion>) -> Option<ProvisioningFetch> {
        Some(ProvisioningFetch { known })
    }

    #[test]
    fn changes_apply_in_order_and_gaps_resync() {
        let mut m = ProvisioningMirror::default();
        assert_eq!(m.start_fetch(), fetch(None));
        assert_eq!(m.start_fetch(), None, "one fetch at a time");
        assert!(m.on_snapshot(Some(snapshot(v(1, 3)))).changed);

        assert!(m.on_update(v(1, 4), put_tg(10)).changed);
        assert_eq!(
            m.on_update(v(1, 4), None),
            MirrorUpdate::default(),
            "announcement of the current version"
        );
        assert_eq!(m.on_update(v(1, 3), put_tg(11)), MirrorUpdate::default(), "older change");

        let gap = m.on_update(v(1, 6), put_tg(12));
        assert_eq!((gap.changed, gap.fetch), (false, fetch(Some(v(1, 4)))));
        // The service already moved on further: the snapshot is fetched again after this one.
        assert_eq!(m.on_update(v(1, 7), put_tg(13)), MirrorUpdate::default());
        let first = m.on_snapshot(Some(snapshot(v(1, 6))));
        assert_eq!((first.changed, first.fetch), (true, fetch(Some(v(1, 6)))));
        let second = m.on_snapshot(Some(snapshot(v(1, 7))));
        assert_eq!((second.changed, second.fetch), (true, None));
        assert_eq!(m.version(), Some(v(1, 7)));

        let other_database = m.on_update(v(2, 0), None);
        assert_eq!(other_database.fetch, fetch(Some(v(1, 7))));
        assert_eq!(m.on_snapshot(Some(snapshot(v(2, 0)))).fetch, None);
    }

    #[test]
    fn announcements_before_the_first_snapshot_are_remembered() {
        let mut m = ProvisioningMirror::default();
        assert_eq!(m.start_fetch(), fetch(None));
        assert_eq!(m.on_update(v(1, 5), None), MirrorUpdate::default(), "fetch in flight");
        let done = m.on_snapshot(Some(snapshot(v(1, 4))));
        assert_eq!(done.fetch, fetch(Some(v(1, 4))), "snapshot older than announced");
        let current = m.on_snapshot(None);
        assert_eq!((current.changed, current.fetch, current.error), (false, None, None));
        assert_eq!(m.version(), Some(v(1, 4)), "kept, as the service says it is current");

        // A snapshot newer than the announcement needs no second fetch.
        let mut m = ProvisioningMirror::default();
        m.start_fetch();
        m.on_update(v(1, 5), None);
        assert_eq!(m.on_snapshot(Some(snapshot(v(1, 6)))).fetch, None);
    }

    #[test]
    fn failures_leave_room_for_a_later_fetch() {
        let mut m = ProvisioningMirror::default();
        // Telemetry without a mirror and without a fetch in flight starts one.
        assert_eq!(m.on_update(v(1, 1), None).fetch, fetch(None));
        m.on_fetch_failed();
        assert_eq!(m.on_update(v(1, 1), None).fetch, fetch(None));
        assert!(m.on_snapshot(None).error.is_some(), "no snapshot to a first fetch");
        assert_eq!(m.version(), None);

        let mut invalid = snapshot(v(1, 1));
        invalid.unknown_ms_profile = Some(9);
        m.start_fetch();
        assert!(m.on_snapshot(Some(invalid)).error.is_some());
        assert_eq!(m.version(), None);
    }

    #[test]
    fn cck_list_is_bounded() {
        let mut state = SubscriberServiceState::default();
        let ccks = (0..CCK_LIST_MAX as u16 + 10)
            .map(|cck_id| CckInfo {
                cck_id,
                created_unix_ms: 0,
            })
            .collect();
        state.set_ccks(ccks);
        let ccks = state.ccks.unwrap();
        assert_eq!(ccks.len(), CCK_LIST_MAX);
        assert_eq!(ccks.last().unwrap().cck_id, CCK_LIST_MAX as u16 + 9, "newest kept");
    }
}
