use crate::enums::otar_subtype_ul::OtarSubtypeUl;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_ul::MmPduTypeUl;

/// Representation of the U-OTAR KEY DELETE RESULT PDU (Clause ETSI TS 100 392-7 V4.1.1, Annex A.4a.2).
/// Used by MS-MM to inform the SwMI that it has deleted the required cipher keys.
// note 1: The address extension element shall be present only if the network code for which the deleted key relates is different to the serving network.
// note 2: If the MS sets key delete type = 001, members of a KAG, the MS shall indicate that all other SCKNs in other subsets that correspond with the SCKN listed in this PDU have been deleted.
#[derive(Debug)]
pub struct UOtarKeyDeleteResult {
    /// Type1, 3 bits, Key delete type
    pub key_delete_type: u8,
    /// Conditional 5 bits, Provided if key delete type = (000) or (001), individual SCK(s)/SCKX(s) or members of a KAG; (00000) to (11111) indicate number of individual SCKs/SCKXs to follow,
    pub number_of_scks_deleted: Option<u64>,
    /// Conditional 5 bits, Provided if key delete type = (000) or (001), individual SCK(s)/SCKX(s) or members of a KAG; Repeated element, number of elements corresponds to value of Number of SCKs deleted element,
    pub sckn: Option<u64>,
    /// Conditional 4 bits, Provided if key delete type = (010) or (001), SCK subset or members of a KAG,
    pub sck_subset_grouping_type: Option<u64>,
    /// Conditional 5 bits, Provided if key delete type = (010), SCK subset; Value corresponds to subset number to be deleted,
    pub sck_subset_number: Option<u64>,
    /// Conditional 4 bits, Provided if key delete type = (100) individual GCK(s)/GCKX(s),
    pub number_of_gcks_deleted: Option<u64>,
    /// Conditional 16 bits, Provided if key delete type = (100), individual GCK(s)/GCKX(s); Repeated element, number of elements corresponds to value of Number of GCKs deleted element,
    pub gckn: Option<u64>,
    /// Conditional 16 bits, Provided if key delete type = (110), GSKO/GSKOX,
    pub gsko_vn: Option<u64>,
    /// Conditional 8 bits, Provided if key delete type = (111), Key delete extension,
    pub key_delete_extension_type: Option<u64>,
    /// Conditional 8 bits, Provided if key delete extension type = (00000000), reject,
    pub reject_reason: Option<u64>,
    /// Type2, 24 bits, See note 1. Table A.27d labels this field "(see note 2)", but note 1 is the note that defines the Address extension presence condition; the table cross-reference is treated as an editorial error.,
    pub address_extension: Option<u64>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl UOtarKeyDeleteResult {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeUl::UOtar)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarSubtypeUl::KeyDeleteResult)?;

        // Type1
        let key_delete_type = buffer.read_field(3, "key_delete_type")? as u8;
        // Conditional
        unimplemented!("conditional");
        let number_of_scks_deleted = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let sckn = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let sck_subset_grouping_type = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let sck_subset_number = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let number_of_gcks_deleted = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let gckn = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let gsko_vn = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let key_delete_extension_type = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let reject_reason = if true { Some(0) } else { None };

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type2
        let address_extension = typed::parse_type2_generic(obit, buffer, 24, "address_extension")?;

        // Read trailing obit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(UOtarKeyDeleteResult {
            key_delete_type,
            number_of_scks_deleted,
            sckn,
            sck_subset_grouping_type,
            sck_subset_number,
            number_of_gcks_deleted,
            gckn,
            gsko_vn,
            key_delete_extension_type,
            reject_reason,
            address_extension,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeUl::UOtar.into_raw(), 4);
        buffer.write_bits(OtarSubtypeUl::KeyDeleteResult.into_raw(), 4);
        // Type1
        buffer.write_bits(self.key_delete_type as u64, 3);
        // Conditional
        if let Some(ref value) = self.number_of_scks_deleted {
            buffer.write_bits(*value, 5);
        }
        // Conditional
        if let Some(ref value) = self.sckn {
            buffer.write_bits(*value, 5);
        }
        // Conditional
        if let Some(ref value) = self.sck_subset_grouping_type {
            buffer.write_bits(*value, 4);
        }
        // Conditional
        if let Some(ref value) = self.sck_subset_number {
            buffer.write_bits(*value, 5);
        }
        // Conditional
        if let Some(ref value) = self.number_of_gcks_deleted {
            buffer.write_bits(*value, 4);
        }
        // Conditional
        if let Some(ref value) = self.gckn {
            buffer.write_bits(*value, 16);
        }
        // Conditional
        if let Some(ref value) = self.gsko_vn {
            buffer.write_bits(*value, 16);
        }
        // Conditional
        if let Some(ref value) = self.key_delete_extension_type {
            buffer.write_bits(*value, 8);
        }
        // Conditional
        if let Some(ref value) = self.reject_reason {
            buffer.write_bits(*value, 8);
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

impl fmt::Display for UOtarKeyDeleteResult {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "UOtarKeyDeleteResult {{ key_delete_type: {:?} number_of_scks_deleted: {:?} sckn: {:?} sck_subset_grouping_type: {:?} sck_subset_number: {:?} number_of_gcks_deleted: {:?} gckn: {:?} gsko_vn: {:?} key_delete_extension_type: {:?} reject_reason: {:?} address_extension: {:?} }}",
            self.key_delete_type,
            self.number_of_scks_deleted,
            self.sckn,
            self.sck_subset_grouping_type,
            self.sck_subset_number,
            self.number_of_gcks_deleted,
            self.gckn,
            self.gsko_vn,
            self.key_delete_extension_type,
            self.reject_reason,
            self.address_extension,
        )
    }
}
