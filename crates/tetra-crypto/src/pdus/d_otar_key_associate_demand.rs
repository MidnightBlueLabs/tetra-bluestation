use crate::enums::otar_subtype_dl::OtarSubtypeDl;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_dl::MmPduTypeDl;

/// Representation of the D-OTAR KEY ASSOCIATE DEMAND PDU (Clause ETSI TS 100 392-7 V4.1.1, Annex A.3.1).
/// Used by the SwMI to associate or disassociate a cipher key with one or more groups.
// note 1: The GSSI element is repeated; total number GSSI elements = value of "Number groups" element. For 0 < Number of Groups < 31; = 2 for Number of Groups = 31, and GSSI elements shall contain the lowest followed by the highest value GSSI in the range. GSSI can only be provided for a single network within the same PDU.
// note 2: The Address extension element is only present if the network code for which the provided GSSIs relate is different to the serving network.
// note 3: The "explicit response" element is only valid if "Acknowledgment field" is set to "1".
#[derive(Debug)]
pub struct DOtarKeyAssociateDemand {
    /// Type1, 1 bits, If "0" No acknowledgement required If "1" Acknowledgement required,
    pub acknowledgement_flag: bool,
    /// Type1, 1 bits, If "0" MS shall respond if state changes If "1" MS shall always respond See note 3.,
    pub explicit_response: bool,
    /// Type1, 16 bits, Identifies the maximum period over which the MS will randomly choose to respond,
    pub max_response_timer_value: u16,
    /// Type1, 1 bits, SCK/SCKX (0), GCK/GCKX (1),
    pub key_association_type: bool,
    /// Conditional 6 bits, Provided if key type = SCK/SCKX,
    pub sck_select_number: Option<u64>,
    /// Conditional 4 bits, Provided if key type = SCK/SCKX,
    pub sck_subset_grouping_type: Option<u64>,
    /// Conditional 17 bits, Provided if key type = GCK/GCKX,
    pub gck_select_number: Option<u64>,
    /// Type1, 5 bits, (0) reserved, (1 to 30) number of groups, (31) range of groups,
    pub number_of_groups: u8,
    /// Conditional 24 bits, Repeated element See note 1.,
    pub gssi: Option<u64>,
    /// Type2, 24 bits, See note 2.,
    pub address_extension: Option<u64>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl DOtarKeyAssociateDemand {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeDl::DOtar)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarSubtypeDl::KeyAssociateDemand)?;

        // Type1
        let acknowledgement_flag = buffer.read_field(1, "acknowledgement_flag")? != 0;

        // Type1
        let explicit_response = buffer.read_field(1, "explicit_response")? != 0;

        // Type1
        let max_response_timer_value = buffer.read_field(16, "max_response_timer_value")? as u16;

        // Type1
        let key_association_type = buffer.read_field(1, "key_association_type")? != 0;
        // Conditional
        unimplemented!("conditional");
        let sck_select_number = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let sck_subset_grouping_type = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let gck_select_number = if true { Some(0) } else { None };

        // Type1
        let number_of_groups = buffer.read_field(5, "number_of_groups")? as u8;
        // Conditional
        unimplemented!("conditional");
        let gssi = if true { Some(0) } else { None };

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type2
        let address_extension = typed::parse_type2_generic(obit, buffer, 24, "address_extension")?;

        // Read trailing obit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(DOtarKeyAssociateDemand {
            acknowledgement_flag,
            explicit_response,
            max_response_timer_value,
            key_association_type,
            sck_select_number,
            sck_subset_grouping_type,
            gck_select_number,
            number_of_groups,
            gssi,
            address_extension,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeDl::DOtar.into_raw(), 4);
        buffer.write_bits(OtarSubtypeDl::KeyAssociateDemand.into_raw(), 4);
        // Type1
        buffer.write_bits(self.acknowledgement_flag as u64, 1);
        // Type1
        buffer.write_bits(self.explicit_response as u64, 1);
        // Type1
        buffer.write_bits(self.max_response_timer_value as u64, 16);
        // Type1
        buffer.write_bits(self.key_association_type as u64, 1);
        // Conditional
        if let Some(ref value) = self.sck_select_number {
            buffer.write_bits(*value, 6);
        }
        // Conditional
        if let Some(ref value) = self.sck_subset_grouping_type {
            buffer.write_bits(*value, 4);
        }
        // Conditional
        if let Some(ref value) = self.gck_select_number {
            buffer.write_bits(*value, 17);
        }
        // Type1
        buffer.write_bits(self.number_of_groups as u64, 5);
        // Conditional
        if let Some(ref value) = self.gssi {
            buffer.write_bits(*value, 24);
        }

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

impl fmt::Display for DOtarKeyAssociateDemand {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "DOtarKeyAssociateDemand {{ acknowledgement_flag: {:?} explicit_response: {:?} max_response_timer_value: {:?} key_association_type: {:?} sck_select_number: {:?} sck_subset_grouping_type: {:?} gck_select_number: {:?} number_of_groups: {:?} gssi: {:?} address_extension: {:?} }}",
            self.acknowledgement_flag,
            self.explicit_response,
            self.max_response_timer_value,
            self.key_association_type,
            self.sck_select_number,
            self.sck_subset_grouping_type,
            self.gck_select_number,
            self.number_of_groups,
            self.gssi,
            self.address_extension,
        )
    }
}
