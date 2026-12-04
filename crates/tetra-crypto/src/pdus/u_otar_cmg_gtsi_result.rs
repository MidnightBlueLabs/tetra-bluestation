use crate::enums::otar_subtype_ul::OtarSubtypeUl;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_ul::MmPduTypeUl;

/// Representation of the U-OTAR CMG GTSI RESULT PDU (Clause ETSI TS 100 392-7 V4.1.1, Annex A.5.5).
/// Used by the MS to indicate successful reception of a GSSI or GTSI used to receive group-addressed OTAR functions.
// note 1: The address extension element is only present if the network code for which the provided GSSI relates is different to the serving network.
#[derive(Debug)]
pub struct UOtarCmgGtsiResult {
    /// Type1, 24 bits, GSSI
    pub gssi: u32,
    /// Type2, 24 bits, See note.,
    pub address_extension: Option<u64>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl UOtarCmgGtsiResult {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeUl::UOtar)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarSubtypeUl::CmgGtsiResult)?;

        // Type1
        let gssi = buffer.read_field(24, "gssi")? as u32;

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type2
        let address_extension = typed::parse_type2_generic(obit, buffer, 24, "address_extension")?;

        // Read trailing obit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(UOtarCmgGtsiResult { gssi, address_extension })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeUl::UOtar.into_raw(), 4);
        buffer.write_bits(OtarSubtypeUl::CmgGtsiResult.into_raw(), 4);
        // Type1
        buffer.write_bits(self.gssi as u64, 24);

        // Check if any optional field present and place o-bit
        let obit = self.address_extension.is_some();
        delimiters::write_obit(buffer, obit as u8);
        if !obit {
            return Ok(());
        }

        // Type2
        typed::write_type2_generic(obit, buffer, self.address_extension, 24);

        // Write terminating m-bit
        delimiters::write_mbit(buffer, 0);
        Ok(())
    }
}

impl fmt::Display for UOtarCmgGtsiResult {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "UOtarCmgGtsiResult {{ gssi: {:?} address_extension: {:?} }}",
            self.gssi, self.address_extension,
        )
    }
}
