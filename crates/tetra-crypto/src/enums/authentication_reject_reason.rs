//! Authentication reject reason element.

/// ETSI TS 100 392-7 V4.1.1 Clause A.8.4 (table A.38) Authentication reject reason
/// Bits: 3
///
/// Why a demand for authentication is rejected, in D-AUTHENTICATION REJECT and
/// U-AUTHENTICATION REJECT. All other values are reserved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AuthenticationRejectReason {
    /// Authentication not supported
    AuthNotSupported = 0,
}

impl std::convert::TryFrom<u64> for AuthenticationRejectReason {
    type Error = ();
    fn try_from(x: u64) -> Result<Self, Self::Error> {
        match x {
            0 => Ok(AuthenticationRejectReason::AuthNotSupported),
            _ => Err(()),
        }
    }
}

impl AuthenticationRejectReason {
    /// Convert this enum back into the raw integer value
    pub fn into_raw(self) -> u64 {
        match self {
            AuthenticationRejectReason::AuthNotSupported => 0,
        }
    }
}

impl From<AuthenticationRejectReason> for u64 {
    fn from(e: AuthenticationRejectReason) -> Self {
        e.into_raw()
    }
}

impl core::fmt::Display for AuthenticationRejectReason {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            AuthenticationRejectReason::AuthNotSupported => write!(f, "AuthNotSupported"),
        }
    }
}
