//! [`SubscriberProvisioningStore`]: which radios may register on the cell, which groups they
//! may use, and the encryption those groups require.

use std::sync::{Arc, Mutex};

use tetra_core::{AieAlg, GckN};
use tetra_netcom::protocols::netcom::convert::FromWire;
use tetra_netcom::protocols::netcom::subscriber_provisioning::{
    SubscriberProvisioning, SubscriberProvisioningChange, SubscriberProvisioningVersion, UpdateOutcome,
};

/// Copy of the applied provisioning version, readable outside the stack thread (by the netcom
/// broker, for `SystemState` telemetry)
#[derive(Debug, Clone, Default)]
pub struct SharedProvisioningVersion(Arc<Mutex<Option<SubscriberProvisioningVersion>>>);

impl SharedProvisioningVersion {
    pub fn load(&self) -> Option<SubscriberProvisioningVersion> {
        *self.0.lock().unwrap()
    }

    fn store(&self, version: Option<SubscriberProvisioningVersion>) {
        *self.0.lock().unwrap() = version;
    }
}

/// Air interface encryption a group's calls require
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GroupEncryption {
    pub alg: AieAlg,
    pub gck_n: Option<GckN>,
}

#[derive(Debug)]
enum Provisioning {
    /// No subscriber service is configured: every radio may register and use every group, and
    /// no group requires encryption
    Open,
    /// The provisioning of the subscriber service
    Managed(SubscriberProvisioning),
}

/// The subscriber provisioning a base station works with: open without a subscriber service,
/// else the one retrieved from it, kept up to date by MM.
#[derive(Debug)]
pub struct SubscriberProvisioningStore {
    provisioning: Provisioning,
    mirror: SharedProvisioningVersion,
}

impl Default for SubscriberProvisioningStore {
    fn default() -> Self {
        Self::open()
    }
}

impl SubscriberProvisioningStore {
    /// Every radio may register and use every group, all in clear
    pub fn open() -> Self {
        Self {
            provisioning: Provisioning::Open,
            mirror: SharedProvisioningVersion::default(),
        }
    }

    /// The provisioning retrieved from the subscriber service
    pub fn managed(provisioning: SubscriberProvisioning) -> Self {
        let mut store = Self::open();
        store.replace(provisioning);
        store
    }

    /// Keeps `mirror` up to date with the applied version from now on
    pub fn set_mirror(&mut self, mirror: SharedProvisioningVersion) {
        mirror.store(self.version());
        self.mirror = mirror;
    }

    /// The managed provisioning, None if open
    pub fn provisioning(&self) -> Option<&SubscriberProvisioning> {
        match &self.provisioning {
            Provisioning::Open => None,
            Provisioning::Managed(p) => Some(p),
        }
    }

    /// Version of the managed provisioning, None if open
    pub fn version(&self) -> Option<SubscriberProvisioningVersion> {
        self.provisioning().map(SubscriberProvisioning::version)
    }

    /// Replaces the provisioning by one retrieved from the subscriber service
    pub fn replace(&mut self, provisioning: SubscriberProvisioning) {
        self.mirror.store(Some(provisioning.version()));
        self.provisioning = Provisioning::Managed(provisioning);
    }

    /// Applies an update pushed by the subscriber service; see [`SubscriberProvisioning::apply_update`].
    /// An open store ignores updates.
    pub fn apply_update(&mut self, version: SubscriberProvisioningVersion, change: Option<SubscriberProvisioningChange>) -> UpdateOutcome {
        let Provisioning::Managed(p) = &mut self.provisioning else {
            return UpdateOutcome::Known;
        };
        let outcome = p.apply_update(version, change);
        self.mirror.store(Some(p.version()));
        outcome
    }

    /// Whether ISSI `issi` may register
    pub fn may_register(&self, issi: u32) -> bool {
        self.provisioning().is_none_or(|p| p.may_register(issi))
    }

    /// Whether ISSI `issi` has an authentication key provisioned, so it must authenticate
    pub fn has_key(&self, issi: u32) -> bool {
        self.provisioning().is_some_and(|p| p.has_key(issi))
    }

    /// Whether group `gssi` may be used at all
    pub fn is_usable_group(&self, gssi: u32) -> bool {
        self.provisioning().is_none_or(|p| p.is_usable_group(gssi))
    }

    /// Whether ISSI `issi` may attach to, and call, group `gssi`
    pub fn may_attach(&self, issi: u32, gssi: u32) -> bool {
        self.provisioning().is_none_or(|p| p.may_attach(issi, gssi))
    }

    /// Whether calls to group `gssi` must be end-to-end encrypted (true) or clear end-to-end
    /// (false). None if open, which leaves it to the caller, or for an unusable group.
    pub fn group_etee(&self, gssi: u32) -> Option<bool> {
        self.provisioning()?.group_etee(gssi)
    }

    /// Air interface encryption the calls of group `gssi` require, None for a clear group
    pub fn group_encryption(&self, gssi: u32) -> Option<GroupEncryption> {
        let encryption = self.provisioning()?.group_encryption(gssi)?;
        Some(GroupEncryption {
            alg: AieAlg::from_wire(&encryption.alg),
            gck_n: encryption.gck_n.map(GckN),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetra_netcom::protocols::netcom::subscriber_provisioning::{TgEncryption, TgProfile};
    use tetra_netcom::protocols::netcom::tetra::AieAlg as WireAieAlg;

    const V: SubscriberProvisioningVersion = SubscriberProvisioningVersion {
        generation: 1,
        revision: 0,
    };

    #[test]
    fn test_open_store_allows_everything_in_clear() {
        let store = SubscriberProvisioningStore::open();
        assert!(store.may_register(1));
        assert!(store.may_attach(1, 91));
        assert!(!store.has_key(1));
        assert_eq!(store.group_encryption(91), None);
        assert_eq!(store.version(), None);
    }

    #[test]
    fn test_mirror_follows_the_applied_version() {
        let mut store = SubscriberProvisioningStore::managed(SubscriberProvisioning::new(V));
        let mirror = SharedProvisioningVersion::default();
        store.set_mirror(mirror.clone());
        assert_eq!(mirror.load(), Some(V));

        let change = SubscriberProvisioningChange::PutTgProfile(TgProfile {
            gssi: 91,
            label: "TG91".into(),
            encryption: Some(TgEncryption {
                alg: WireAieAlg::Tea2,
                gck_n: Some(5),
            }),
            etee: true,
            enabled: true,
        });
        let next = SubscriberProvisioningVersion { revision: 1, ..V };
        assert_eq!(store.apply_update(next, Some(change)), UpdateOutcome::Applied);
        assert_eq!(mirror.load(), Some(next));
        assert_eq!(
            store.group_encryption(91),
            Some(GroupEncryption {
                alg: AieAlg::Tea2,
                gck_n: Some(GckN(5))
            })
        );
        assert!(!store.may_register(1), "managed store refuses unknown MSes by default");
        assert_eq!(store.group_etee(91), Some(true));
        assert_eq!(SubscriberProvisioningStore::open().group_etee(91), None);
    }
}
