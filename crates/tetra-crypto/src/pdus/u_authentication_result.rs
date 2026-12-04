use crate::enums::authentication_subtype::AuthenticationSubtype;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_ul::MmPduTypeUl;
use tetra_pdus::mm::enums::type34_elem_id_ul::MmType34ElemIdUl;

/// Representation of the U-AUTHENTICATION RESULT PDU (Clause ETSI TS 100 392-7 V4.1.1 (2022-10), Annex A.1.8).
/// Shall be used by MS-MM to report the result of an authentication of the BS/SwMI.
// note 1: RES1 is conditional on the Mutual authentication flag element. RES1 shall be present if Mutual authentication flag = 1. Otherwise, RES1 shall not be present in the PDU.
#[derive(Debug)]
pub struct UAuthenticationResult {
    /// Type1, 1 bits, Authentication result \[R2\],
    pub result2: bool,
    /// Type1, 1 bits, Mutual authentication flag
    // pub mutual_authentication_flag: bool,
    /// Conditional 32 bits, Response Value \[RES1\], see note,
    pub res1: Option<u64>,
    /// Type3, Proprietary
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl UAuthenticationResult {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeUl::UAuthentication)?;

        let authentication_subtype = buffer.read_field(2, "authentication_subtype")?;
        expect_pdu_type!(authentication_subtype, AuthenticationSubtype::Result)?;

        // Type1
        let result2 = buffer.read_field(1, "result2")? != 0;

        // Type1
        let mutual_authentication_flag = buffer.read_field(1, "mutual_authentication_flag")? != 0;

        // Conditional
        // unimplemented!("conditional"); let res1 = if true { Some(0) } else { None };
        let res1 = if mutual_authentication_flag {
            Some(buffer.read_field(32, "res1")?)
        } else {
            None
        };

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type3
        let proprietary = typed::parse_type3_generic(obit, buffer, MmType34ElemIdUl::Proprietary)?;

        // Read trailing mbit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(UAuthenticationResult {
            result2,
            // mutual_authentication_flag: mutual_authentication_flag,
            res1,
            proprietary,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeUl::UAuthentication.into_raw(), 4);
        buffer.write_bits(AuthenticationSubtype::Result.into_raw(), 2);
        // Type1
        buffer.write_bits(self.result2 as u64, 1);

        // Conditional
        if let Some(res1) = self.res1 {
            buffer.write_bit(1);
            buffer.write_bits(res1 as u64, 32);
        } else {
            buffer.write_bit(0);
        };

        // Check if any optional field present and place o-bit
        let obit = self.proprietary.is_some();
        delimiters::write_obit(buffer, obit as u8);
        if !obit {
            return Ok(());
        }

        // Type3
        typed::write_type3_generic(obit, buffer, &self.proprietary, MmType34ElemIdUl::Proprietary)?;

        // Write terminating m-bit
        delimiters::write_mbit(buffer, 0);
        Ok(())
    }
}

impl fmt::Display for UAuthenticationResult {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "UAuthenticationResult {{ result2: {:?} res1: {:?} proprietary: {:?} }}",
            self.result2, self.res1, self.proprietary,
        )
    }
}
