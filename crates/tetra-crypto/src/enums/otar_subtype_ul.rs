//! OTAR sub-type element, uplink values.

/// ETSI TS 100 392-7 V4.1.1 Clause A.8.58 (table A.85) OTAR sub-type (uplink)
/// Bits: 4
///
/// Identifies the PDU when the PDU type is U-OTAR. Value 14 is reserved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum OtarSubtypeUl {
    /// U-OTAR CCK DEMAND
    CckDemand = 0,
    /// U-OTAR CCK RESULT
    CckResult = 1,
    /// U-OTAR SCK DEMAND
    SckDemand = 2,
    /// U-OTAR SCK RESULT
    SckResult = 3,
    /// U-OTAR GCK DEMAND
    GckDemand = 4,
    /// U-OTAR GCK RESULT
    GckResult = 5,
    /// U-OTAR KEY ASSOCIATE STATUS
    KeyAssociateStatus = 6,
    /// U-OTAR PREPARE
    OtarPrepare = 7,
    /// U-OTAR GSKO DEMAND
    GskoDemand = 8,
    /// U-OTAR GSKO RESULT
    GskoResult = 9,
    /// U-OTAR KEY DELETE RESULT
    KeyDeleteResult = 10,
    /// U-OTAR KEY STATUS RESPONSE
    KeyStatusResponse = 11,
    /// U-OTAR CMG GTSI RESULT
    CmgGtsiResult = 12,
    /// DM SCK activate result, for direct mode
    DmSckActivateResult = 13,
    /// OTAR extension; all uplink OTAR extension values are reserved
    OtarExtension = 15,
}

impl std::convert::TryFrom<u64> for OtarSubtypeUl {
    type Error = ();
    fn try_from(x: u64) -> Result<Self, Self::Error> {
        match x {
            0 => Ok(OtarSubtypeUl::CckDemand),
            1 => Ok(OtarSubtypeUl::CckResult),
            2 => Ok(OtarSubtypeUl::SckDemand),
            3 => Ok(OtarSubtypeUl::SckResult),
            4 => Ok(OtarSubtypeUl::GckDemand),
            5 => Ok(OtarSubtypeUl::GckResult),
            6 => Ok(OtarSubtypeUl::KeyAssociateStatus),
            7 => Ok(OtarSubtypeUl::OtarPrepare),
            8 => Ok(OtarSubtypeUl::GskoDemand),
            9 => Ok(OtarSubtypeUl::GskoResult),
            10 => Ok(OtarSubtypeUl::KeyDeleteResult),
            11 => Ok(OtarSubtypeUl::KeyStatusResponse),
            12 => Ok(OtarSubtypeUl::CmgGtsiResult),
            13 => Ok(OtarSubtypeUl::DmSckActivateResult),
            15 => Ok(OtarSubtypeUl::OtarExtension),
            _ => Err(()),
        }
    }
}

impl OtarSubtypeUl {
    /// Convert this enum back into the raw integer value
    pub fn into_raw(self) -> u64 {
        match self {
            OtarSubtypeUl::CckDemand => 0,
            OtarSubtypeUl::CckResult => 1,
            OtarSubtypeUl::SckDemand => 2,
            OtarSubtypeUl::SckResult => 3,
            OtarSubtypeUl::GckDemand => 4,
            OtarSubtypeUl::GckResult => 5,
            OtarSubtypeUl::KeyAssociateStatus => 6,
            OtarSubtypeUl::OtarPrepare => 7,
            OtarSubtypeUl::GskoDemand => 8,
            OtarSubtypeUl::GskoResult => 9,
            OtarSubtypeUl::KeyDeleteResult => 10,
            OtarSubtypeUl::KeyStatusResponse => 11,
            OtarSubtypeUl::CmgGtsiResult => 12,
            OtarSubtypeUl::DmSckActivateResult => 13,
            OtarSubtypeUl::OtarExtension => 15,
        }
    }
}

impl From<OtarSubtypeUl> for u64 {
    fn from(e: OtarSubtypeUl) -> Self {
        e.into_raw()
    }
}

impl core::fmt::Display for OtarSubtypeUl {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            OtarSubtypeUl::CckDemand => write!(f, "CckDemand"),
            OtarSubtypeUl::CckResult => write!(f, "CckResult"),
            OtarSubtypeUl::SckDemand => write!(f, "SckDemand"),
            OtarSubtypeUl::SckResult => write!(f, "SckResult"),
            OtarSubtypeUl::GckDemand => write!(f, "GckDemand"),
            OtarSubtypeUl::GckResult => write!(f, "GckResult"),
            OtarSubtypeUl::KeyAssociateStatus => write!(f, "KeyAssociateStatus"),
            OtarSubtypeUl::OtarPrepare => write!(f, "OtarPrepare"),
            OtarSubtypeUl::GskoDemand => write!(f, "GskoDemand"),
            OtarSubtypeUl::GskoResult => write!(f, "GskoResult"),
            OtarSubtypeUl::KeyDeleteResult => write!(f, "KeyDeleteResult"),
            OtarSubtypeUl::KeyStatusResponse => write!(f, "KeyStatusResponse"),
            OtarSubtypeUl::CmgGtsiResult => write!(f, "CmgGtsiResult"),
            OtarSubtypeUl::DmSckActivateResult => write!(f, "DmSckActivateResult"),
            OtarSubtypeUl::OtarExtension => write!(f, "OtarExtension"),
        }
    }
}
