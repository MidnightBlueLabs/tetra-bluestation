use crate::enums::authentication_subtype::AuthenticationSubtype;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_ul::MmPduTypeUl;
use tetra_pdus::mm::enums::type34_elem_id_ul::MmType34ElemIdUl;

/// Representation of the U-AUTHENTICATION RESPONSE PDU (Clause ETSI TS 100 392-7 V4.1.1 (2022-10), Annex A.1.7).
/// Shall be used by MS-MM to respond to an authentication demand from the SwMI of the MS.
// note 1: RAND2 is conditional on the Mutual authentication flag element. RAND2 shall be present if Mutual authentication flag = 1. Otherwise, RAND2 shall not be present in the PDU.
#[derive(Debug)]
pub struct UAuthenticationResponse {
    /// Type1, 32 bits, Response Value \[RES1\],
    pub res1: u32,

    // Type1, 1 bits, Mutual authentication flag
    // pub mutual_authentication_flag: bool,
    /// Conditional 80 bits, present when mutual auth. Random challenge \[RAND2\], see note,
    pub rand2: Option<[u8; 10]>,
    /// Type3, Proprietary
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl UAuthenticationResponse {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeUl::UAuthentication)?;

        let authentication_subtype = buffer.read_field(2, "authentication_subtype")?;
        expect_pdu_type!(authentication_subtype, AuthenticationSubtype::Response)?;

        // Type1
        let res1 = buffer.read_field(32, "res1")? as u32;

        // Type1
        let mutual_authentication_flag = buffer.read_field(1, "mutual_authentication_flag")? != 0;

        // Conditional
        let rand2 = if mutual_authentication_flag {
            let mut rand2 = [0u8; 10];
            buffer
                .read_bits_into_slice(&mut rand2, 80)
                .ok_or(PduParseErr::BufferEnded { field: Some("rand2") })?;
            Some(rand2)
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
        Ok(UAuthenticationResponse { res1, rand2, proprietary })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeUl::UAuthentication.into_raw(), 4);
        buffer.write_bits(AuthenticationSubtype::Response.into_raw(), 2);
        // Type1
        buffer.write_bits(self.res1 as u64, 32);

        // Conditional
        if let Some(ref value) = self.rand2 {
            // Mutual authentication flag followed by rand2
            buffer.write_bit(1);
            buffer.write_from_slice(value, 80);
        } else {
            // Mutual authentication flag is false
            buffer.write_bit(0);
        }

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

impl fmt::Display for UAuthenticationResponse {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "UAuthenticationResponse {{ res1: {:?} rand2: {:?} proprietary: {:?} }}",
            self.res1, self.rand2, self.proprietary,
        )
    }
}
