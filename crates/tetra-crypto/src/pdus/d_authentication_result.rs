use crate::enums::authentication_subtype::AuthenticationSubtype;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_dl::MmPduTypeDl;
use tetra_pdus::mm::enums::type34_elem_id_dl::MmType34ElemIdDl;

/// Representation of the D-AUTHENTICATION RESULT PDU (Clause ETSI TS 100 392-7 V4.1.1 (2022-10), Annex A.1.4).
/// Shall be used by the infrastructure to report the result of an MS authentication to the MS.
// note 1: RES2 is conditional on the Mutual authentication flag element. RES2 shall be present if Mutual authentication flag = 1. Otherwise, RES2 shall not be present in the PDU.
#[derive(Debug)]
pub struct DAuthenticationResult {
    /// Type1, 1 bits, Authentication result \[R1\],
    pub result1: bool,
    // Type1, 1 bits, Mutual authentication flag
    // pub mutual_authentication_flag: bool,
    /// Conditional 32 bits, Response Value \[RES2\], see note, provided if needed to complete mutual authentication.
    pub res2: Option<u32>,
    /// Type3, Proprietary1
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl DAuthenticationResult {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeDl::DAuthentication)?;

        let authentication_subtype = buffer.read_field(2, "authentication_subtype")?;
        expect_pdu_type!(authentication_subtype, AuthenticationSubtype::Result)?;

        // Type1
        let result1 = buffer.read_field(1, "result1")? != 0;

        // Type1
        let mutual_authentication_flag = buffer.read_field(1, "mutual_authentication_flag")? != 0;

        // Conditional
        let res2 = if mutual_authentication_flag {
            Some(buffer.read_field(32, "res2")? as u32)
        } else {
            None
        };

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type3
        let proprietary = typed::parse_type3_generic(obit, buffer, MmType34ElemIdDl::Proprietary)?;

        // Read trailing mbit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(DAuthenticationResult {
            result1,
            res2,
            proprietary,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeDl::DAuthentication.into_raw(), 4);
        buffer.write_bits(AuthenticationSubtype::Result.into_raw(), 2);
        // Type1
        buffer.write_bits(self.result1 as u64, 1);

        if let Some(res2) = self.res2 {
            // Type1
            buffer.write_bit(1);
            // Conditional
            buffer.write_bits(res2 as u64, 32);
        } else {
            // Type1
            buffer.write_bit(0);
        };

        // Check if any optional field present and place o-bit
        let obit = self.proprietary.is_some();
        delimiters::write_obit(buffer, obit as u8);
        if !obit {
            return Ok(());
        }

        // Type3
        typed::write_type3_generic(obit, buffer, &self.proprietary, MmType34ElemIdDl::Proprietary)?;

        // Write terminating m-bit
        delimiters::write_mbit(buffer, 0);
        Ok(())
    }
}

impl fmt::Display for DAuthenticationResult {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "DAuthenticationResult {{ result1: {:?} res2: {:?} proprietary: {:?} }}",
            self.result1, self.res2, self.proprietary,
        )
    }
}
