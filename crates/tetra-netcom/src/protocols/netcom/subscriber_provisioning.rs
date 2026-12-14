//! The subscriber provisioning: talkgroup profiles, MS profiles and MSes, as served by the
//! subscriber service. [`SubscriberProvisioning`] holds it in memory with the lookups the
//! nodes need, and applies [`SubscriberProvisioningChange`]s after checking them, so that the
//! subscriber service, the base stations and the control service share one set of rules:
//!
//! - An ISSI with an [`Ms`] record may register if it is enabled. Other ISSIs may register if
//!   the unknown-MS profile is set, and then get that MS profile.
//! - A GSSI resolves to its own [`TgProfile`], or else to the [`DefaultTgProfile`] if one is
//!   set. A GSSI that resolves to neither, or whose own profile is disabled, can't be used.
//! - An MS may attach to a GSSI that resolves to a profile and lies in one of its MS profiles.
//! - A call to a GSSI is end-to-end encrypted if, and only if, its profile says so.

use std::collections::BTreeMap;
use std::fmt;

pub use tetra_netcom_wire::subscriber_provisioning::*;

use tetra_core::ssiset::{MAX_SSI, SsiSet};

/// Why a [`SubscriberProvisioningChange`] or snapshot was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProvisioningError {
    /// An ISSI or GSSI above the 24-bit range
    InvalidSsi(u32),
    /// An inverted or out-of-range GSSI range in MS profile `id`
    InvalidRange { id: u32, start: u32, end: u32 },
    /// No talkgroup profile for this GSSI
    UnknownTgProfile(u32),
    /// No MS profile with this identifier
    UnknownMsProfile(u32),
    /// No MS with this ISSI
    UnknownMs(u32),
    /// The MS with this ISSI has no MS profile
    NoMsProfiles(u32),
    /// The MS profile is still assigned to the MS with ISSI `issi`
    MsProfileAssigned { id: u32, issi: u32 },
    /// The MS profile is the unknown-MS profile
    MsProfileIsUnknownMsProfile(u32),
}

impl fmt::Display for ProvisioningError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProvisioningError::InvalidSsi(ssi) => write!(f, "SSI {ssi} is out of the 24-bit range"),
            ProvisioningError::InvalidRange { id, start, end } => {
                write!(f, "MS profile {id}: invalid GSSI range [{start}, {end}]")
            }
            ProvisioningError::UnknownTgProfile(gssi) => write!(f, "no talkgroup profile for GSSI {gssi}"),
            ProvisioningError::UnknownMsProfile(id) => write!(f, "no MS profile {id}"),
            ProvisioningError::UnknownMs(issi) => write!(f, "no MS with ISSI {issi}"),
            ProvisioningError::NoMsProfiles(issi) => write!(f, "MS {issi} needs at least one MS profile"),
            ProvisioningError::MsProfileAssigned { id, issi } => write!(f, "MS profile {id} is still assigned to MS {issi}"),
            ProvisioningError::MsProfileIsUnknownMsProfile(id) => write!(f, "MS profile {id} is the profile of unknown MSes"),
        }
    }
}

impl std::error::Error for ProvisioningError {}

/// Outcome of [`SubscriberProvisioning::apply_update`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateOutcome {
    /// The change was applied
    Applied,
    /// The update describes a version this copy already holds or passed
    Known,
    /// The update does not follow this copy's version, or its change can't be applied: the
    /// provisioning must be retrieved again
    Resync,
}

/// The subscriber provisioning at one version. See the [module documentation](self) for the
/// rules it implements.
#[derive(Debug, Clone, PartialEq)]
pub struct SubscriberProvisioning {
    version: SubscriberProvisioningVersion,
    unknown_ms_profile: Option<u32>,
    default_tg_profile: Option<DefaultTgProfile>,
    tg_profiles: BTreeMap<u32, TgProfile>,
    /// MS profiles, with their groups as a set
    ms_profiles: BTreeMap<u32, (MsProfile, SsiSet)>,
    mses: BTreeMap<u32, Ms>,
}

impl SubscriberProvisioning {
    /// Empty provisioning at `version`: no profiles, no MSes, unknown MSes refused.
    pub fn new(version: SubscriberProvisioningVersion) -> Self {
        Self {
            version,
            unknown_ms_profile: None,
            default_tg_profile: None,
            tg_profiles: BTreeMap::new(),
            ms_profiles: BTreeMap::new(),
            mses: BTreeMap::new(),
        }
    }

    /// Takes over a snapshot, checking it as if it were built change by change.
    pub fn from_snapshot(snapshot: SubscriberProvisioningSnapshot) -> Result<Self, ProvisioningError> {
        let mut p = Self::new(snapshot.version);
        for profile in snapshot.tg_profiles {
            p.put_tg_profile(profile)?;
        }
        for profile in snapshot.ms_profiles {
            p.put_ms_profile(profile)?;
        }
        for ms in snapshot.mses {
            p.put_ms(ms)?;
        }
        p.set_unknown_ms_profile(snapshot.unknown_ms_profile)?;
        p.default_tg_profile = snapshot.default_tg_profile;
        Ok(p)
    }

    pub fn to_snapshot(&self) -> SubscriberProvisioningSnapshot {
        SubscriberProvisioningSnapshot {
            version: self.version,
            unknown_ms_profile: self.unknown_ms_profile,
            default_tg_profile: self.default_tg_profile.clone(),
            tg_profiles: self.tg_profiles.values().cloned().collect(),
            ms_profiles: self.ms_profiles.values().map(|(p, _)| p.clone()).collect(),
            mses: self.mses.values().cloned().collect(),
        }
    }

    pub fn version(&self) -> SubscriberProvisioningVersion {
        self.version
    }

    /// Applies `change` and moves to the next revision, or leaves everything as it was if the
    /// change breaks a rule.
    pub fn apply(&mut self, change: SubscriberProvisioningChange) -> Result<(), ProvisioningError> {
        self.check(&change)?;
        match change {
            SubscriberProvisioningChange::PutTgProfile(profile) => self.put_tg_profile(profile)?,
            SubscriberProvisioningChange::DeleteTgProfile { gssi } => {
                self.tg_profiles.remove(&gssi);
            }
            SubscriberProvisioningChange::PutMsProfile(profile) => self.put_ms_profile(profile)?,
            SubscriberProvisioningChange::DeleteMsProfile { id } => {
                self.ms_profiles.remove(&id);
            }
            SubscriberProvisioningChange::PutMs(ms) => self.put_ms(ms)?,
            SubscriberProvisioningChange::DeleteMs { issi } => {
                self.mses.remove(&issi);
            }
            SubscriberProvisioningChange::SetUnknownMsProfile { id } => self.set_unknown_ms_profile(id)?,
            SubscriberProvisioningChange::SetDefaultTgProfile { profile } => self.default_tg_profile = profile,
        }
        self.version.revision += 1;
        Ok(())
    }

    /// Checks that `change` can be applied, without applying it.
    pub fn check(&self, change: &SubscriberProvisioningChange) -> Result<(), ProvisioningError> {
        match change {
            SubscriberProvisioningChange::PutTgProfile(profile) => check_ssi(profile.gssi),
            SubscriberProvisioningChange::DeleteTgProfile { gssi } => match self.tg_profiles.contains_key(gssi) {
                true => Ok(()),
                false => Err(ProvisioningError::UnknownTgProfile(*gssi)),
            },
            SubscriberProvisioningChange::PutMsProfile(profile) => ms_profile_groups(profile).map(|_| ()),
            SubscriberProvisioningChange::DeleteMsProfile { id } => {
                if !self.ms_profiles.contains_key(id) {
                    return Err(ProvisioningError::UnknownMsProfile(*id));
                }
                if self.unknown_ms_profile == Some(*id) {
                    return Err(ProvisioningError::MsProfileIsUnknownMsProfile(*id));
                }
                match self.mses.values().find(|ms| ms.profiles.contains(id)) {
                    Some(ms) => Err(ProvisioningError::MsProfileAssigned { id: *id, issi: ms.issi }),
                    None => Ok(()),
                }
            }
            SubscriberProvisioningChange::PutMs(ms) => self.check_ms(ms),
            SubscriberProvisioningChange::DeleteMs { issi } => match self.mses.contains_key(issi) {
                true => Ok(()),
                false => Err(ProvisioningError::UnknownMs(*issi)),
            },
            SubscriberProvisioningChange::SetUnknownMsProfile { id } => match id {
                Some(id) if !self.ms_profiles.contains_key(id) => Err(ProvisioningError::UnknownMsProfile(*id)),
                _ => Ok(()),
            },
            SubscriberProvisioningChange::SetDefaultTgProfile { .. } => Ok(()),
        }
    }

    /// Applies an update pushed by the subscriber service: `change` leads to `version`, or,
    /// without a change, `version` is the service's current version.
    pub fn apply_update(&mut self, version: SubscriberProvisioningVersion, change: Option<SubscriberProvisioningChange>) -> UpdateOutcome {
        if version.generation != self.version.generation {
            return UpdateOutcome::Resync;
        }
        if version.revision <= self.version.revision {
            return if version.revision == self.version.revision || change.is_some() {
                UpdateOutcome::Known
            } else {
                // The service went back to an older revision of the same database
                UpdateOutcome::Resync
            };
        }
        match change {
            Some(change) if version.revision == self.version.revision + 1 => match self.apply(change) {
                Ok(()) => UpdateOutcome::Applied,
                Err(_) => UpdateOutcome::Resync,
            },
            _ => UpdateOutcome::Resync,
        }
    }

    /// Profile of ISSIs without an MS record, None if they are refused
    pub fn unknown_ms_profile(&self) -> Option<u32> {
        self.unknown_ms_profile
    }

    /// Settings of GSSIs without a talkgroup profile
    pub fn default_tg_profile(&self) -> Option<&DefaultTgProfile> {
        self.default_tg_profile.as_ref()
    }

    pub fn tg_profiles(&self) -> impl Iterator<Item = &TgProfile> {
        self.tg_profiles.values()
    }

    pub fn ms_profiles(&self) -> impl Iterator<Item = &MsProfile> {
        self.ms_profiles.values().map(|(p, _)| p)
    }

    pub fn mses(&self) -> impl Iterator<Item = &Ms> {
        self.mses.values()
    }

    pub fn tg_profile(&self, gssi: u32) -> Option<&TgProfile> {
        self.tg_profiles.get(&gssi)
    }

    pub fn ms_profile(&self, id: u32) -> Option<&MsProfile> {
        self.ms_profiles.get(&id).map(|(p, _)| p)
    }

    pub fn ms(&self, issi: u32) -> Option<&Ms> {
        self.mses.get(&issi)
    }

    /// Whether `gssi` can be used: it has an enabled talkgroup profile, or none and a default
    /// one is set
    pub fn is_usable_group(&self, gssi: u32) -> bool {
        match self.tg_profiles.get(&gssi) {
            Some(profile) => profile.enabled,
            None => self.default_tg_profile.is_some(),
        }
    }

    /// Required encryption of `gssi`, from its own or the default talkgroup profile. None for a
    /// clear or unusable group.
    pub fn group_encryption(&self, gssi: u32) -> Option<&TgEncryption> {
        match self.tg_profiles.get(&gssi) {
            Some(profile) if !profile.enabled => None,
            Some(profile) => profile.encryption.as_ref(),
            None => self.default_tg_profile.as_ref()?.encryption.as_ref(),
        }
    }

    /// Whether calls to `gssi` must be end-to-end encrypted (true) or clear end-to-end (false),
    /// from its own or the default talkgroup profile. None for an unusable group.
    pub fn group_etee(&self, gssi: u32) -> Option<bool> {
        match self.tg_profiles.get(&gssi) {
            Some(profile) if !profile.enabled => None,
            Some(profile) => Some(profile.etee),
            None => self.default_tg_profile.as_ref().map(|p| p.etee),
        }
    }

    /// Whether ISSI `issi` may register: a known MS if enabled, an unknown one if the
    /// unknown-MS profile is set.
    pub fn may_register(&self, issi: u32) -> bool {
        match self.mses.get(&issi) {
            Some(ms) => ms.enabled,
            None => self.unknown_ms_profile.is_some(),
        }
    }

    /// Whether ISSI `issi` has an authentication key K provisioned
    pub fn has_key(&self, issi: u32) -> bool {
        self.mses.get(&issi).is_some_and(|ms| ms.has_key)
    }

    /// Whether ISSI `issi` may attach to `gssi`
    pub fn may_attach(&self, issi: u32, gssi: u32) -> bool {
        if !self.may_register(issi) || !self.is_usable_group(gssi) {
            return false;
        }
        let unknown = self.unknown_ms_profile.as_slice();
        let profiles = self.mses.get(&issi).map_or(unknown, |ms| ms.profiles.as_slice());
        profiles
            .iter()
            .filter_map(|id| self.ms_profiles.get(id))
            .any(|(_, groups)| groups.contains(gssi))
    }

    fn put_tg_profile(&mut self, profile: TgProfile) -> Result<(), ProvisioningError> {
        check_ssi(profile.gssi)?;
        self.tg_profiles.insert(profile.gssi, profile);
        Ok(())
    }

    fn put_ms_profile(&mut self, mut profile: MsProfile) -> Result<(), ProvisioningError> {
        let groups = ms_profile_groups(&profile)?;
        profile.groups = groups.ranges().to_vec();
        self.ms_profiles.insert(profile.id, (profile, groups));
        Ok(())
    }

    fn check_ms(&self, ms: &Ms) -> Result<(), ProvisioningError> {
        check_ssi(ms.issi)?;
        if ms.profiles.is_empty() {
            return Err(ProvisioningError::NoMsProfiles(ms.issi));
        }
        match ms.profiles.iter().find(|id| !self.ms_profiles.contains_key(id)) {
            Some(id) => Err(ProvisioningError::UnknownMsProfile(*id)),
            None => Ok(()),
        }
    }

    fn put_ms(&mut self, mut ms: Ms) -> Result<(), ProvisioningError> {
        self.check_ms(&ms)?;
        ms.profiles.sort_unstable();
        ms.profiles.dedup();
        self.mses.insert(ms.issi, ms);
        Ok(())
    }

    fn set_unknown_ms_profile(&mut self, id: Option<u32>) -> Result<(), ProvisioningError> {
        if let Some(id) = id
            && !self.ms_profiles.contains_key(&id)
        {
            return Err(ProvisioningError::UnknownMsProfile(id));
        }
        self.unknown_ms_profile = id;
        Ok(())
    }
}

fn check_ssi(ssi: u32) -> Result<(), ProvisioningError> {
    match ssi <= MAX_SSI {
        true => Ok(()),
        false => Err(ProvisioningError::InvalidSsi(ssi)),
    }
}

fn ms_profile_groups(profile: &MsProfile) -> Result<SsiSet, ProvisioningError> {
    SsiSet::try_from_ranges(profile.groups.iter().copied()).map_err(|e| ProvisioningError::InvalidRange {
        id: profile.id,
        start: e.start,
        end: e.end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tetra_netcom_wire::tetra::AieAlg;

    const V: SubscriberProvisioningVersion = SubscriberProvisioningVersion {
        generation: 7,
        revision: 0,
    };

    fn tg(gssi: u32, alg: Option<AieAlg>) -> SubscriberProvisioningChange {
        SubscriberProvisioningChange::PutTgProfile(TgProfile {
            gssi,
            label: format!("TG{gssi}"),
            encryption: alg.map(|alg| TgEncryption { alg, gck_n: None }),
            etee: false,
            enabled: true,
        })
    }

    fn ms_profile(id: u32, groups: &[(u32, u32)]) -> SubscriberProvisioningChange {
        SubscriberProvisioningChange::PutMsProfile(MsProfile {
            id,
            label: format!("P{id}"),
            groups: groups.to_vec(),
        })
    }

    fn ms(issi: u32, enabled: bool, profiles: &[u32]) -> SubscriberProvisioningChange {
        SubscriberProvisioningChange::PutMs(Ms {
            issi,
            label: None,
            tei: None,
            enabled,
            has_key: false,
            profiles: profiles.to_vec(),
            aie_alg: None,
        })
    }

    /// TG 91 (TEA2) and 100; profile 1 allows 90..=100, profile 2 everything; MS 1 has
    /// profile 1, MS 2 is disabled.
    fn provisioning() -> SubscriberProvisioning {
        let mut p = SubscriberProvisioning::new(V);
        for change in [
            tg(91, Some(AieAlg::Tea2)),
            tg(100, None),
            ms_profile(1, &[(90, 100)]),
            ms_profile(2, &[(0, MAX_SSI)]),
            ms(1, true, &[1]),
            ms(2, false, &[2]),
        ] {
            p.apply(change).unwrap();
        }
        p
    }

    #[test]
    fn test_admission_and_attachment() {
        let mut p = provisioning();
        assert!(p.may_register(1));
        assert!(!p.may_register(2), "disabled");
        assert!(!p.may_register(3), "unknown, refused");
        assert!(p.may_attach(1, 91));
        assert!(!p.may_attach(1, 95), "in range, but no talkgroup profile");
        assert!(!p.may_attach(1, 200), "not in the MS profile");
        assert!(!p.may_attach(2, 91), "disabled");

        p.apply(SubscriberProvisioningChange::SetUnknownMsProfile { id: Some(2) }).unwrap();
        assert!(p.may_register(3));
        assert!(p.may_attach(3, 100));
        assert!(!p.may_attach(3, 200), "all() still needs a talkgroup profile");
        assert!(!p.may_register(2), "a disabled MS stays refused");
    }

    #[test]
    fn test_default_tg_profile_makes_every_gssi_usable() {
        let mut p = provisioning();
        let default = DefaultTgProfile {
            label: "Default".into(),
            encryption: Some(TgEncryption {
                alg: AieAlg::Tea3,
                gck_n: None,
            }),
            etee: true,
        };
        assert_eq!(p.group_etee(95), None, "unusable before the default is set");
        p.apply(SubscriberProvisioningChange::SetDefaultTgProfile { profile: Some(default) })
            .unwrap();
        assert_eq!(p.group_etee(95), Some(true), "inherited from the default");
        assert_eq!(p.group_etee(91), Some(false), "own profile first");
        assert!(p.may_attach(1, 95));
        assert!(!p.may_attach(1, 200), "still limited by the MS profile");
        assert_eq!(p.group_encryption(95).map(|e| e.alg), Some(AieAlg::Tea3));
        assert_eq!(p.group_encryption(91).map(|e| e.alg), Some(AieAlg::Tea2), "own profile first");
        assert_eq!(p.group_encryption(100), None);

        // A disabled talkgroup profile blocks its GSSI, default profile or not
        let SubscriberProvisioningChange::PutTgProfile(mut disabled) = tg(91, Some(AieAlg::Tea2)) else {
            unreachable!()
        };
        disabled.enabled = false;
        p.apply(SubscriberProvisioningChange::PutTgProfile(disabled)).unwrap();
        assert!(!p.is_usable_group(91) && !p.may_attach(1, 91));
        assert_eq!((p.group_encryption(91), p.group_etee(91)), (None, None));
    }

    #[test]
    fn test_rules_are_checked_without_partial_changes() {
        let mut p = provisioning();
        let before = p.clone();
        assert_eq!(
            p.apply(SubscriberProvisioningChange::DeleteMsProfile { id: 1 }),
            Err(ProvisioningError::MsProfileAssigned { id: 1, issi: 1 })
        );
        assert_eq!(p.apply(ms(5, true, &[])), Err(ProvisioningError::NoMsProfiles(5)));
        assert_eq!(p.apply(ms(5, true, &[9])), Err(ProvisioningError::UnknownMsProfile(9)));
        assert!(matches!(
            p.apply(ms_profile(3, &[(20, 10)])),
            Err(ProvisioningError::InvalidRange { id: 3, .. })
        ));
        assert_eq!(p, before);

        p.apply(SubscriberProvisioningChange::SetUnknownMsProfile { id: Some(2) }).unwrap();
        p.apply(SubscriberProvisioningChange::DeleteMs { issi: 2 }).unwrap();
        assert_eq!(
            p.apply(SubscriberProvisioningChange::DeleteMsProfile { id: 2 }),
            Err(ProvisioningError::MsProfileIsUnknownMsProfile(2))
        );
    }

    #[test]
    fn test_snapshot_round_trip() {
        let p = provisioning();
        assert_eq!(p.version().revision, 6);
        assert_eq!(SubscriberProvisioning::from_snapshot(p.to_snapshot()).unwrap(), p);
    }

    #[test]
    fn test_updates_apply_in_order_only() {
        let mut p = provisioning();
        let next = |p: &SubscriberProvisioning, n| SubscriberProvisioningVersion {
            revision: p.version().revision + n,
            ..p.version()
        };
        assert_eq!(p.apply_update(next(&p, 1), Some(tg(200, None))), UpdateOutcome::Applied);
        assert!(p.tg_profile(200).is_some());
        assert_eq!(p.apply_update(p.version(), Some(tg(200, None))), UpdateOutcome::Known);
        assert_eq!(p.apply_update(p.version(), None), UpdateOutcome::Known);
        assert_eq!(p.apply_update(next(&p, 2), Some(tg(300, None))), UpdateOutcome::Resync, "gap");
        assert_eq!(p.apply_update(next(&p, 1), None), UpdateOutcome::Resync, "newer version announced");
        let other = SubscriberProvisioningVersion {
            generation: 8,
            revision: 1,
        };
        assert_eq!(p.apply_update(other, Some(tg(300, None))), UpdateOutcome::Resync, "other database");
        let deleted = SubscriberProvisioningChange::DeleteMs { issi: 99 };
        assert_eq!(p.apply_update(next(&p, 1), Some(deleted)), UpdateOutcome::Resync, "inapplicable");
    }
}
