use crate::enums::otar_extension_dl::OtarExtensionDl;
use crate::enums::otar_subtype_dl::OtarSubtypeDl;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_dl::MmPduTypeDl;
use tetra_pdus::mm::enums::type34_elem_id_dl::MmType34ElemIdDl;

/// Representation of the D-OTAR CCKX PROVIDE PDU (Clause ETSI TS 100 392-7 V4.1.1 (2022-10), Annex A.2.1a).
/// Shall be used by the infrastructure to provide CCK or CCKX to an MS.
#[derive(Debug)]
pub struct DOtarCckxProvide {
    /// Type1, 1 bits, CCK provision flag
    pub cck_provision_flag: bool,
    /// Conditional 4 bits, Provided if CCK provision flag = 1,
    pub ksg_number: Option<u64>,
    /// Conditional 16 bits, Provided if CCK provision flag = 1,
    pub cck_identifier_cck_id_: Option<u64>,
    /// Conditional 1 bits, Provided if CCK provision flag = 1; 0 = Current, 1 = Future,
    pub key_type_flag: Option<u64>,
    /// Conditional 120 bits, Provided if KSG number element has value 0000₂ to 0011₂,
    pub scck: Option<u64>,
    /// Conditional 224 bits, Provided if KSG number element has value 0100₂ to 0110₂,
    pub scckx: Option<u64>,
    /// Conditional Provided if CCK provision flag = 1; applies to both current and future key (if provided),
    pub cck_location_area_information: Option<u64>,
    /// Conditional 1 bits, Provided if CCK provision flag = 1; always 0 if Key type flag = 1,
    pub future_key_flag: Option<u64>,
    /// Conditional 120 bits, Provided if Future key flag = 1 and KSG number element has value 0000₂ to 0011₂,
    pub scck2: Option<u64>,
    /// Conditional 224 bits, Provided if Future key flag = 1 and KSG number element has value 0100₂ to 0110₂,
    pub scckx2: Option<u64>,
    /// Type3, proprietary
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl DOtarCckxProvide {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeDl::DOtar)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarSubtypeDl::OtarExtension)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarExtensionDl::CckxProvide)?;

        // Type1
        let cck_provision_flag = buffer.read_field(1, "cck_provision_flag")? != 0;
        // Conditional
        unimplemented!("conditional");
        let ksg_number = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let cck_identifier_cck_id_ = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let key_type_flag = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let scck = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let scckx = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let cck_location_area_information = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let future_key_flag = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let scck2 = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let scckx2 = if true { Some(0) } else { None };

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type3
        let proprietary = typed::parse_type3_generic(obit, buffer, MmType34ElemIdDl::Proprietary)?;

        // Read trailing mbit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(DOtarCckxProvide {
            cck_provision_flag,
            ksg_number,
            cck_identifier_cck_id_,
            key_type_flag,
            scck,
            scckx,
            cck_location_area_information,
            future_key_flag,
            scck2,
            scckx2,
            proprietary,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeDl::DOtar.into_raw(), 4);
        buffer.write_bits(OtarSubtypeDl::OtarExtension.into_raw(), 4);
        buffer.write_bits(OtarExtensionDl::CckxProvide.into_raw(), 4);
        // Type1
        buffer.write_bits(self.cck_provision_flag as u64, 1);
        // Conditional
        if let Some(ref value) = self.ksg_number {
            buffer.write_bits(*value, 4);
        }
        // Conditional
        if let Some(ref value) = self.cck_identifier_cck_id_ {
            buffer.write_bits(*value, 16);
        }
        // Conditional
        if let Some(ref value) = self.key_type_flag {
            buffer.write_bits(*value, 1);
        }
        // Conditional
        if let Some(ref value) = self.scck {
            buffer.write_bits(*value, 120);
        }
        // Conditional
        if let Some(ref value) = self.scckx {
            buffer.write_bits(*value, 224);
        }
        // Conditional
        if let Some(ref value) = self.cck_location_area_information {
            unimplemented!();
            buffer.write_bits(*value, 999);
        }
        // Conditional
        if let Some(ref value) = self.future_key_flag {
            buffer.write_bits(*value, 1);
        }
        // Conditional
        if let Some(ref value) = self.scck2 {
            buffer.write_bits(*value, 120);
        }
        // Conditional
        if let Some(ref value) = self.scckx2 {
            buffer.write_bits(*value, 224);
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

impl fmt::Display for DOtarCckxProvide {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "DOtarCckxProvide {{ cck_provision_flag: {:?} ksg_number: {:?} cck_identifier_cck_id_: {:?} key_type_flag: {:?} scck: {:?} scckx: {:?} cck_location_area_information: {:?} future_key_flag: {:?} scck2: {:?} scckx2: {:?} proprietary: {:?} }}",
            self.cck_provision_flag,
            self.ksg_number,
            self.cck_identifier_cck_id_,
            self.key_type_flag,
            self.scck,
            self.scckx,
            self.cck_location_area_information,
            self.future_key_flag,
            self.scck2,
            self.scckx2,
            self.proprietary,
        )
    }
}
