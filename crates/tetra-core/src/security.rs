//! Air interface security identifiers: encryption algorithms ([`AieAlg`]), security
//! classes ([`SecurityClass`]) and group cipher key numbers ([`GckN`]), see ETSI TS 100 392-7.

use bitcode::{Decode, Encode};
use serde::{Deserialize, Serialize};

/// Air interface encryption algorithm (TEA)
#[derive(Debug, PartialEq, Eq, Clone, Copy, Encode, Decode, Serialize, Deserialize)]
#[repr(u8)]
pub enum AieAlg {
    Tea1,
    Tea2,
    Tea3,
    Tea4,
    Tea5,
    Tea6,
    Tea7,
}

/// KSG numbers from TS 100 392-7 table A.73.
impl AieAlg {
    pub fn from_pdu_ksg_number(ksg_number: u8) -> Result<Self, ()> {
        match ksg_number {
            0 => Ok(Self::Tea1),
            1 => Ok(Self::Tea2),
            2 => Ok(Self::Tea3),
            3 => Ok(Self::Tea4),
            4 => Ok(Self::Tea5),
            5 => Ok(Self::Tea6),
            6 => Ok(Self::Tea7),
            _ => Err(()),
        }
    }

    pub fn to_pdu_ksg_number(&self) -> u8 {
        match self {
            AieAlg::Tea1 => 0,
            AieAlg::Tea2 => 1,
            AieAlg::Tea3 => 2,
            AieAlg::Tea4 => 3,
            AieAlg::Tea5 => 4,
            AieAlg::Tea6 => 5,
            AieAlg::Tea7 => 6,
        }
    }
}

impl AieAlg {
    /// Algorithms implemented by the air-interface crypto backend. Whether one is compiled into
    /// a build is told by `tetra_crypto::components::aie::is_compiled`.
    pub fn is_supported(self) -> bool {
        matches!(self, Self::Tea1 | Self::Tea2 | Self::Tea3)
    }
}

/// Group cipher key number (GCKN), identifying a GCK within the network
/// (TS 100 392-7 clause A.8.28)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GckN(pub u16);

/// Air interface security class of a cell or subscriber (class 1 = no air interface encryption).
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(u8)]
pub enum SecurityClass {
    Class1 = 1,
    Class2 = 2,
    Class3 = 3,
}

impl TryFrom<u8> for SecurityClass {
    type Error = ();

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            1 => Ok(Self::Class1),
            2 => Ok(Self::Class2),
            3 => Ok(Self::Class3),
            _ => Err(()),
        }
    }
}

impl From<SecurityClass> for u8 {
    fn from(value: SecurityClass) -> Self {
        value as u8
    }
}
