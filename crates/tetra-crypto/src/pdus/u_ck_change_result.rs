use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_ul::MmPduTypeUl;

/// Representation of the U-CK CHANGE RESULT PDU (Clause ETSI TS 100 392-7 V4.1.1, Annex A.4.2).
/// Used by MS-MM to inform the SwMI that it has registered the required cipher key change.
// note 1: The SCK data or GCK data elements are repeated to inform the SwMI of all keys that have been successfully selected. This may be different to the number demanded by the SwMI.
#[derive(Debug)]
pub struct UCkChangeResult {
    /// Type1, 2 bits, Change of security class
    pub change_of_security_class: u8,
    /// Type1, 3 bits, If "change of security class" is "transition to security class 1" then this element is set to "no cipher key",
    pub key_change_type: u8,
    /// Conditional 1 bits, Provided if key change type = SCK/SCKX; "0" = TMO, "1" = DMO,
    pub sck_use: Option<u64>,
    /// Conditional 4 bits, Provided if key change type = SCK/SCKX; indicates the number of SCK data elements to follow,
    pub number_of_scks_changed: Option<u64>,
    /// Conditional 4 bits, Provided if SCK use = DMO; and Number of SCKs = 0,
    pub sck_subset_grouping_type: Option<u64>,
    /// Conditional 5 bits, Provided if SCK use = DMO; and Number of SCKs = 0,
    pub sck_subset_number: Option<u64>,
    /// Conditional 16 bits, Provided If SCK use = DMO; and Number of SCKs = 0,
    pub sck_vn: Option<u64>,
    /// Conditional 21 bits, Provided if key change type = SCK/SCKX; repeated element See note.,
    pub sck_data: Option<u64>,
    /// Conditional 16 bits, Provided if key change type = CCK/CCKX,
    pub cck_id: Option<u64>,
    /// Conditional 4 bits, Provided if key change type = GCK/GCKX,
    pub number_of_gcks_changed: Option<u64>,
    /// Conditional 32 bits, Provided if key change type = GCK/GCKX; repeated element See note.,
    pub gck_data: Option<u64>,
    /// Conditional 16 bits, Provided if key change type = All GCKs/GCKXs,
    pub gck_vn: Option<u64>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl UCkChangeResult {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeUl::UCkChangeResult)?;

        // Type1
        let change_of_security_class = buffer.read_field(2, "change_of_security_class")? as u8;

        // Type1
        let key_change_type = buffer.read_field(3, "key_change_type")? as u8;
        // Conditional
        unimplemented!("conditional");
        let sck_use = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let number_of_scks_changed = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let sck_subset_grouping_type = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let sck_subset_number = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let sck_vn = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let sck_data = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let cck_id = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let number_of_gcks_changed = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let gck_data = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let gck_vn = if true { Some(0) } else { None };

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Read trailing obit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(UCkChangeResult {
            change_of_security_class,
            key_change_type,
            sck_use,
            number_of_scks_changed,
            sck_subset_grouping_type,
            sck_subset_number,
            sck_vn,
            sck_data,
            cck_id,
            number_of_gcks_changed,
            gck_data,
            gck_vn,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeUl::UCkChangeResult.into_raw(), 4);
        // Type1
        buffer.write_bits(self.change_of_security_class as u64, 2);
        // Type1
        buffer.write_bits(self.key_change_type as u64, 3);
        // Conditional
        if let Some(ref value) = self.sck_use {
            buffer.write_bits(*value, 1);
        }
        // Conditional
        if let Some(ref value) = self.number_of_scks_changed {
            buffer.write_bits(*value, 4);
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
        if let Some(ref value) = self.sck_vn {
            buffer.write_bits(*value, 16);
        }
        // Conditional
        if let Some(ref value) = self.sck_data {
            buffer.write_bits(*value, 21);
        }
        // Conditional
        if let Some(ref value) = self.cck_id {
            buffer.write_bits(*value, 16);
        }
        // Conditional
        if let Some(ref value) = self.number_of_gcks_changed {
            buffer.write_bits(*value, 4);
        }
        // Conditional
        if let Some(ref value) = self.gck_data {
            buffer.write_bits(*value, 32);
        }
        // Conditional
        if let Some(ref value) = self.gck_vn {
            buffer.write_bits(*value, 16);
        }

        // Write terminating m-bit
        delimiters::write_mbit(buffer, 0);
        Ok(())
    }
}

impl fmt::Display for UCkChangeResult {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "UCkChangeResult {{ change_of_security_class: {:?} key_change_type: {:?} sck_use: {:?} number_of_scks_changed: {:?} sck_subset_grouping_type: {:?} sck_subset_number: {:?} sck_vn: {:?} sck_data: {:?} cck_id: {:?} number_of_gcks_changed: {:?} gck_data: {:?} gck_vn: {:?} }}",
            self.change_of_security_class,
            self.key_change_type,
            self.sck_use,
            self.number_of_scks_changed,
            self.sck_subset_grouping_type,
            self.sck_subset_number,
            self.sck_vn,
            self.sck_data,
            self.cck_id,
            self.number_of_gcks_changed,
            self.gck_data,
            self.gck_vn,
        )
    }
}
