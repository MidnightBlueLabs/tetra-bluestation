use crate::enums::otar_subtype_ul::OtarSubtypeUl;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_ul::MmPduTypeUl;

/// Representation of the U-OTAR KEY ASSOCIATE STATUS PDU (Clause ETSI TS 100 392-7 V4.1.1, Annex A.3.2).
/// Used by the MS to indicate successful association or disassociation of a cipher key with one or more groups.
// note 1: The Address extension element is only present if the network code for which the provided GSSIs relate is different to the serving network.
#[derive(Debug)]
pub struct UOtarKeyAssociateStatus {
    /// Type1, 1 bits, SCK/SCKX (0), GCK/GCKX (1),
    pub key_association_type: bool,
    /// Conditional 4 bits, Provided if "Key association type" = SCK/SCKX,
    pub sck_subset_grouping_type: Option<u64>,
    /// Type1, 3 bits, Key association status
    pub key_association_status: u8,
    /// Conditional 5 bits, Provided if "Key association status" = "Address not valid", and indicates the number of GSSI fields that follow. Valid range = 1 to 30,
    pub number_of_groups: Option<u64>,
    /// Conditional 24 bits, Provided if "Key association status" = "Address not valid". Element is repeated the number of times indicated by the value of the "Number of groups" element and contains each unknown address,
    pub gssi: Option<u64>,
    /// Type2, 24 bits, See note.,
    pub address_extension: Option<u64>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl UOtarKeyAssociateStatus {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeUl::UOtar)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarSubtypeUl::KeyAssociateStatus)?;

        // Type1
        let key_association_type = buffer.read_field(1, "key_association_type")? != 0;
        // Conditional
        unimplemented!("conditional");
        let sck_subset_grouping_type = if true { Some(0) } else { None };

        // Type1
        let key_association_status = buffer.read_field(3, "key_association_status")? as u8;
        // Conditional
        unimplemented!("conditional");
        let number_of_groups = if true { Some(0) } else { None };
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
        Ok(UOtarKeyAssociateStatus {
            key_association_type,
            sck_subset_grouping_type,
            key_association_status,
            number_of_groups,
            gssi,
            address_extension,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeUl::UOtar.into_raw(), 4);
        buffer.write_bits(OtarSubtypeUl::KeyAssociateStatus.into_raw(), 4);
        // Type1
        buffer.write_bits(self.key_association_type as u64, 1);
        // Conditional
        if let Some(ref value) = self.sck_subset_grouping_type {
            buffer.write_bits(*value, 4);
        }
        // Type1
        buffer.write_bits(self.key_association_status as u64, 3);
        // Conditional
        if let Some(ref value) = self.number_of_groups {
            buffer.write_bits(*value, 5);
        }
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

impl fmt::Display for UOtarKeyAssociateStatus {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "UOtarKeyAssociateStatus {{ key_association_type: {:?} sck_subset_grouping_type: {:?} key_association_status: {:?} number_of_groups: {:?} gssi: {:?} address_extension: {:?} }}",
            self.key_association_type,
            self.sck_subset_grouping_type,
            self.key_association_status,
            self.number_of_groups,
            self.gssi,
            self.address_extension,
        )
    }
}
