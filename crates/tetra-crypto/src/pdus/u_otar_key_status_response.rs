use crate::enums::otar_subtype_ul::OtarSubtypeUl;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_ul::MmPduTypeUl;

/// Representation of the U-OTAR KEY STATUS RESPONSE PDU (Clause ETSI TS 100 392-7 V4.1.1, Annex A.4b.2).
/// Used by the MS to respond to the SwMI's request to report the current numbers and versions of air interface keys held by the MS.
// note 1: The number of "SCK data" elements following the "Number of SCK status" element shall be the same as the value of the "Number of SCK status" element. If MS has no SCKs/SCKXs, or does not have the requested SCK/SCKX, no "SCK data" elements shall be sent.
// note 2: The number of "GCK data" elements following the "Number of GCK status" element shall be the same as the value of the "Number of GCK status" element. If the MS has no GCKs/GCKXs, or does not have the requested GCK/GCKX, no "GCK data" elements shall be sent.
// note 3: The number of "GSKO-VN" elements following the "Number of GSKO status" element shall be the same as the value of the "Number of GSKO status" element. If the MS has no GSKOs/GSKOXs, no "GSKO-VN" elements shall be sent.
// note 4: The address extension element shall be present only if the network code for which the requested key relates is different to the serving network.
#[derive(Debug)]
pub struct UOtarKeyStatusResponse {
    /// Type1, 3 bits, Key status type
    pub key_status_type: u8,
    /// Conditional 4 bits, Provided if key status type = (001), SCK subset,
    pub sck_subset_grouping_type: Option<u64>,
    /// Conditional 5 bits, Provided if key status type = (001), SCK subset,
    pub sck_subset_number: Option<u64>,
    /// Conditional 6 bits, Provided if key status type = (000, 001 or 010), SCK/SCKX, SCK subset or all SCKs/SCKXs,
    pub number_of_sck_status: Option<u64>,
    /// Conditional 21 bits, Provided if key status type = (000, 001 or 010), SCK/SCKX, SCK subset or all SCKs/SCKXs; repeated element,
    pub sck_data: Option<u64>,
    /// Conditional 5 bits, Provided if key status type = (011 or 100), GCK/GCKX or all GCKs/GCKXs,
    pub number_of_gck_status: Option<u64>,
    /// Conditional 32 bits, Provided if key status type = (011 or 100), GCK/GCKX or all GCKs/GCKXs; repeated element,
    pub gck_data: Option<u64>,
    /// Conditional 2 bits, Provided if key status type = (101), GSKO/GSKOX,
    pub number_of_gsko_status: Option<u64>,
    /// Conditional 16 bits, Provided if key status type = (101), GSKO/GSKOX, repeated element,
    pub gsko_vn: Option<u64>,
    /// Conditional 8 bits, Provided if key status type = (110), Reject,
    pub reject_reason: Option<u64>,
    /// Type2, 24 bits, See note 4.,
    pub address_extension: Option<u64>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl UOtarKeyStatusResponse {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeUl::UOtar)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarSubtypeUl::KeyStatusResponse)?;

        // Type1
        let key_status_type = buffer.read_field(3, "key_status_type")? as u8;
        // Conditional
        unimplemented!("conditional");
        let sck_subset_grouping_type = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let sck_subset_number = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let number_of_sck_status = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let sck_data = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let number_of_gck_status = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let gck_data = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let number_of_gsko_status = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let gsko_vn = if true { Some(0) } else { None };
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
        Ok(UOtarKeyStatusResponse {
            key_status_type,
            sck_subset_grouping_type,
            sck_subset_number,
            number_of_sck_status,
            sck_data,
            number_of_gck_status,
            gck_data,
            number_of_gsko_status,
            gsko_vn,
            reject_reason,
            address_extension,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeUl::UOtar.into_raw(), 4);
        buffer.write_bits(OtarSubtypeUl::KeyStatusResponse.into_raw(), 4);
        // Type1
        buffer.write_bits(self.key_status_type as u64, 3);
        // Conditional
        if let Some(ref value) = self.sck_subset_grouping_type {
            buffer.write_bits(*value, 4);
        }
        // Conditional
        if let Some(ref value) = self.sck_subset_number {
            buffer.write_bits(*value, 5);
        }
        // Conditional
        if let Some(ref value) = self.number_of_sck_status {
            buffer.write_bits(*value, 6);
        }
        // Conditional
        if let Some(ref value) = self.sck_data {
            buffer.write_bits(*value, 21);
        }
        // Conditional
        if let Some(ref value) = self.number_of_gck_status {
            buffer.write_bits(*value, 5);
        }
        // Conditional
        if let Some(ref value) = self.gck_data {
            buffer.write_bits(*value, 32);
        }
        // Conditional
        if let Some(ref value) = self.number_of_gsko_status {
            buffer.write_bits(*value, 2);
        }
        // Conditional
        if let Some(ref value) = self.gsko_vn {
            buffer.write_bits(*value, 16);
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

impl fmt::Display for UOtarKeyStatusResponse {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "UOtarKeyStatusResponse {{ key_status_type: {:?} sck_subset_grouping_type: {:?} sck_subset_number: {:?} number_of_sck_status: {:?} sck_data: {:?} number_of_gck_status: {:?} gck_data: {:?} number_of_gsko_status: {:?} gsko_vn: {:?} reject_reason: {:?} address_extension: {:?} }}",
            self.key_status_type,
            self.sck_subset_grouping_type,
            self.sck_subset_number,
            self.number_of_sck_status,
            self.sck_data,
            self.number_of_gck_status,
            self.gck_data,
            self.number_of_gsko_status,
            self.gsko_vn,
            self.reject_reason,
            self.address_extension,
        )
    }
}
