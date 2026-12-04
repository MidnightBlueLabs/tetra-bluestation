use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_dl::MmPduTypeDl;

/// Representation of the D-CK CHANGE DEMAND PDU (Clause ETSI TS 100 392-7 V4.1.1, Annex A.4.1).
/// Used by the SwMI to indicate a cipher key change either in the future or immediately.
// note 1: The SCK data or GCK data elements are repeated; total number of SCK data or GCK data elements = value of "Number of SCKs changed" or value of "Number of GCKs changed" element.
// note 2: As specified in ETSI EN 300 392-2 [2], clause 18.5.24.
#[derive(Debug)]
pub struct DCkChangeDemand {
    /// Type1, 1 bits, If "0" No acknowledgement required If "1" Acknowledgement required,
    pub acknowledgement_flag: bool,
    /// Type1, 2 bits, Change of security class
    pub change_of_security_class: u8,
    /// Type1, 3 bits, Key change type
    pub key_change_type: u8,
    /// Conditional 1 bits, Provided if key change type = SCK/SCKX; "0" = TMO, "1" = DMO,
    pub sck_use: Option<u64>,
    /// Conditional 4 bits, Provided if key change type = SCK/SCKX; (0000) indicates subset of SCKs/SCKXs; (1) to (1111) indicate number of single SCKs/SCKXs to follow,
    pub number_of_scks_changed: Option<u64>,
    /// Conditional 4 bits, Provided if SCK use = DMO and Number of SCKs changed = 0,
    pub sck_subset_grouping_type: Option<u64>,
    /// Conditional 5 bits, Provided if SCK use = DMO and Number of SCKs changed = 0,
    pub sck_subset_number: Option<u64>,
    /// Conditional 16 bits, Provided if SCK use = DMO and Number of SCKs changed = 0,
    pub sck_vn: Option<u64>,
    /// Conditional 21 bits, Provided if key change type = SCK/SCKX; and Number of SCKs = 1 to 1111; repeated element See note 1.,
    pub sck_data: Option<u64>,
    /// Conditional 16 bits, Provided if key change type = CCK/CCKX, or if key change type = "Class 3 CCK(X) and GCK(X) activation",
    pub cck_id: Option<u64>,
    /// Conditional 4 bits, Provided if key change type = GCK/GCKX; Reserved (0000₂),
    pub number_of_gcks_changed: Option<u64>,
    /// Conditional 32 bits, Provided if key change type = GCK/GCKX; repeated element See note 1.,
    pub gck_data: Option<u64>,
    /// Conditional 16 bits, Provided if key change type = All GCK/GCKX, or if key change type = "Class 3 CCK(X) and GCK(X) activation",
    pub gck_vn: Option<u64>,
    /// Type1, 2 bits, Time type
    pub time_type: u8,
    /// Conditional 2 bits, Provided if time type = Absolute IV,
    pub slot_number: Option<u64>,
    /// Conditional 5 bits, Provided if time type = Absolute IV,
    pub frame_number: Option<u64>,
    /// Conditional 6 bits, Provided if time type = Absolute IV,
    pub multiframe_number: Option<u64>,
    /// Conditional 16 bits, Provided if time type = Absolute IV,
    pub hyperframe_number: Option<u64>,
    /// Conditional 48 bits, Provided if time type = network time See note 2.,
    pub network_time: Option<u64>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl DCkChangeDemand {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeDl::DCkChangeDemand)?;

        // Type1
        let acknowledgement_flag = buffer.read_field(1, "acknowledgement_flag")? != 0;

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

        // Type1
        let time_type = buffer.read_field(2, "time_type")? as u8;
        // Conditional
        unimplemented!("conditional");
        let slot_number = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let frame_number = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let multiframe_number = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let hyperframe_number = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let network_time = if true { Some(0) } else { None };

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Read trailing obit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(DCkChangeDemand {
            acknowledgement_flag,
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
            time_type,
            slot_number,
            frame_number,
            multiframe_number,
            hyperframe_number,
            network_time,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeDl::DCkChangeDemand.into_raw(), 4);
        // Type1
        buffer.write_bits(self.acknowledgement_flag as u64, 1);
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
        // Type1
        buffer.write_bits(self.time_type as u64, 2);
        // Conditional
        if let Some(ref value) = self.slot_number {
            buffer.write_bits(*value, 2);
        }
        // Conditional
        if let Some(ref value) = self.frame_number {
            buffer.write_bits(*value, 5);
        }
        // Conditional
        if let Some(ref value) = self.multiframe_number {
            buffer.write_bits(*value, 6);
        }
        // Conditional
        if let Some(ref value) = self.hyperframe_number {
            buffer.write_bits(*value, 16);
        }
        // Conditional
        if let Some(ref value) = self.network_time {
            buffer.write_bits(*value, 48);
        }

        // Write terminating m-bit
        delimiters::write_mbit(buffer, 0);
        Ok(())
    }
}

impl fmt::Display for DCkChangeDemand {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "DCkChangeDemand {{ acknowledgement_flag: {:?} change_of_security_class: {:?} key_change_type: {:?} sck_use: {:?} number_of_scks_changed: {:?} sck_subset_grouping_type: {:?} sck_subset_number: {:?} sck_vn: {:?} sck_data: {:?} cck_id: {:?} number_of_gcks_changed: {:?} gck_data: {:?} gck_vn: {:?} time_type: {:?} slot_number: {:?} frame_number: {:?} multiframe_number: {:?} hyperframe_number: {:?} network_time: {:?} }}",
            self.acknowledgement_flag,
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
            self.time_type,
            self.slot_number,
            self.frame_number,
            self.multiframe_number,
            self.hyperframe_number,
            self.network_time,
        )
    }
}
