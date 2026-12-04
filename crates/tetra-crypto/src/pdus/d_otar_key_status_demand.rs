use crate::enums::otar_subtype_dl::OtarSubtypeDl;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_dl::MmPduTypeDl;

/// Representation of the D-OTAR KEY STATUS DEMAND PDU (Clause ETSI TS 100 392-7 V4.1.1, Annex A.4b.1).
/// Used by the SwMI to discover the current numbers and versions of air interface keys held by an MS by means of a status enquiry.
// note 1: The "explicit response" element is only valid if "Acknowledgment flag" is set to "1".
// note 2: The address extension element shall be present only if the network code for which the requested key relates is different to the serving network.
#[derive(Debug)]
pub struct DOtarKeyStatusDemand {
    /// Type1, 1 bits, If "0" No acknowledgement required If "1" Acknowledgement required,
    pub acknowledgement_flag: bool,
    /// Type1, 1 bits, If "0" MS shall respond if state changes If "1" MS shall always respond See note 1.,
    pub explicit_response: bool,
    /// Type1, 16 bits, Identifies the maximum period over which the MS will randomly choose to respond,
    pub max_response_timer_value: u16,
    /// Type1, 3 bits, Key status type
    pub key_status_type: u8,
    /// Conditional 5 bits, If Key status type = (000), SCK/SCKX,
    pub sckn: Option<u64>,
    /// Conditional 4 bits, If Key status type = (001), SCK subset,
    pub sck_subset_grouping_type: Option<u64>,
    /// Conditional 5 bits, If Key status type = (001), SCK subset,
    pub sck_subset_number: Option<u64>,
    /// Conditional 16 bits, If Key status type = (011), GCK/GCKX,
    pub gckn: Option<u64>,
    /// Type2, 24 bits, See note 2.,
    pub address_extension: Option<u64>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl DOtarKeyStatusDemand {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeDl::DOtar)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarSubtypeDl::KeyStatusDemand)?;

        // Type1
        let acknowledgement_flag = buffer.read_field(1, "acknowledgement_flag")? != 0;

        // Type1
        let explicit_response = buffer.read_field(1, "explicit_response")? != 0;

        // Type1
        let max_response_timer_value = buffer.read_field(16, "max_response_timer_value")? as u16;

        // Type1
        let key_status_type = buffer.read_field(3, "key_status_type")? as u8;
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
        Ok(DOtarKeyStatusDemand {
            acknowledgement_flag,
            explicit_response,
            max_response_timer_value,
            key_status_type,
            sckn,
            sck_subset_grouping_type,
            sck_subset_number,
            gckn,
            address_extension,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeDl::DOtar.into_raw(), 4);
        buffer.write_bits(OtarSubtypeDl::KeyStatusDemand.into_raw(), 4);
        // Type1
        buffer.write_bits(self.acknowledgement_flag as u64, 1);
        // Type1
        buffer.write_bits(self.explicit_response as u64, 1);
        // Type1
        buffer.write_bits(self.max_response_timer_value as u64, 16);
        // Type1
        buffer.write_bits(self.key_status_type as u64, 3);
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

impl fmt::Display for DOtarKeyStatusDemand {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "DOtarKeyStatusDemand {{ acknowledgement_flag: {:?} explicit_response: {:?} max_response_timer_value: {:?} key_status_type: {:?} sckn: {:?} sck_subset_grouping_type: {:?} sck_subset_number: {:?} gckn: {:?} address_extension: {:?} }}",
            self.acknowledgement_flag,
            self.explicit_response,
            self.max_response_timer_value,
            self.key_status_type,
            self.sckn,
            self.sck_subset_grouping_type,
            self.sck_subset_number,
            self.gckn,
            self.address_extension,
        )
    }
}
