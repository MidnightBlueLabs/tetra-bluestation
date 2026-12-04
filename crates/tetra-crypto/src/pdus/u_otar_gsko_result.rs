use crate::enums::otar_subtype_ul::OtarSubtypeUl;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_ul::MmPduTypeUl;
use tetra_pdus::mm::enums::type34_elem_id_ul::MmType34ElemIdUl;

/// Representation of the U-OTAR GSKO RESULT PDU (Clause ETSI TS 100 392-7 V4.1.1 (2022-10), Annex A.2.12).
/// Shall be used by MS-MM to explicitly accept or reject the GSKO or GSKOX and CMG GSSI provided by the SwMI.
// note: Optional element not used in this version of the present document and shall not be present in the PDU.
#[derive(Debug)]
pub struct UOtarGskoResult {
    /// Type1, 16 bits, GSKO-VN
    pub gsko_vn: u16,
    /// Type1, 3 bits, Provision result
    pub provision_result: u8,
    /// Type1, 24 bits, GSSI
    pub gssi: u32,
    /// Type2, 24 bits, Reserved (see note)
    pub reserved_see_note_: Option<u64>,
    /// Type3, proprietary
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl UOtarGskoResult {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeUl::UOtar)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarSubtypeUl::GskoResult)?;

        // Type1
        let gsko_vn = buffer.read_field(16, "gsko_vn")? as u16;

        // Type1
        let provision_result = buffer.read_field(3, "provision_result")? as u8;

        // Type1
        let gssi = buffer.read_field(24, "gssi")? as u32;

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type2
        let reserved_see_note_ = typed::parse_type2_generic(obit, buffer, 24, "reserved_see_note_")?;

        // Type3
        let proprietary = typed::parse_type3_generic(obit, buffer, MmType34ElemIdUl::Proprietary)?;

        // Read trailing mbit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(UOtarGskoResult {
            gsko_vn,
            provision_result,
            gssi,
            reserved_see_note_,
            proprietary,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeUl::UOtar.into_raw(), 4);
        buffer.write_bits(OtarSubtypeUl::GskoResult.into_raw(), 4);
        // Type1
        buffer.write_bits(self.gsko_vn as u64, 16);
        // Type1
        buffer.write_bits(self.provision_result as u64, 3);
        // Type1
        buffer.write_bits(self.gssi as u64, 24);

        // Check if any optional field present and place o-bit
        let obit = self.reserved_see_note_.is_some() || self.proprietary.is_some();
        delimiters::write_obit(buffer, obit as u8);
        if !obit {
            return Ok(());
        }

        // Type2
        typed::write_type2_generic(obit, buffer, self.reserved_see_note_, 24);
        // Type3
        typed::write_type3_generic(obit, buffer, &self.proprietary, MmType34ElemIdUl::Proprietary)?;

        // Write terminating m-bit
        delimiters::write_mbit(buffer, 0);
        Ok(())
    }
}

impl fmt::Display for UOtarGskoResult {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "UOtarGskoResult {{ gsko_vn: {:?} provision_result: {:?} gssi: {:?} reserved_see_note_: {:?} proprietary: {:?} }}",
            self.gsko_vn, self.provision_result, self.gssi, self.reserved_see_note_, self.proprietary,
        )
    }
}
