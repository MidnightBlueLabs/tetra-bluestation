use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_ul::MmPduTypeUl;
use tetra_pdus::mm::enums::type34_elem_id_ul::MmType34ElemIdUl;

/// Representation of the U-INFORMATION PROVIDE PDU (Clause ETSI TS 100 392-7 V4.1.1, Annex A.5.6).
/// Used by MS-MM to inform the SwMI of version number and other information.
// note 1: Present if "Model number information present" = 1.
// note 2: Valid element values 1-63; value of 0 is reserved.
// note 3: Format of information shall be 8 bit ASCII text. The content is outside the scope of the present document.
// note 4: Present if "HW version information present" = 1.
// note 5: Present if "SW version information present" = 1.
// note 6: Present if "AI algorithm information present" = 1.
// note 7: Present if "Additional information present" = 1.
#[derive(Debug)]
pub struct UInformationProvide {
    /// Type1, 4 bits, 0000₂ = Version information provision,
    pub information_provide_pdu_sub_type: u8,
    /// Type1, 24 bits, SSI
    pub ssi: u32,
    /// Type1, 1 bits, Address extension present
    pub address_extension_present: bool,
    /// Conditional 24 bits, Present if "Address extension" = 1,
    pub address_extension: Option<u64>,
    /// Type1, 1 bits, TEI present
    pub tei_present: bool,
    /// Conditional 60 bits, Present if "TEI present" = 1,
    pub tei: Option<u64>,
    /// Type1, 1 bits, Model number information present
    pub model_number_information_present: bool,
    /// Conditional 8 bits, Length of "Model number information" element in bytes Note 1, note 2,
    pub model_number_information_length: Option<u64>,
    /// Conditional Varies bits, Note 1, note 3,
    pub model_number_information: Option<u64>,
    /// Type1, 1 bits, HW version information present
    pub hw_version_information_present: bool,
    /// Conditional 8 bits, Length of "HW version information" element in bytes Note 4, note 2,
    pub hw_version_information_length: Option<u64>,
    /// Conditional Varies bits, Note 4, note 3,
    pub hw_version_information: Option<u64>,
    /// Type1, 1 bits, SW version information present
    pub sw_version_information_present: bool,
    /// Conditional 8 bits, Length of "SW version information" element in bytes Note 5, note 2,
    pub sw_version_length: Option<u64>,
    /// Conditional Varies bits, Note 5, note 3,
    pub sw_version_information: Option<u64>,
    /// Type1, 1 bits, AI algorithm information present
    pub ai_algorithm_information_present: bool,
    /// Conditional 4 bits, Note 6,
    pub number_of_ksgs_present: Option<u64>,
    /// Conditional 4 bits, This element is repeated according to the " Number of KSGs present " value. Note 6,
    pub ksg_number: Option<u64>,
    /// Type1, 1 bits, Additional information present
    pub additional_information_present: bool,
    /// Conditional 8 bits, Length of "Additional information" element in bytes Note 7, note 2,
    pub additional_information_length: Option<u64>,
    /// Conditional Varies bits, Note 7, note 3,
    pub additional_information: Option<u64>,
    /// Type1, 1 bits, Set to 0 if the only PDU, or last PDU sent. Set to 1 if further Information Provide PDUs follow,
    pub further_information_follows: bool,
    /// Type1, 1 bits, The value of "Future Information" shall be zero in the present document. A BS receiving a value of 1 shall discard the remainder of the PDU,
    pub future_information_present: bool,
    /// Type3, The proprietary can only be present in the present document if the 'Future information present' element is set to zero,
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl UInformationProvide {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeUl::UInformationProvide)?;

        // Type1
        let information_provide_pdu_sub_type = buffer.read_field(4, "information_provide_pdu_sub_type")? as u8;

        // Type1
        let ssi = buffer.read_field(24, "ssi")? as u32;

        // Type1
        let address_extension_present = buffer.read_field(1, "address_extension_present")? != 0;
        // Conditional
        unimplemented!("conditional");
        let address_extension = if true { Some(0) } else { None };

        // Type1
        let tei_present = buffer.read_field(1, "tei_present")? != 0;
        // Conditional
        unimplemented!("conditional");
        let tei = if true { Some(0) } else { None };

        // Type1
        let model_number_information_present = buffer.read_field(1, "model_number_information_present")? != 0;
        // Conditional
        unimplemented!("conditional");
        let model_number_information_length = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let model_number_information = if true { Some(0) } else { None };

        // Type1
        let hw_version_information_present = buffer.read_field(1, "hw_version_information_present")? != 0;
        // Conditional
        unimplemented!("conditional");
        let hw_version_information_length = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let hw_version_information = if true { Some(0) } else { None };

        // Type1
        let sw_version_information_present = buffer.read_field(1, "sw_version_information_present")? != 0;
        // Conditional
        unimplemented!("conditional");
        let sw_version_length = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let sw_version_information = if true { Some(0) } else { None };

        // Type1
        let ai_algorithm_information_present = buffer.read_field(1, "ai_algorithm_information_present")? != 0;
        // Conditional
        unimplemented!("conditional");
        let number_of_ksgs_present = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let ksg_number = if true { Some(0) } else { None };

        // Type1
        let additional_information_present = buffer.read_field(1, "additional_information_present")? != 0;
        // Conditional
        unimplemented!("conditional");
        let additional_information_length = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let additional_information = if true { Some(0) } else { None };

        // Type1
        let further_information_follows = buffer.read_field(1, "further_information_follows")? != 0;

        // Type1
        let future_information_present = buffer.read_field(1, "future_information_present")? != 0;

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type3
        let proprietary = typed::parse_type3_generic(obit, buffer, MmType34ElemIdUl::Proprietary)?;

        // Read trailing mbit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(UInformationProvide {
            information_provide_pdu_sub_type,
            ssi,
            address_extension_present,
            address_extension,
            tei_present,
            tei,
            model_number_information_present,
            model_number_information_length,
            model_number_information,
            hw_version_information_present,
            hw_version_information_length,
            hw_version_information,
            sw_version_information_present,
            sw_version_length,
            sw_version_information,
            ai_algorithm_information_present,
            number_of_ksgs_present,
            ksg_number,
            additional_information_present,
            additional_information_length,
            additional_information,
            further_information_follows,
            future_information_present,
            proprietary,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeUl::UInformationProvide.into_raw(), 4);
        // Type1
        buffer.write_bits(self.information_provide_pdu_sub_type as u64, 4);
        // Type1
        buffer.write_bits(self.ssi as u64, 24);
        // Type1
        buffer.write_bits(self.address_extension_present as u64, 1);
        // Conditional
        if let Some(ref value) = self.address_extension {
            buffer.write_bits(*value, 24);
        }
        // Type1
        buffer.write_bits(self.tei_present as u64, 1);
        // Conditional
        if let Some(ref value) = self.tei {
            buffer.write_bits(*value, 60);
        }
        // Type1
        buffer.write_bits(self.model_number_information_present as u64, 1);
        // Conditional
        if let Some(ref value) = self.model_number_information_length {
            buffer.write_bits(*value, 8);
        }
        // Conditional
        if let Some(ref value) = self.model_number_information {
            unimplemented!();
            buffer.write_bits(*value, 999);
        }
        // Type1
        buffer.write_bits(self.hw_version_information_present as u64, 1);
        // Conditional
        if let Some(ref value) = self.hw_version_information_length {
            buffer.write_bits(*value, 8);
        }
        // Conditional
        if let Some(ref value) = self.hw_version_information {
            unimplemented!();
            buffer.write_bits(*value, 999);
        }
        // Type1
        buffer.write_bits(self.sw_version_information_present as u64, 1);
        // Conditional
        if let Some(ref value) = self.sw_version_length {
            buffer.write_bits(*value, 8);
        }
        // Conditional
        if let Some(ref value) = self.sw_version_information {
            unimplemented!();
            buffer.write_bits(*value, 999);
        }
        // Type1
        buffer.write_bits(self.ai_algorithm_information_present as u64, 1);
        // Conditional
        if let Some(ref value) = self.number_of_ksgs_present {
            buffer.write_bits(*value, 4);
        }
        // Conditional
        if let Some(ref value) = self.ksg_number {
            buffer.write_bits(*value, 4);
        }
        // Type1
        buffer.write_bits(self.additional_information_present as u64, 1);
        // Conditional
        if let Some(ref value) = self.additional_information_length {
            buffer.write_bits(*value, 8);
        }
        // Conditional
        if let Some(ref value) = self.additional_information {
            unimplemented!();
            buffer.write_bits(*value, 999);
        }
        // Type1
        buffer.write_bits(self.further_information_follows as u64, 1);
        // Type1
        buffer.write_bits(self.future_information_present as u64, 1);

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

impl fmt::Display for UInformationProvide {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "UInformationProvide {{ information_provide_pdu_sub_type: {:?} ssi: {:?} address_extension_present: {:?} address_extension: {:?} tei_present: {:?} tei: {:?} model_number_information_present: {:?} model_number_information_length: {:?} model_number_information: {:?} hw_version_information_present: {:?} hw_version_information_length: {:?} hw_version_information: {:?} sw_version_information_present: {:?} sw_version_length: {:?} sw_version_information: {:?} ai_algorithm_information_present: {:?} number_of_ksgs_present: {:?} ksg_number: {:?} additional_information_present: {:?} additional_information_length: {:?} additional_information: {:?} further_information_follows: {:?} future_information_present: {:?} proprietary: {:?} }}",
            self.information_provide_pdu_sub_type,
            self.ssi,
            self.address_extension_present,
            self.address_extension,
            self.tei_present,
            self.tei,
            self.model_number_information_present,
            self.model_number_information_length,
            self.model_number_information,
            self.hw_version_information_present,
            self.hw_version_information_length,
            self.hw_version_information,
            self.sw_version_information_present,
            self.sw_version_length,
            self.sw_version_information,
            self.ai_algorithm_information_present,
            self.number_of_ksgs_present,
            self.ksg_number,
            self.additional_information_present,
            self.additional_information_length,
            self.additional_information,
            self.further_information_follows,
            self.future_information_present,
            self.proprietary,
        )
    }
}
