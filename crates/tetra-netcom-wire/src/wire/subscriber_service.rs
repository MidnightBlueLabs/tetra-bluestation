//! Data records served by the subscriber service, carried in
//! [`NetcomResponse`](super::response::NetcomResponse)s.

use super::tetra::{AieAlg, TdmaTime};
use bitcode::{Decode, Encode};
use serde::{Deserialize, Serialize};

/// One subscriber record in the home location register.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub struct AuthRecord {
    /// ISSI of the subscriber
    pub issi: u32,
    /// Whether this subscriber may currently use the network. Provisioned but
    /// disabled subscribers are listed with `authorized = false`.
    pub authorized: bool,
}

/// One group in the group store.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub struct GroupRecord {
    /// GSSI of the group
    pub gssi: u32,
    /// Human readable name of the group
    pub label: String,
    /// Air interface encryption algorithm for this group, None if not encrypted
    pub aie_alg: Option<AieAlg>,
}

/// One enabled subscriber in the subscriber database. Identity and key
/// material (TEI, K) are never part of this record.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub struct SubscriberRecord {
    /// ISSI of the subscriber
    pub issi: u32,
    /// Groups this subscriber may attach to, as sorted, disjoint inclusive
    /// `(start, end)` ranges, i.e. `tetra_core::ssiset::SsiSet::ranges`. `[(0, MAX_SSI)]`
    /// (`MAX_SSI` = 0xFFFFFF) means all groups; an empty list means none.
    pub groups: Vec<(u32, u32)>,
}

/// One CCK in the key store.
#[derive(Clone, PartialEq, Encode, Decode, Serialize, Deserialize)]
pub struct CckRecord {
    /// CCK identifier
    pub cck_id: u16,
    /// The 80-bit key
    pub key: [u8; 10],
    /// Time from which this CCK is valid, None if valid from the start
    pub valid_from: Option<TdmaTime>,
}

/// Authentication material for a subscriber, supplied by the authentication centre.
/// - `KsKspRsTuple` passes the session keys derived from K for one RS, which is nearly as
///   powerful as K itself.
/// - `Secure` requires the BS to do a second round trip, but key material remains with
///   the authentication centre.
#[derive(Clone, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub enum AuthData {
    /// Session keys KS and KS' (`ksp`) derived from K for the random seed `rs`. The SwMI
    /// challenges the MS itself.
    KsKspRsTuple { ks: [u8; 16], ksp: [u8; 16], rs: [u8; 10] },
    /// No key material leaves the authentication centre. The SwMI sends this
    /// challenge (random seed `rs` and random challenge `rand1`) to the MS and forwards
    /// the answer back with
    /// [`NetcomRequest::AuthVerifyMsResponse`](super::request::NetcomRequest::AuthVerifyMsResponse).
    Secure { rs: [u8; 10], rand1: [u8; 10] },
}
