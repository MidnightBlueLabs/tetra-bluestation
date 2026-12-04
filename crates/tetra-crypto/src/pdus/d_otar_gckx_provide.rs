use crate::enums::otar_extension_dl::OtarExtensionDl;
use crate::enums::otar_subtype_dl::OtarSubtypeDl;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_dl::MmPduTypeDl;
use tetra_pdus::mm::enums::type34_elem_id_dl::MmType34ElemIdDl;

/// Representation of the D-OTAR GCKX PROVIDE PDU (Clause ETSI TS 100 392-7 V4.1.1 (2022-10), Annex A.2.4a).
/// Shall be used by the infrastructure to provide GCK or GCKX to an MS.
// note 1: The "explicit response" element is only valid if "Acknowledgment field" is set to "1". If the "explicit response" element = 1, the MS shall respond whether the key provide changes the MS state or not; if "explicit response" = 0, the MS shall only respond if the SwMI provides a key or key version that the MS did not previously have.
// note 2: The number of GCKs/GCKXs provided may not be the same as the number of GCKs/GCKXs originally requested.
// note 3: This element is repeated according to "Number of GCKs provided" value. If "Number of GCKs provided" = 0, there shall be no "GCK key and identifier" elements in the PDU.
// note 4: Where group association indicates GSSI the provided GCKs/GCKXs shall all have the GCKN associated with the indicated GSSI and shall have different GCK-VNs.
// note 5: Optional element not used in this version of the present document and shall not be present in the PDU.
#[derive(Debug)]
pub struct DOtarGckxProvide {
    /// Type1, 1 bits, If "0" No acknowledgement required; if "1" Acknowledgement required,
    pub acknowledgement_flag: bool,
    /// Conditional 1 bits, Provided if Acknowledgement flag set to "0",
    pub reserved: Option<u64>,
    /// Conditional 1 bits, Provided if Acknowledgement flag set to "1",
    pub explicit_response_see_note_1_: Option<u64>,
    /// Type1, 16 bits, Identifies the maximum period of timer T371 over which the MS will randomly choose to respond,
    pub max_response_timer_value: u16,
    /// Type1, 1 bits, Identifies if encrypted with group or individual encryption session key,
    pub session_key: bool,
    /// Conditional 80 bits, Provided if session key for individual,
    pub random_seed_for_otar: Option<u64>,
    /// Conditional 16 bits, Provided if session key for group,
    pub gsko_vn: Option<u64>,
    /// Type1, 4 bits, Associates GCK/GCKX to a particular encryption algorithm,
    pub ksg_number: u8,
    /// Type1, 3 bits, See note 2,
    pub number_of_gcks_provided: u8,
    /// Conditional 152 bits, See note 3; provided if KSG number = 0000₂ to 0011₂,
    pub gck_key_and_identifier: Option<u64>,
    /// Conditional 256 bits, See note 3; provided if KSG number = 0100₂ to 0101₂,
    pub gckx_key_and_identifier: Option<u64>,
    /// Type1, 1 bits, See note 4,
    pub group_association: bool,
    /// Conditional 24 bits, If Group association = GSSI,
    pub gssi: Option<u64>,
    /// Type1, 3 bits, OTAR retry interval
    pub otar_retry_interval: u8,
    /// Type2, 24 bits, See note 5,
    pub reserved2: Option<u64>,
    /// Type3, proprietary
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl DOtarGckxProvide {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeDl::DOtar)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarSubtypeDl::OtarExtension)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarExtensionDl::GckxProvide)?;

        // Type1
        let acknowledgement_flag = buffer.read_field(1, "acknowledgement_flag")? != 0;
        // Conditional
        unimplemented!("conditional");
        let reserved = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let explicit_response_see_note_1_ = if true { Some(0) } else { None };

        // Type1
        let max_response_timer_value = buffer.read_field(16, "max_response_timer_value")? as u16;

        // Type1
        let session_key = buffer.read_field(1, "session_key")? != 0;
        // Conditional
        unimplemented!("conditional");
        let random_seed_for_otar = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let gsko_vn = if true { Some(0) } else { None };

        // Type1
        let ksg_number = buffer.read_field(4, "ksg_number")? as u8;

        // Type1
        let number_of_gcks_provided = buffer.read_field(3, "number_of_gcks_provided")? as u8;
        // Conditional
        unimplemented!("conditional");
        let gck_key_and_identifier = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let gckx_key_and_identifier = if true { Some(0) } else { None };

        // Type1
        let group_association = buffer.read_field(1, "group_association")? != 0;
        // Conditional
        unimplemented!("conditional");
        let gssi = if true { Some(0) } else { None };

        // Type1
        let otar_retry_interval = buffer.read_field(3, "otar_retry_interval")? as u8;

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type2
        let reserved2 = typed::parse_type2_generic(obit, buffer, 24, "reserved2")?;

        // Type3
        let proprietary = typed::parse_type3_generic(obit, buffer, MmType34ElemIdDl::Proprietary)?;

        // Read trailing mbit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(DOtarGckxProvide {
            acknowledgement_flag,
            reserved,
            explicit_response_see_note_1_,
            max_response_timer_value,
            session_key,
            random_seed_for_otar,
            gsko_vn,
            ksg_number,
            number_of_gcks_provided,
            gck_key_and_identifier,
            gckx_key_and_identifier,
            group_association,
            gssi,
            otar_retry_interval,
            reserved2,
            proprietary,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeDl::DOtar.into_raw(), 4);
        buffer.write_bits(OtarSubtypeDl::OtarExtension.into_raw(), 4);
        buffer.write_bits(OtarExtensionDl::GckxProvide.into_raw(), 4);
        // Type1
        buffer.write_bits(self.acknowledgement_flag as u64, 1);
        // Conditional
        if let Some(ref value) = self.reserved {
            buffer.write_bits(*value, 1);
        }
        // Conditional
        if let Some(ref value) = self.explicit_response_see_note_1_ {
            buffer.write_bits(*value, 1);
        }
        // Type1
        buffer.write_bits(self.max_response_timer_value as u64, 16);
        // Type1
        buffer.write_bits(self.session_key as u64, 1);
        // Conditional
        if let Some(ref value) = self.random_seed_for_otar {
            buffer.write_bits(*value, 80);
        }
        // Conditional
        if let Some(ref value) = self.gsko_vn {
            buffer.write_bits(*value, 16);
        }
        // Type1
        buffer.write_bits(self.ksg_number as u64, 4);
        // Type1
        buffer.write_bits(self.number_of_gcks_provided as u64, 3);
        // Conditional
        if let Some(ref value) = self.gck_key_and_identifier {
            buffer.write_bits(*value, 152);
        }
        // Conditional
        if let Some(ref value) = self.gckx_key_and_identifier {
            buffer.write_bits(*value, 256);
        }
        // Type1
        buffer.write_bits(self.group_association as u64, 1);
        // Conditional
        if let Some(ref value) = self.gssi {
            buffer.write_bits(*value, 24);
        }
        // Type1
        buffer.write_bits(self.otar_retry_interval as u64, 3);

        // Check if any optional field present and place o-bit
        let obit = self.reserved2.is_some() || self.proprietary.is_some();
        delimiters::write_obit(buffer, obit as u8);
        if !obit {
            return Ok(());
        }

        // Type2
        typed::write_type2_generic(obit, buffer, self.reserved2, 24);
        // Type3
        typed::write_type3_generic(obit, buffer, &self.proprietary, MmType34ElemIdDl::Proprietary)?;

        // Write terminating m-bit
        delimiters::write_mbit(buffer, 0);
        Ok(())
    }
}

impl fmt::Display for DOtarGckxProvide {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "DOtarGckxProvide {{ acknowledgement_flag: {:?} reserved: {:?} explicit_response_see_note_1_: {:?} max_response_timer_value: {:?} session_key: {:?} random_seed_for_otar: {:?} gsko_vn: {:?} ksg_number: {:?} number_of_gcks_provided: {:?} gck_key_and_identifier: {:?} gckx_key_and_identifier: {:?} group_association: {:?} gssi: {:?} otar_retry_interval: {:?} reserved2: {:?} proprietary: {:?} }}",
            self.acknowledgement_flag,
            self.reserved,
            self.explicit_response_see_note_1_,
            self.max_response_timer_value,
            self.session_key,
            self.random_seed_for_otar,
            self.gsko_vn,
            self.ksg_number,
            self.number_of_gcks_provided,
            self.gck_key_and_identifier,
            self.gckx_key_and_identifier,
            self.group_association,
            self.gssi,
            self.otar_retry_interval,
            self.reserved2,
            self.proprietary,
        )
    }
}
