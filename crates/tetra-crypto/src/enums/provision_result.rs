//! Provision result element.

/// ETSI TS 100 392-7 V4.1.1 Clause A.8.61 (table A.87) Provision result
/// Bits: 3
///
/// Sent by the MS to tell the SwMI whether it could decrypt a sealed key (CCK/CCKX, SCK/SCKX,
/// GCK/GCKX or GSKO/GSKOX). Value 7 is reserved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ProvisionResult {
    /// Sealed key accepted
    SealedKeyAccepted = 0,
    /// Sealed key failed to decrypt
    SealedKeyFailedToDecrypt = 1,
    /// Incorrect key number (e.g. SCKN, GCKN)
    IncorrectKeyNumber = 2,
    /// OTAR rejected
    OtarRejected = 3,
    /// Incorrect key version number (e.g. SCK-VN, GCK-VN, CCK-id)
    IncorrectKeyVersionNumber = 4,
    /// Identified GSKO-VN not present
    IdentifiedGskoVnNotPresent = 5,
    /// KSG number not supported
    KsgNumberNotSupported = 6,
}

impl std::convert::TryFrom<u64> for ProvisionResult {
    type Error = ();
    fn try_from(x: u64) -> Result<Self, Self::Error> {
        match x {
            0 => Ok(ProvisionResult::SealedKeyAccepted),
            1 => Ok(ProvisionResult::SealedKeyFailedToDecrypt),
            2 => Ok(ProvisionResult::IncorrectKeyNumber),
            3 => Ok(ProvisionResult::OtarRejected),
            4 => Ok(ProvisionResult::IncorrectKeyVersionNumber),
            5 => Ok(ProvisionResult::IdentifiedGskoVnNotPresent),
            6 => Ok(ProvisionResult::KsgNumberNotSupported),
            _ => Err(()),
        }
    }
}

impl ProvisionResult {
    /// Convert this enum back into the raw integer value
    pub fn into_raw(self) -> u64 {
        match self {
            ProvisionResult::SealedKeyAccepted => 0,
            ProvisionResult::SealedKeyFailedToDecrypt => 1,
            ProvisionResult::IncorrectKeyNumber => 2,
            ProvisionResult::OtarRejected => 3,
            ProvisionResult::IncorrectKeyVersionNumber => 4,
            ProvisionResult::IdentifiedGskoVnNotPresent => 5,
            ProvisionResult::KsgNumberNotSupported => 6,
        }
    }
}

impl From<ProvisionResult> for u64 {
    fn from(e: ProvisionResult) -> Self {
        e.into_raw()
    }
}

impl core::fmt::Display for ProvisionResult {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ProvisionResult::SealedKeyAccepted => write!(f, "SealedKeyAccepted"),
            ProvisionResult::SealedKeyFailedToDecrypt => write!(f, "SealedKeyFailedToDecrypt"),
            ProvisionResult::IncorrectKeyNumber => write!(f, "IncorrectKeyNumber"),
            ProvisionResult::OtarRejected => write!(f, "OtarRejected"),
            ProvisionResult::IncorrectKeyVersionNumber => write!(f, "IncorrectKeyVersionNumber"),
            ProvisionResult::IdentifiedGskoVnNotPresent => write!(f, "IdentifiedGskoVnNotPresent"),
            ProvisionResult::KsgNumberNotSupported => write!(f, "KsgNumberNotSupported"),
        }
    }
}
