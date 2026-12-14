//! Subscriber provisioning: the talkgroup profiles, MS profiles and MSes held by the
//! subscriber service. Base stations retrieve it with
//! [`NetcomRequest::GetSubscriberProvisioning`](super::request::NetcomRequest::GetSubscriberProvisioning)
//! and follow its changes through
//! [`TelemetryEvent::SubscriberProvisioning`](super::telemetry::TelemetryEvent::SubscriberProvisioning);
//! control services also edit it with
//! [`NetcomRequest::EditSubscriberProvisioning`](super::request::NetcomRequest::EditSubscriberProvisioning).
//!
//! Group sets are sorted, disjoint inclusive `(start, end)` GSSI ranges, as in
//! `tetra_core::ssiset::SsiSet::ranges`; `[(0, 0xFFFFFF)]` means every group.

use super::tetra::AieAlg;
use bitcode::{Decode, Encode};
use serde::{Deserialize, Serialize};

/// Version of the provisioning data. `generation` is chosen at random when the subscriber
/// service creates its database, and `revision` counts the changes made to it since.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Encode, Decode, Serialize, Deserialize)]
pub struct SubscriberProvisioningVersion {
    /// Identity of the database
    pub generation: u64,
    /// Number of changes made to the database
    pub revision: u64,
}

/// Air interface encryption of a talkgroup.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub struct TgEncryption {
    /// Algorithm the group's calls must be encrypted with
    pub alg: AieAlg,
    /// Group cipher key number (GCKN) of the group's GCK; not used yet
    pub gck_n: Option<u16>,
}

/// Settings of one talkgroup.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub struct TgProfile {
    /// GSSI of the talkgroup
    pub gssi: u32,
    /// Human readable name
    pub label: String,
    /// Required air interface encryption, None for a clear group
    pub encryption: Option<TgEncryption>,
    /// Calls must be end-to-end encrypted; calls must be clear end-to-end otherwise
    pub etee: bool,
    /// The group may be used. A disabled group can't, even with a default talkgroup profile.
    pub enabled: bool,
}

/// Settings inherited by every GSSI without a [`TgProfile`] of its own.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub struct DefaultTgProfile {
    /// Human readable name
    pub label: String,
    /// Required air interface encryption, None for clear groups
    pub encryption: Option<TgEncryption>,
    /// Calls must be end-to-end encrypted; calls must be clear end-to-end otherwise
    pub etee: bool,
}

/// A set of talkgroups MSes may attach to.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub struct MsProfile {
    /// Identifier, assigned by the subscriber service
    pub id: u32,
    /// Human readable name
    pub label: String,
    /// GSSI ranges the MS may attach to, of those that resolve to a talkgroup profile
    pub groups: Vec<(u32, u32)>,
}

/// A provisioned MS. Its key K never leaves the subscriber service.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub struct Ms {
    /// ISSI of the MS
    pub issi: u32,
    /// Human readable name
    pub label: Option<String>,
    /// Terminal equipment identity. Only sent to peers authorized to manage the provisioning.
    pub tei: Option<u64>,
    /// The MS may use the network
    pub enabled: bool,
    /// An authentication key K is provisioned, so the MS must authenticate
    pub has_key: bool,
    /// Identifiers of the MS profiles whose groups the MS may attach to; at least one
    pub profiles: Vec<u32>,
    /// Air interface encryption algorithm the MS supports, None for a clear-only MS
    pub aie_alg: Option<AieAlg>,
}

/// All provisioning data at one version.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub struct SubscriberProvisioningSnapshot {
    /// Version of this data
    pub version: SubscriberProvisioningVersion,
    /// MS profile of ISSIs without an [`Ms`] record. None: such ISSIs are refused.
    pub unknown_ms_profile: Option<u32>,
    /// Settings of GSSIs without a [`TgProfile`]. None: such GSSIs can't be used.
    pub default_tg_profile: Option<DefaultTgProfile>,
    /// Talkgroup profiles, sorted by GSSI
    pub tg_profiles: Vec<TgProfile>,
    /// MS profiles, sorted by identifier
    pub ms_profiles: Vec<MsProfile>,
    /// MSes, sorted by ISSI
    pub mses: Vec<Ms>,
}

/// One change to the provisioning data, which raises its revision by one.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub enum SubscriberProvisioningChange {
    /// Add or replace the talkgroup profile of its GSSI
    PutTgProfile(TgProfile),
    /// Remove the talkgroup profile of GSSI `gssi`
    DeleteTgProfile { gssi: u32 },
    /// Add or replace the MS profile with its identifier
    PutMsProfile(MsProfile),
    /// Remove the MS profile `id`, which nothing refers to
    DeleteMsProfile { id: u32 },
    /// Add or replace the MS with its ISSI
    PutMs(Ms),
    /// Remove the MS with ISSI `issi`
    DeleteMs { issi: u32 },
    /// Set the MS profile `id` of unknown ISSIs
    SetUnknownMsProfile { id: Option<u32> },
    /// Set the settings `profile` of GSSIs without a talkgroup profile
    SetDefaultTgProfile { profile: Option<DefaultTgProfile> },
}

/// An edit a control service asks the subscriber service to make. Each results in one
/// [`SubscriberProvisioningChange`].
#[derive(Clone, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub enum SubscriberProvisioningEdit {
    /// Add or replace the talkgroup profile of its GSSI
    PutTgProfile(TgProfile),
    /// Remove the talkgroup profile of GSSI `gssi`
    DeleteTgProfile { gssi: u32 },
    /// Add an MS profile (`id` None) or replace MS profile `id`
    PutMsProfile {
        id: Option<u32>,
        label: String,
        groups: Vec<(u32, u32)>,
    },
    /// Remove the MS profile `id`; refused while an MS or the unknown-MS setting refers to it
    DeleteMsProfile { id: u32 },
    /// Add or replace the MS with ISSI `issi`, supporting the air interface encryption algorithm
    /// `aie_alg` (None: clear only), setting its 128-bit authentication key K to `key`, or keeping
    /// the current one (if any) when `key` is None
    PutMs {
        issi: u32,
        label: Option<String>,
        tei: Option<u64>,
        enabled: bool,
        profiles: Vec<u32>,
        aie_alg: Option<AieAlg>,
        key: Option<[u8; 16]>,
    },
    /// Remove the MS with ISSI `issi`, with its key K
    DeleteMs { issi: u32 },
    /// Set (Some) or wipe (None) the 128-bit authentication key `key` of the MS with ISSI `issi`
    SetMsKey { issi: u32, key: Option<[u8; 16]> },
    /// Set the MS profile `id` of unknown ISSIs; None refuses them
    SetUnknownMsProfile { id: Option<u32> },
    /// Set the settings `profile` of GSSIs without a talkgroup profile; None makes them unusable
    SetDefaultTgProfile { profile: Option<DefaultTgProfile> },
}
