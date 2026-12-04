use core::fmt;
use tetra_core::BitBuffer;
use tetra_core::PduParseErr;

use crate::mm::fields::ck_provision_information::CkProvisionInformation;

/// Part 7 Clause A.7.1 Authentication downlink
/// This type 3 element shall be appended to D-LOCATION UPDATE ACCEPT to inform the MS about the result of an
/// authentication procedure which has been combined with registration and/or to request that an MS supplies its TEI
/// and/or to supply the MS with CCK information (class 3) or SCK information (class 2) for the cell to which it is
/// registering.

#[derive(Debug, Clone)]
pub struct AuthenticationDownlink {
    /// 1 bit, only valid when part of authentication exchange
    pub result1: bool,
    /// 1 bit
    pub tei_request_flag: bool,
    // 1
    // pub ck_provision_flag: bool,
    /// Variable length
    pub ck_provision_information: Option<CkProvisionInformation>,
}

impl AuthenticationDownlink {
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let res1 = buffer.read_field(1, "ck_request_flag")? != 0;
        let tei_request_flag = buffer.read_field(1, "tei_request_flag")? != 0;
        let ck_provision_flag = buffer.read_field(1, "ck_provision_flag")? != 0;

        let ck_provision_information = if ck_provision_flag {
            Some(CkProvisionInformation::from_bitbuf(buffer)?)
        } else {
            None
        };

        Ok(AuthenticationDownlink {
            result1: res1,
            tei_request_flag,
            ck_provision_information,
        })
    }

    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bit(self.result1 as u8);
        buffer.write_bit(self.tei_request_flag as u8);

        if let Some(ck_provision_information) = &self.ck_provision_information {
            buffer.write_bit(1);
            ck_provision_information.to_bitbuf(buffer)?;
        } else {
            buffer.write_bit(0);
        };

        Ok(())
    }
}

impl fmt::Display for AuthenticationDownlink {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "AuthenticationDownlink {{ res1: {:?} tei_request_flag: {:?} ck_provision_information: {:?} }}",
            self.result1, self.tei_request_flag, self.ck_provision_information,
        )
    }
}
