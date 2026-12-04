use core::fmt;
use tetra_core::BitBuffer;
use tetra_core::PduParseErr;
use tetra_saps::Todo;

use crate::mm::fields::cck_information::CckInformation;

/// Part 7 Clause A.8.14 CK provision information
/// The CK provision information element is used to indicate that either SCK information, CCK information or both are
/// present in the PDU.
#[derive(Debug, Clone)]
pub struct CkProvisionInformation {
    pub sck_information: Option<Todo>,
    pub cck_information: Option<CckInformation>,
}

impl CkProvisionInformation {
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let sck_provision_flag = buffer.read_field(1, "sck_provision_flag")? != 0;
        let sck_information = if sck_provision_flag {
            return Err(PduParseErr::NotImplemented {
                field: Some("sck_information"),
            });
        } else {
            None
        };

        let cck_provision_flag = buffer.read_field(1, "cck_provision_flag")? != 0;
        let cck_information = if cck_provision_flag {
            Some(CckInformation::from_bitbuf(buffer)?)
        } else {
            None
        };

        Ok(CkProvisionInformation {
            sck_information,
            cck_information,
        })
    }

    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        if let Some(_sck_information) = &self.sck_information {
            buffer.write_bit(1);
            // sck_information.to_bitbuf(buffer)?;
            return Err(PduParseErr::NotImplemented {
                field: Some("sck_information"),
            });
        } else {
            buffer.write_bit(0);
        };

        if let Some(cck_information) = &self.cck_information {
            buffer.write_bit(1);
            cck_information.to_bitbuf(buffer)?;
        } else {
            buffer.write_bit(0);
        };

        Ok(())
    }
}

impl fmt::Display for CkProvisionInformation {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "CkProvisionInformation {{ sck: {:?} cck: {:?} }}",
            self.sck_information, self.cck_information,
        )
    }
}
