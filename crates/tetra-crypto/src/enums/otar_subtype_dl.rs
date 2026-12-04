//! OTAR sub-type element, downlink values.

/// ETSI TS 100 392-7 V4.1.1 Clause A.8.58 (table A.85) OTAR sub-type (downlink)
/// Bits: 4
///
/// Identifies the PDU when the PDU type is D-OTAR. Value 14 is reserved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum OtarSubtypeDl {
    /// D-OTAR CCK PROVIDE
    CckProvide = 0,
    /// D-OTAR CCK REJECT
    CckReject = 1,
    /// D-OTAR SCK PROVIDE
    SckProvide = 2,
    /// D-OTAR SCK REJECT
    SckReject = 3,
    /// D-OTAR GCK PROVIDE
    GckProvide = 4,
    /// D-OTAR GCK REJECT
    GckReject = 5,
    /// D-OTAR KEY ASSOCIATE DEMAND
    KeyAssociateDemand = 6,
    /// D-OTAR NEWCELL
    OtarNewcell = 7,
    /// D-OTAR GSKO PROVIDE
    GskoProvide = 8,
    /// D-OTAR GSKO REJECT
    GskoReject = 9,
    /// D-OTAR KEY DELETE DEMAND
    KeyDeleteDemand = 10,
    /// D-OTAR KEY STATUS DEMAND
    KeyStatusDemand = 11,
    /// D-OTAR CMG GTSI PROVIDE
    CmgGtsiProvide = 12,
    /// DM SCK activate, for direct mode
    DmSckActivate = 13,
    /// The PDU is identified by the OTAR extension element that follows
    /// ([`OtarExtensionDl`](super::otar_extension_dl::OtarExtensionDl))
    OtarExtension = 15,
}

impl std::convert::TryFrom<u64> for OtarSubtypeDl {
    type Error = ();
    fn try_from(x: u64) -> Result<Self, Self::Error> {
        match x {
            0 => Ok(OtarSubtypeDl::CckProvide),
            1 => Ok(OtarSubtypeDl::CckReject),
            2 => Ok(OtarSubtypeDl::SckProvide),
            3 => Ok(OtarSubtypeDl::SckReject),
            4 => Ok(OtarSubtypeDl::GckProvide),
            5 => Ok(OtarSubtypeDl::GckReject),
            6 => Ok(OtarSubtypeDl::KeyAssociateDemand),
            7 => Ok(OtarSubtypeDl::OtarNewcell),
            8 => Ok(OtarSubtypeDl::GskoProvide),
            9 => Ok(OtarSubtypeDl::GskoReject),
            10 => Ok(OtarSubtypeDl::KeyDeleteDemand),
            11 => Ok(OtarSubtypeDl::KeyStatusDemand),
            12 => Ok(OtarSubtypeDl::CmgGtsiProvide),
            13 => Ok(OtarSubtypeDl::DmSckActivate),
            15 => Ok(OtarSubtypeDl::OtarExtension),
            _ => Err(()),
        }
    }
}

impl OtarSubtypeDl {
    /// Convert this enum back into the raw integer value
    pub fn into_raw(self) -> u64 {
        match self {
            OtarSubtypeDl::CckProvide => 0,
            OtarSubtypeDl::CckReject => 1,
            OtarSubtypeDl::SckProvide => 2,
            OtarSubtypeDl::SckReject => 3,
            OtarSubtypeDl::GckProvide => 4,
            OtarSubtypeDl::GckReject => 5,
            OtarSubtypeDl::KeyAssociateDemand => 6,
            OtarSubtypeDl::OtarNewcell => 7,
            OtarSubtypeDl::GskoProvide => 8,
            OtarSubtypeDl::GskoReject => 9,
            OtarSubtypeDl::KeyDeleteDemand => 10,
            OtarSubtypeDl::KeyStatusDemand => 11,
            OtarSubtypeDl::CmgGtsiProvide => 12,
            OtarSubtypeDl::DmSckActivate => 13,
            OtarSubtypeDl::OtarExtension => 15,
        }
    }
}

impl From<OtarSubtypeDl> for u64 {
    fn from(e: OtarSubtypeDl) -> Self {
        e.into_raw()
    }
}

impl core::fmt::Display for OtarSubtypeDl {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            OtarSubtypeDl::CckProvide => write!(f, "CckProvide"),
            OtarSubtypeDl::CckReject => write!(f, "CckReject"),
            OtarSubtypeDl::SckProvide => write!(f, "SckProvide"),
            OtarSubtypeDl::SckReject => write!(f, "SckReject"),
            OtarSubtypeDl::GckProvide => write!(f, "GckProvide"),
            OtarSubtypeDl::GckReject => write!(f, "GckReject"),
            OtarSubtypeDl::KeyAssociateDemand => write!(f, "KeyAssociateDemand"),
            OtarSubtypeDl::OtarNewcell => write!(f, "OtarNewcell"),
            OtarSubtypeDl::GskoProvide => write!(f, "GskoProvide"),
            OtarSubtypeDl::GskoReject => write!(f, "GskoReject"),
            OtarSubtypeDl::KeyDeleteDemand => write!(f, "KeyDeleteDemand"),
            OtarSubtypeDl::KeyStatusDemand => write!(f, "KeyStatusDemand"),
            OtarSubtypeDl::CmgGtsiProvide => write!(f, "CmgGtsiProvide"),
            OtarSubtypeDl::DmSckActivate => write!(f, "DmSckActivate"),
            OtarSubtypeDl::OtarExtension => write!(f, "OtarExtension"),
        }
    }
}
