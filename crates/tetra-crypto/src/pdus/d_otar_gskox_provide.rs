use crate::enums::otar_extension_dl::OtarExtensionDl;
use crate::enums::otar_subtype_dl::OtarSubtypeDl;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_dl::MmPduTypeDl;
use tetra_pdus::mm::enums::type34_elem_id_dl::MmType34ElemIdDl;

/// Representation of the D-OTAR GSKOX PROVIDE PDU (Clause ETSI TS 100 392-7 V4.1.1 (2022-10), Annex A.2.10a).
/// Shall be used by the infrastructure to provide GSKO or GSKOX and CMG GSSI to an MS.
// note: Optional element not used in this version of the present document and shall not be present in the PDU.
#[derive(Debug)]
pub struct DOtarGskoxProvide {
    /// Type1, 80 bits, Random seed for OTAR
    pub random_seed_for_otar: u64,
    /// Type1, 4 bits, KSG number
    pub ksg_number: u8,
    /// Type1, 16 bits, GSKO-VN
    pub gsko_vn: u16,
    /// Conditional 120 bits, Provided if KSG number is 0000₂ to 0011₂,
    pub sealed_gsko: Option<u64>,
    /// Conditional 288 bits, Provided if KSG number is 0100₂ to 0110₂,
    pub sealed_gskox: Option<u64>,
    /// Type1, 24 bits, GSSI
    pub gssi: u32,
    /// Type2, 24 bits, Reserved (see note)
    pub reserved_see_note_: Option<u64>,
    /// Type3, proprietary
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl DOtarGskoxProvide {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeDl::DOtar)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarSubtypeDl::OtarExtension)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarExtensionDl::GskoxProvide)?;

        // Type1
        let random_seed_for_otar = buffer.read_field(80, "random_seed_for_otar")? as u64;

        // Type1
        let ksg_number = buffer.read_field(4, "ksg_number")? as u8;

        // Type1
        let gsko_vn = buffer.read_field(16, "gsko_vn")? as u16;
        // Conditional
        unimplemented!("conditional");
        let sealed_gsko = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let sealed_gskox = if true { Some(0) } else { None };

        // Type1
        let gssi = buffer.read_field(24, "gssi")? as u32;

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type2
        let reserved_see_note_ = typed::parse_type2_generic(obit, buffer, 24, "reserved_see_note_")?;

        // Type3
        let proprietary = typed::parse_type3_generic(obit, buffer, MmType34ElemIdDl::Proprietary)?;

        // Read trailing mbit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(DOtarGskoxProvide {
            random_seed_for_otar,
            ksg_number,
            gsko_vn,
            sealed_gsko,
            sealed_gskox,
            gssi,
            reserved_see_note_,
            proprietary,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeDl::DOtar.into_raw(), 4);
        buffer.write_bits(OtarSubtypeDl::OtarExtension.into_raw(), 4);
        buffer.write_bits(OtarExtensionDl::GskoxProvide.into_raw(), 4);
        // Type1
        buffer.write_bits(self.random_seed_for_otar as u64, 80);
        // Type1
        buffer.write_bits(self.ksg_number as u64, 4);
        // Type1
        buffer.write_bits(self.gsko_vn as u64, 16);
        // Conditional
        if let Some(ref value) = self.sealed_gsko {
            buffer.write_bits(*value, 120);
        }
        // Conditional
        if let Some(ref value) = self.sealed_gskox {
            buffer.write_bits(*value, 288);
        }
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
        typed::write_type3_generic(obit, buffer, &self.proprietary, MmType34ElemIdDl::Proprietary)?;

        // Write terminating m-bit
        delimiters::write_mbit(buffer, 0);
        Ok(())
    }
}

impl fmt::Display for DOtarGskoxProvide {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "DOtarGskoxProvide {{ random_seed_for_otar: {:?} ksg_number: {:?} gsko_vn: {:?} sealed_gsko: {:?} sealed_gskox: {:?} gssi: {:?} reserved_see_note_: {:?} proprietary: {:?} }}",
            self.random_seed_for_otar,
            self.ksg_number,
            self.gsko_vn,
            self.sealed_gsko,
            self.sealed_gskox,
            self.gssi,
            self.reserved_see_note_,
            self.proprietary,
        )
    }
}
