//! The subscriber provisioning, the authentication keys and the CCKs, held in memory and
//! written through to the [database](crate::db). Edits from control services are applied here
//! and pushed to every connected base station, and to the service's own netcom endpoints.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use crossbeam_channel::{Receiver, Sender, TrySendError, bounded};
use tetra_core::ssiset::SsiSet;
use tetra_netcom::client::telemetry::TelemetrySink;
use tetra_netcom::common::error::NetErrorType;
use tetra_netcom::protocols::netcom::NetcomAuthorization;
use tetra_netcom::protocols::netcom::convert::ToWire;
use tetra_netcom::protocols::netcom::subscriber_provisioning::{
    Ms, MsProfile, SubscriberProvisioning, SubscriberProvisioningChange, SubscriberProvisioningEdit, SubscriberProvisioningSnapshot,
    SubscriberProvisioningVersion, TgEncryption,
};
use tetra_netcom::protocols::netcom::subscriber_service::{CckInfo, CckRecord};
use tetra_netcom::protocols::netcom::telemetry::TelemetryEvent;
use tetra_netcom::protocols::netcom::tetra::AieAlg;
use tracing::{error, info};

use crate::config::Bootstrap;
use crate::db::{Db, DbError, KeyChange, StoredCck};

/// Updates a session can fall behind on before it is told to retrieve the provisioning again
const SESSION_QUEUE: usize = 1024;

struct Inner {
    db: Db,
    provisioning: SubscriberProvisioning,
    keys: HashMap<u32, [u8; 16]>,
    /// Oldest first
    ccks: Vec<StoredCck>,
}

/// One session's queue of provisioning updates
struct SessionQueue {
    tx: Sender<TelemetryEvent>,
    /// An update was dropped because the queue was full
    overflowed: Arc<AtomicBool>,
}

pub struct Provisioning {
    inner: Mutex<Inner>,
    sessions: Mutex<Vec<SessionQueue>>,
    /// The service's own netcom endpoints, once its netcom client runs
    netcom: OnceLock<TelemetrySink>,
    /// Air interface encryption algorithms talkgroups may require; none: encryption is disabled
    aie_algs: Vec<AieAlg>,
}

/// The provisioning updates for one session, in order
pub struct Updates {
    rx: Receiver<TelemetryEvent>,
    overflowed: Arc<AtomicBool>,
}

impl Updates {
    /// The next update; after an overflow, an announcement of the current version instead of
    /// the dropped updates, so that the peer retrieves the provisioning again.
    pub fn next(&self, provisioning: &Provisioning) -> Option<TelemetryEvent> {
        if self.overflowed.swap(false, Ordering::Relaxed) {
            while self.rx.try_recv().is_ok() {}
            return Some(provisioning.announcement());
        }
        self.rx.try_recv().ok()
    }
}

impl Provisioning {
    /// Opens the database at `path`, creating it from `bootstrap` if missing. Talkgroups may
    /// require the algorithms `aie_algs`, and with none, no encryption at all.
    pub fn open(path: &str, bootstrap: &Bootstrap, aie_algs: &[tetra_core::AieAlg]) -> Result<Self, DbError> {
        let (db, created) = Db::open_or_create(path, bootstrap)?;
        let contents = db.load()?;
        if created {
            info!("created database {path}");
        } else if bootstrap.unknown_ms_groups.is_some() || bootstrap.default_tg_profile.is_some() {
            info!("database {path} exists: [bootstrap] is ignored, edit the settings through the control service");
        }
        Ok(Self {
            inner: Mutex::new(Inner {
                db,
                provisioning: contents.provisioning,
                keys: contents.keys.into_iter().collect(),
                ccks: contents.ccks,
            }),
            sessions: Mutex::new(Vec::new()),
            netcom: OnceLock::new(),
            aie_algs: aie_algs.iter().map(|alg| alg.to_wire()).collect(),
        })
    }

    /// Air interface encryption algorithms talkgroups may require; none: encryption is disabled
    pub fn aie_algs(&self) -> Vec<AieAlg> {
        self.aie_algs.clone()
    }

    /// Pushes updates to the service's own netcom endpoints from now on
    pub fn set_netcom(&self, sink: TelemetrySink) {
        let _ = self.netcom.set(sink);
    }

    /// A one-line summary for the log
    pub fn summary(&self) -> String {
        let inner = self.inner.lock().unwrap();
        let p = &inner.provisioning;
        format!(
            "{} talkgroup profile(s), {} MS profile(s), {} MS(es), {} CCK(s); unknown MSes {}, GSSIs without profile {}; revision {}",
            p.tg_profiles().count(),
            p.ms_profiles().count(),
            p.mses().count(),
            inner.ccks.len(),
            if p.unknown_ms_profile().is_some() { "admitted" } else { "refused" },
            if p.default_tg_profile().is_some() {
                "use the default profile"
            } else {
                "unusable"
            },
            p.version().revision,
        )
    }

    pub fn version(&self) -> SubscriberProvisioningVersion {
        self.inner.lock().unwrap().provisioning.version()
    }

    /// The provisioning as a peer holding `authorizations` may see it, None if it is `known`
    pub fn snapshot(
        &self,
        known: Option<SubscriberProvisioningVersion>,
        authorizations: &HashSet<NetcomAuthorization>,
    ) -> Option<SubscriberProvisioningSnapshot> {
        let inner = self.inner.lock().unwrap();
        if known == Some(inner.provisioning.version()) {
            return None;
        }
        let mut snapshot = inner.provisioning.to_snapshot();
        if !authorizations.contains(&NetcomAuthorization::SubscriberProvisioningManage) {
            snapshot.strip_teis();
        }
        Some(snapshot)
    }

    /// The current version, without a change
    pub fn announcement(&self) -> TelemetryEvent {
        TelemetryEvent::SubscriberProvisioning {
            version: self.version(),
            change: None,
        }
    }

    /// Whether ISSI `issi` may register
    pub fn may_register(&self, issi: u32) -> bool {
        self.inner.lock().unwrap().provisioning.may_register(issi)
    }

    /// Authentication key K of ISSI `issi`, if it may register and has one
    pub fn key(&self, issi: u32) -> Option<[u8; 16]> {
        let inner = self.inner.lock().unwrap();
        inner
            .provisioning
            .may_register(issi)
            .then(|| inner.keys.get(&issi).copied())
            .flatten()
    }

    /// Every CCK, oldest first
    pub fn ccks(&self) -> Vec<CckRecord> {
        self.inner.lock().unwrap().ccks.iter().map(|c| c.record.clone()).collect()
    }

    /// Every CCK without its key, oldest first
    pub fn cck_list(&self) -> Vec<CckInfo> {
        self.inner.lock().unwrap().ccks.iter().map(StoredCck::info).collect()
    }

    /// Adds a CCK with a random key, numbered after the newest one. Base stations take it into
    /// use when they start.
    pub fn generate_cck(&self) -> Result<Vec<CckInfo>, NetErrorType> {
        let mut inner = self.inner.lock().unwrap();
        let cck_id = inner.ccks.last().map_or(1, |c| c.record.cck_id.wrapping_add(1));
        let cck = inner.db.add_cck(cck_id).map_err(storage_error)?;
        info!("generated CCK {cck_id}");
        inner.ccks.push(cck);
        Ok(inner.ccks.iter().map(StoredCck::info).collect())
    }

    /// Makes `edit`, stores it and pushes the resulting change to every peer that follows the
    /// provisioning. Returns the new version.
    pub fn edit(&self, edit: SubscriberProvisioningEdit) -> Result<SubscriberProvisioningVersion, NetErrorType> {
        let mut inner = self.inner.lock().unwrap();
        let (change, key) = to_change(&inner, &self.aie_algs, edit)?;
        inner
            .provisioning
            .check(&change)
            .map_err(|e| NetErrorType::InvalidArgument(e.to_string()))?;
        let revision = inner.provisioning.version().revision + 1;
        inner.db.commit(&change, key, revision).map_err(storage_error)?;
        match (&change, key) {
            (SubscriberProvisioningChange::PutMs(ms), KeyChange::Set(k)) => {
                inner.keys.insert(ms.issi, k);
            }
            (SubscriberProvisioningChange::PutMs(ms), KeyChange::Wipe) => {
                inner.keys.remove(&ms.issi);
            }
            (SubscriberProvisioningChange::DeleteMs { issi }, _) => {
                inner.keys.remove(issi);
            }
            _ => {}
        }
        inner.provisioning.apply(change.clone()).expect("checked above");
        let version = inner.provisioning.version();
        info!("provisioning revision {}: {:?}", version.revision, change);
        // Still under the lock, so that every session receives the changes in order
        self.push(TelemetryEvent::SubscriberProvisioning {
            version,
            change: Some(change),
        });
        Ok(version)
    }

    /// Queue for the updates of one session
    pub fn updates(&self) -> Updates {
        let (tx, rx) = bounded(SESSION_QUEUE);
        let overflowed = Arc::new(AtomicBool::new(false));
        self.sessions.lock().unwrap().push(SessionQueue {
            tx,
            overflowed: overflowed.clone(),
        });
        Updates { rx, overflowed }
    }

    fn push(&self, event: TelemetryEvent) {
        self.sessions.lock().unwrap().retain(|s| match s.tx.try_send(event.clone()) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                s.overflowed.store(true, Ordering::Relaxed);
                true
            }
            Err(TrySendError::Disconnected(_)) => false,
        });
        if let Some(sink) = self.netcom.get() {
            sink.send(event);
        }
    }
}

fn storage_error(e: DbError) -> NetErrorType {
    error!("{e}");
    NetErrorType::Unavailable(format!("storing failed: {e}"))
}

fn invalid(message: impl Into<String>) -> NetErrorType {
    NetErrorType::InvalidArgument(message.into())
}

/// A talkgroup may only require an enabled algorithm, and end-to-end encryption only while
/// encryption is enabled.
fn check_encryption(aie_algs: &[AieAlg], encryption: Option<&TgEncryption>, etee: bool) -> Result<(), NetErrorType> {
    if aie_algs.is_empty() && (encryption.is_some() || etee) {
        return Err(invalid("encryption is disabled: no algorithm is enabled in aie_enabled_algs"));
    }
    match encryption {
        Some(e) if !aie_algs.contains(&e.alg) => Err(invalid(format!(
            "air interface encryption algorithm {:?} is not enabled in aie_enabled_algs",
            e.alg
        ))),
        _ => Ok(()),
    }
}

/// An MS may only support an enabled algorithm.
fn check_ms_alg(aie_algs: &[AieAlg], alg: Option<AieAlg>) -> Result<(), NetErrorType> {
    match alg {
        Some(alg) if !aie_algs.contains(&alg) => Err(invalid(format!(
            "air interface encryption algorithm {alg:?} is not enabled in aie_enabled_algs"
        ))),
        _ => Ok(()),
    }
}

/// Normalized GSSI ranges
fn groups(ranges: Vec<(u32, u32)>) -> Result<Vec<(u32, u32)>, NetErrorType> {
    SsiSet::try_from_ranges(ranges)
        .map(|set| set.ranges().to_vec())
        .map_err(|e| invalid(e.to_string()))
}

/// The change an edit makes, with what it does to an authentication key
fn to_change(
    inner: &Inner,
    aie_algs: &[AieAlg],
    edit: SubscriberProvisioningEdit,
) -> Result<(SubscriberProvisioningChange, KeyChange), NetErrorType> {
    let p = &inner.provisioning;
    let change = match edit {
        SubscriberProvisioningEdit::PutTgProfile(profile) => {
            check_encryption(aie_algs, profile.encryption.as_ref(), profile.etee)?;
            SubscriberProvisioningChange::PutTgProfile(profile)
        }
        SubscriberProvisioningEdit::DeleteTgProfile { gssi } => SubscriberProvisioningChange::DeleteTgProfile { gssi },
        SubscriberProvisioningEdit::PutMsProfile { id, label, groups: ranges } => {
            let id = match id {
                Some(id) if p.ms_profile(id).is_none() => return Err(invalid(format!("no MS profile {id}"))),
                Some(id) => id,
                None => p.ms_profiles().map(|p| p.id).max().map_or(1, |max| max + 1),
            };
            SubscriberProvisioningChange::PutMsProfile(MsProfile {
                id,
                label,
                groups: groups(ranges)?,
            })
        }
        SubscriberProvisioningEdit::DeleteMsProfile { id } => SubscriberProvisioningChange::DeleteMsProfile { id },
        SubscriberProvisioningEdit::PutMs {
            issi,
            label,
            tei,
            enabled,
            profiles,
            aie_alg,
            key,
        } => {
            check_ms_alg(aie_algs, aie_alg)?;
            let change = SubscriberProvisioningChange::PutMs(Ms {
                issi,
                label,
                tei,
                enabled,
                has_key: key.is_some() || inner.keys.contains_key(&issi),
                profiles,
                aie_alg,
            });
            return Ok((change, key.map_or(KeyChange::Keep, KeyChange::Set)));
        }
        SubscriberProvisioningEdit::DeleteMs { issi } => SubscriberProvisioningChange::DeleteMs { issi },
        SubscriberProvisioningEdit::SetMsKey { issi, key } => {
            let ms = p.ms(issi).ok_or_else(|| invalid(format!("no MS with ISSI {issi}")))?;
            let change = SubscriberProvisioningChange::PutMs(Ms {
                has_key: key.is_some(),
                ..ms.clone()
            });
            let key = key.map_or(KeyChange::Wipe, KeyChange::Set);
            return Ok((change, key));
        }
        SubscriberProvisioningEdit::SetUnknownMsProfile { id } => SubscriberProvisioningChange::SetUnknownMsProfile { id },
        SubscriberProvisioningEdit::SetDefaultTgProfile { profile } => {
            if let Some(p) = &profile {
                check_encryption(aie_algs, p.encryption.as_ref(), p.etee)?;
            }
            SubscriberProvisioningChange::SetDefaultTgProfile { profile }
        }
    };
    Ok((change, KeyChange::Keep))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::TempDb;

    #[test]
    fn test_a_session_that_falls_behind_is_told_to_resync() {
        let tmp = TempDb::new();
        let provisioning = Provisioning::open(tmp.path(), &Bootstrap::default(), &[]).unwrap();
        let updates = provisioning.updates();
        let gone = provisioning.updates();
        drop(gone);
        let event = TelemetryEvent::SubscriberProvisioning {
            version: SubscriberProvisioningVersion {
                generation: 1,
                revision: 99,
            },
            change: Some(SubscriberProvisioningChange::DeleteMs { issi: 1 }),
        };
        for _ in 0..=SESSION_QUEUE {
            provisioning.push(event.clone());
        }
        assert_eq!(provisioning.sessions.lock().unwrap().len(), 1, "closed queue removed");
        let TelemetryEvent::SubscriberProvisioning { version, change } = updates.next(&provisioning).unwrap() else {
            panic!("expected a provisioning update");
        };
        assert_eq!(
            (version, change),
            (provisioning.version(), None),
            "announcement instead of the backlog"
        );
        assert!(updates.next(&provisioning).is_none());
    }
}
