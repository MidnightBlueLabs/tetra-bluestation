use crate::enums::otar_subtype_dl::OtarSubtypeDl;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_dl::MmPduTypeDl;

/// Representation of the D-OTAR KEY DELETE DEMAND PDU (Clause ETSI TS 100 392-7 V4.1.1, Annex A.4a.1).
/// Used by the SwMI to delete air interface key material from the MS.
// note 1: The address extension element shall be present only if the network code for which the deleted key relates is different to the serving network.
// note 2: If key delete type = 001, members of a KAG, the MS shall delete all other SCKNs in other subsets that correspond with the SCKN listed for deletion by the SwMI in this PDU.
#[derive(Debug)]
pub struct DOtarKeyDeleteDemand {
    /// Type1, 3 bits, Key delete type
    pub key_delete_type: u8,
    /// Conditional 5 bits, Provided if key delete type = (000) or (001), individual SCK(s)/SCKX(s) or members of a KAG; indicates number of SCKN elements to follow,
    pub number_of_scks_deleted: Option<u64>,
    /// Conditional 5 bits, Provided if key delete type = (000) or (001), individual SCK(s)/SCKX(s) or members of a KAG; Repeated element, number of elements corresponds to value of Number of SCKs deleted element,
    pub sckn: Option<u64>,
    /// Conditional 4 bits, Provided if key delete type = (010), SCK subset,
    pub sck_subset_grouping_type: Option<u64>,
    /// Conditional 5 bits, Provided if key delete type = (010), SCK subset; Value corresponds to subset number to be deleted,
    pub sck_subset_number: Option<u64>,
    /// Conditional 4 bits, Provided if key delete type = (100) individual GCK(s)/GCKX(s),
    pub number_of_gcks_deleted: Option<u64>,
    /// Conditional 16 bits, Provided if key delete type = (100), individual GCK(s)/GCKX(s); Repeated element, number of elements corresponds to value of Number of GCKs deleted element,
    pub gckn: Option<u64>,
    /// Type2, 24 bits, See note 1.,
    pub address_extension: Option<u64>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl DOtarKeyDeleteDemand {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeDl::DOtar)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarSubtypeDl::KeyDeleteDemand)?;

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

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type2
        let address_extension = typed::parse_type2_generic(obit, buffer, 24, "address_extension")?;

        // Read trailing obit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(DOtarKeyDeleteDemand {
            key_delete_type,
            number_of_scks_deleted,
            sckn,
            sck_subset_grouping_type,
            sck_subset_number,
            number_of_gcks_deleted,
            gckn,
            address_extension,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeDl::DOtar.into_raw(), 4);
        buffer.write_bits(OtarSubtypeDl::KeyDeleteDemand.into_raw(), 4);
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

impl fmt::Display for DOtarKeyDeleteDemand {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "DOtarKeyDeleteDemand {{ key_delete_type: {:?} number_of_scks_deleted: {:?} sckn: {:?} sck_subset_grouping_type: {:?} sck_subset_number: {:?} number_of_gcks_deleted: {:?} gckn: {:?} address_extension: {:?} }}",
            self.key_delete_type,
            self.number_of_scks_deleted,
            self.sckn,
            self.sck_subset_grouping_type,
            self.sck_subset_number,
            self.number_of_gcks_deleted,
            self.gckn,
            self.address_extension,
        )
    }
}
