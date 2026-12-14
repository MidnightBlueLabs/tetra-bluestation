//! Authentication data and CCKs served by the subscriber service, carried in
//! [`NetcomResponse`](super::response::NetcomResponse)s. The provisioning data is in
//! [`subscriber_provisioning`](super::subscriber_provisioning).

use bitcode::{Decode, Encode};
use serde::{Deserialize, Serialize};

/// One CCK in the key store.
#[derive(Clone, PartialEq, Encode, Decode, Serialize, Deserialize)]
pub struct CckRecord {
    /// CCK identifier
    pub cck_id: u16,
    /// The 80-bit key
    pub key: [u8; 10],
}

/// One CCK in the key store, without its key.
#[derive(Debug, Clone, PartialEq, Eq, Encode, Decode, Serialize, Deserialize)]
pub struct CckInfo {
    /// CCK identifier
    pub cck_id: u16,
    /// Wall-clock time the CCK was generated, in milliseconds since the Unix epoch
    pub created_unix_ms: u64,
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
