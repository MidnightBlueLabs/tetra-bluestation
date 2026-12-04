use crate::enums::authentication_subtype::AuthenticationSubtype;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_dl::MmPduTypeDl;
use tetra_pdus::mm::enums::type34_elem_id_dl::MmType34ElemIdDl;

/// Representation of the D-AUTHENTICATION DEMAND PDU (Clause ETSI TS 100 392-7 V4.1.1 (2022-10), Annex A.1.1).
/// Shall be used by the infrastructure to initiate an authentication of the MS.
#[derive(Debug)]
pub struct DAuthenticationDemand {
    /// Type1, 80 bits, Random challenge \[RAND1\],
    pub rand1: [u8; 10],
    /// Type1, 80 bits, Random Seed \[RS\],
    pub rs: [u8; 10],
    /// Type3, Proprietary
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl DAuthenticationDemand {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeDl::DAuthentication)?;

        let authentication_subtype = buffer.read_field(2, "authentication_subtype")?;
        expect_pdu_type!(authentication_subtype, AuthenticationSubtype::Demand)?;

        // Type1
        let mut rand1 = [0u8; 10];
        buffer
            .read_bits_into_slice(&mut rand1, 80)
            .ok_or(PduParseErr::BufferEnded { field: Some("rand1") })?;

        // Type1
        let mut rs = [0u8; 10];
        buffer
            .read_bits_into_slice(&mut rs, 80)
            .ok_or(PduParseErr::BufferEnded { field: Some("rs") })?;

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type3
        let proprietary = typed::parse_type3_generic(obit, buffer, MmType34ElemIdDl::Proprietary)?;

        // Read trailing mbit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(DAuthenticationDemand { rand1, rs, proprietary })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeDl::DAuthentication.into_raw(), 4);
        buffer.write_bits(AuthenticationSubtype::Demand.into_raw(), 2);
        // Type1
        buffer.write_from_slice(&self.rand1, 80);
        // Type1
        buffer.write_from_slice(&self.rs, 80);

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

impl fmt::Display for DAuthenticationDemand {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "DAuthenticationDemand {{ rand1: {:?} rs: {:?} proprietary: {:?} }}",
            self.rand1, self.rs, self.proprietary,
        )
    }
}
