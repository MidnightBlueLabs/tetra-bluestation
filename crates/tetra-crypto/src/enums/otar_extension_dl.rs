//! OTAR extension element, downlink values.

/// ETSI TS 100 392-7 V4.1.1 Clause A.8.58a (table A.85a) OTAR extension
/// Bits: 4
///
/// Identifies the downlink OTAR PDU when the OTAR sub-type is
/// [`OtarExtension`](super::otar_subtype_dl::OtarSubtypeDl::OtarExtension). All uplink values
/// and the downlink values 5 to 15 are reserved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum OtarExtensionDl {
    /// D-OTAR CCKX PROVIDE
    CckxProvide = 0,
    /// D-OTAR SCKX PROVIDE
    SckxProvide = 1,
    /// D-OTAR GCKX PROVIDE
    GckxProvide = 2,
    /// D-OTAR GSKOX PROVIDE
    GskoxProvide = 3,
    /// D-OTAR NEWCELL-X
    OtarNewcellX = 4,
}

impl std::convert::TryFrom<u64> for OtarExtensionDl {
    type Error = ();
    fn try_from(x: u64) -> Result<Self, Self::Error> {
        match x {
            0 => Ok(OtarExtensionDl::CckxProvide),
            1 => Ok(OtarExtensionDl::SckxProvide),
            2 => Ok(OtarExtensionDl::GckxProvide),
            3 => Ok(OtarExtensionDl::GskoxProvide),
            4 => Ok(OtarExtensionDl::OtarNewcellX),
            _ => Err(()),
        }
    }
}

impl OtarExtensionDl {
    /// Convert this enum back into the raw integer value
    pub fn into_raw(self) -> u64 {
        match self {
            OtarExtensionDl::CckxProvide => 0,
            OtarExtensionDl::SckxProvide => 1,
            OtarExtensionDl::GckxProvide => 2,
            OtarExtensionDl::GskoxProvide => 3,
            OtarExtensionDl::OtarNewcellX => 4,
        }
    }
}

impl From<OtarExtensionDl> for u64 {
    fn from(e: OtarExtensionDl) -> Self {
        e.into_raw()
    }
}

impl core::fmt::Display for OtarExtensionDl {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            OtarExtensionDl::CckxProvide => write!(f, "CckxProvide"),
            OtarExtensionDl::SckxProvide => write!(f, "SckxProvide"),
            OtarExtensionDl::GckxProvide => write!(f, "GckxProvide"),
            OtarExtensionDl::GskoxProvide => write!(f, "GskoxProvide"),
            OtarExtensionDl::OtarNewcellX => write!(f, "OtarNewcellx"),
        }
    }
}
