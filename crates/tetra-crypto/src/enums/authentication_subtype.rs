//! Authentication sub-type element.

/// ETSI TS 100 392-7 V4.1.1 Clause A.8.6 (table A.40) Authentication sub-type
/// Bits: 2
///
/// Follows the PDU type U-AUTHENTICATION (uplink) or D-AUTHENTICATION (downlink) and
/// identifies the PDU. The values are the same in both directions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AuthenticationSubtype {
    /// U-/D-AUTHENTICATION DEMAND
    Demand = 0,
    /// U-/D-AUTHENTICATION RESPONSE
    Response = 1,
    /// U-/D-AUTHENTICATION RESULT
    Result = 2,
    /// U-/D-AUTHENTICATION REJECT
    Reject = 3,
}

impl std::convert::TryFrom<u64> for AuthenticationSubtype {
    type Error = ();
    fn try_from(x: u64) -> Result<Self, Self::Error> {
        match x {
            0 => Ok(AuthenticationSubtype::Demand),
            1 => Ok(AuthenticationSubtype::Response),
            2 => Ok(AuthenticationSubtype::Result),
            3 => Ok(AuthenticationSubtype::Reject),
            _ => Err(()),
        }
    }
}

impl AuthenticationSubtype {
    /// Convert this enum back into the raw integer value
    pub fn into_raw(self) -> u64 {
        match self {
            AuthenticationSubtype::Demand => 0,
            AuthenticationSubtype::Response => 1,
            AuthenticationSubtype::Result => 2,
            AuthenticationSubtype::Reject => 3,
        }
    }
}

impl From<AuthenticationSubtype> for u64 {
    fn from(e: AuthenticationSubtype) -> Self {
        e.into_raw()
    }
}

impl core::fmt::Display for AuthenticationSubtype {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            AuthenticationSubtype::Demand => write!(f, "Demand"),
            AuthenticationSubtype::Response => write!(f, "Response"),
            AuthenticationSubtype::Result => write!(f, "Result"),
            AuthenticationSubtype::Reject => write!(f, "Reject"),
        }
    }
}
