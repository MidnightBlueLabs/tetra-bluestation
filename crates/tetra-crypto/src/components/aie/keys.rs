//! Cipher keys (CK) for TEA set A, 80 bits each (TS 100 392-7 clauses 4.2.1 to 4.2.4).
//!
//! These keys are not used for encryption directly. [`tb5`](super::crypt::tb5) first turns
//! them into an encryption cipher key (ECK). The identity encryption mechanism (TA61) uses
//! the CCK or SCK directly.

pub use tetra_core::GckN;

/// Static cipher key (SCK), used in security class 2 cells, in class 3 cells in fallback mode
/// and in direct mode (clause 4.2.4).
#[derive(Debug)]
pub struct Sck {
    /// SCK set version number this key belongs to
    pub sck_vn: u16,
    /// Identification of this SCK within the MNI, 0 <= SCK N <= 31
    pub sck_n: u8,
    /// The 80-bit key data
    pub key: [u8; 10],
}

/// Common cipher key (CCK), used in security class 3 for group addressed downlink traffic and
/// for encrypted short identities (clause 4.2.3). One CCK is in use per location area.
#[derive(Debug, Clone)]
pub struct Cck {
    /// CCK identifier (CCK-id), the version of this CCK. Its least significant bit selects the
    /// active CCK in the encryption mode element of the downlink MAC-RESOURCE PDU.
    pub cck_id: u16,
    // la_list: CckAppliccability,
    /// The 80-bit key data
    pub key: [u8; 10],
}

/// Derived cipher key (DCK) of one MS, resulting from its authentication with TB4. Used in
/// security class 3 for traffic between the SwMI and that MS, and to seal the CCK
/// (clause 4.2.1).
#[derive(Debug, Clone)]
pub struct Dck {
    /// The ISSI with which this DCK was negotiated
    pub issi: u32,
    /// The 80-bit key data
    pub key: [u8; 10],
}

// #[derive(Debug)]
// pub struct Gck {
//     gck_n: u16,
//     gck_vn: u16,
//     key: [u8; 10],
// }

// #[derive(Debug)]
// pub struct Mgck {
//     /// The 16-bit CCK ID used to derive this MGCK
//     cck_id: u16,
//     /// The 16-bit GCK VN used to derive this MGCK
//     gck_vn: u16,
//     key: [u8; 10]
// }
