use crate::enums::authentication_subtype::AuthenticationSubtype;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_ul::MmPduTypeUl;
use tetra_pdus::mm::enums::type34_elem_id_ul::MmType34ElemIdUl;

/// Representation of the U-AUTHENTICATION DEMAND PDU (Clause ETSI TS 100 392-7 V4.1.1 (2022-10), Annex A.1.5).
/// Shall be used by the MS to initiate an authentication of the BS/SwMI.
#[derive(Debug)]
pub struct UAuthenticationDemand {
    /// Type1, 80 bits, Random challenge \[RAND2\],
    pub rand2: [u8; 10],
    /// Type3, Proprietary
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl UAuthenticationDemand {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeUl::UAuthentication)?;

        let authentication_subtype = buffer.read_field(2, "authentication_subtype")?;
        expect_pdu_type!(authentication_subtype, AuthenticationSubtype::Demand)?;

        // Type1
        let mut rand2 = [0u8; 10];
        buffer
            .read_bits_into_slice(&mut rand2, 80)
            .ok_or(PduParseErr::BufferEnded { field: Some("rand2") })?;

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type3
        let proprietary = typed::parse_type3_generic(obit, buffer, MmType34ElemIdUl::Proprietary)?;

        // Read trailing mbit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(UAuthenticationDemand { rand2, proprietary })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeUl::UAuthentication.into_raw(), 4);
        buffer.write_bits(AuthenticationSubtype::Demand.into_raw(), 2);
        // Type1
        buffer.write_from_slice(&self.rand2, 80);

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

impl fmt::Display for UAuthenticationDemand {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "UAuthenticationDemand {{ rand2: {:?} proprietary: {:?} }}",
            self.rand2, self.proprietary,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_authentication_demand_preserves_all_80_challenge_bits() {
        let rand2 = [0xAB, 0xCD, 0x12, 0x34, 0x56, 0x78, 0x90, 0xEF, 0xAA, 0x55];
        let mut buffer = BitBuffer::new_autoexpand(87);
        UAuthenticationDemand { rand2, proprietary: None }.to_bitbuf(&mut buffer).unwrap();
        assert_eq!(buffer.get_len(), 87);
        buffer.seek(0);
        let decoded = UAuthenticationDemand::from_bitbuf(&mut buffer).unwrap();
        assert_eq!(decoded.rand2, rand2);
        assert!(decoded.proprietary.is_none());
        assert_eq!(buffer.get_len_remaining(), 0);
    }
}
