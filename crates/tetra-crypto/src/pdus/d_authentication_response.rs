use crate::enums::authentication_subtype::AuthenticationSubtype;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_dl::MmPduTypeDl;
use tetra_pdus::mm::enums::type34_elem_id_dl::MmType34ElemIdDl;

/// Representation of the D-AUTHENTICATION RESPONSE PDU (Clause ETSI TS 100 392-7 V4.1.1 (2022-10), Annex A.1.3).
/// Shall be used by the infrastructure to respond to an authentication demand from the MS.
/// note 1: RAND1 is conditional on the Mutual authentication flag element. RAND1 shall be present if Mutual authentication flag = 1. Otherwise, RAND1 shall not be present in the PDU.
#[derive(Debug)]
pub struct DAuthenticationResponse {
    /// Type1, 80 bits, Random seed \[RS\],
    pub rs: [u8; 10],
    /// Type1, 32 bits, Response value \[RES2\],
    pub res2: u32,
    // Type1, 1 bits, Mutual authentication flag
    // pub mutual_authentication_flag: bool,
    /// Conditional 80 bits, Random challenge \[RAND1\], see note,
    pub rand1: Option<[u8; 10]>,
    /// Type3, Proprietary
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl DAuthenticationResponse {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeDl::DAuthentication)?;

        let authentication_subtype = buffer.read_field(2, "authentication_subtype")?;
        expect_pdu_type!(authentication_subtype, AuthenticationSubtype::Response)?;

        // Type1
        let mut rs = [0u8; 10];
        buffer
            .read_bits_into_slice(&mut rs, 80)
            .ok_or(PduParseErr::BufferEnded { field: Some("rs") })?;

        // Type1
        let res2 = buffer.read_field(32, "res2")? as u32;

        // Type1
        let mutual_authentication_flag = buffer.read_field(1, "mutual_authentication_flag")? != 0; // Conditional
        let rand1 = if mutual_authentication_flag {
            let mut rand1 = [0u8; 10];
            buffer
                .read_bits_into_slice(&mut rand1, 80)
                .ok_or(PduParseErr::BufferEnded { field: Some("rand1") })?;
            Some(rand1)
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
        Ok(DAuthenticationResponse {
            rs,
            res2,
            rand1,
            proprietary,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeDl::DAuthentication.into_raw(), 4);
        buffer.write_bits(AuthenticationSubtype::Response.into_raw(), 2);

        // Type1
        buffer.write_from_slice(&self.rs, 80);

        // Type1
        buffer.write_bits(self.res2 as u64, 32);

        // Conditional
        if let Some(ref rand1) = self.rand1 {
            buffer.write_bit(1);
            buffer.write_from_slice(rand1, 80);
        } else {
            buffer.write_bit(0);
        }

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

impl fmt::Display for DAuthenticationResponse {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "DAuthenticationResponse {{ rs: {:?} res2: {:?} rand1: {:?} proprietary: {:?} }}",
            self.rs, self.res2, self.rand1, self.proprietary,
        )
    }
}
