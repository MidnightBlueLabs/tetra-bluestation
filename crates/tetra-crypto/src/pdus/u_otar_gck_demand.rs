use crate::enums::otar_subtype_ul::OtarSubtypeUl;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_ul::MmPduTypeUl;
use tetra_pdus::mm::enums::type34_elem_id_ul::MmType34ElemIdUl;

/// Representation of the U-OTAR GCK DEMAND PDU (Clause ETSI TS 100 392-7 V4.1.1 (2022-10), Annex A.2.5).
/// Shall be used by the MS to request GCKs or GCKXs from the SwMI.
// note 1: The total number of GCKs or GCKXs requested in this PDU (i.e. the sum of these elements) shall not be zero and shall not exceed seven.
// note 2: Optional element not used in this version of the present document and shall not be present in the PDU.
#[derive(Debug)]
pub struct UOtarGckDemand {
    /// Type1, 4 bits, Associates GCK/GCKX with a particular encryption algorithm,
    pub ksg_number: u8,
    /// Type1, 3 bits, See note 1,
    pub number_of_gcks_requested_by_gckn: u8,
    /// Conditional 16 bits, Shall be repeated the number of times indicated by the "Number of GCKs requested by GCKN" information element,
    pub gckn: Option<u64>,
    /// Type1, 3 bits, See note 1,
    pub number_of_gcks_requested_by_gssi: u8,
    /// Conditional 24 bits, Shall be repeated the number of times indicated by the "Number of GCKs requested by GSSI" information element,
    pub gssi: Option<u64>,
    /// Type2, 24 bits, See note 2,
    pub reserved: Option<u64>,
    /// Type3, proprietary
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl UOtarGckDemand {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeUl::UOtar)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarSubtypeUl::GckDemand)?;

        // Type1
        let ksg_number = buffer.read_field(4, "ksg_number")? as u8;

        // Type1
        let number_of_gcks_requested_by_gckn = buffer.read_field(3, "number_of_gcks_requested_by_gckn")? as u8;
        // Conditional
        unimplemented!("conditional");
        let gckn = if true { Some(0) } else { None };

        // Type1
        let number_of_gcks_requested_by_gssi = buffer.read_field(3, "number_of_gcks_requested_by_gssi")? as u8;
        // Conditional
        unimplemented!("conditional");
        let gssi = if true { Some(0) } else { None };

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type2
        let reserved = typed::parse_type2_generic(obit, buffer, 24, "reserved")?;

        // Type3
        let proprietary = typed::parse_type3_generic(obit, buffer, MmType34ElemIdUl::Proprietary)?;

        // Read trailing mbit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(UOtarGckDemand {
            ksg_number,
            number_of_gcks_requested_by_gckn,
            gckn,
            number_of_gcks_requested_by_gssi,
            gssi,
            reserved,
            proprietary,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeUl::UOtar.into_raw(), 4);
        buffer.write_bits(OtarSubtypeUl::GckDemand.into_raw(), 4);
        // Type1
        buffer.write_bits(self.ksg_number as u64, 4);
        // Type1
        buffer.write_bits(self.number_of_gcks_requested_by_gckn as u64, 3);
        // Conditional
        if let Some(ref value) = self.gckn {
            buffer.write_bits(*value, 16);
        }
        // Type1
        buffer.write_bits(self.number_of_gcks_requested_by_gssi as u64, 3);
        // Conditional
        if let Some(ref value) = self.gssi {
            buffer.write_bits(*value, 24);
        }

        // Check if any optional field present and place o-bit
        let obit = self.reserved.is_some() || self.proprietary.is_some();
        delimiters::write_obit(buffer, obit as u8);
        if !obit {
            return Ok(());
        }

        // Type2
        typed::write_type2_generic(obit, buffer, self.reserved, 24);
        // Type3
        typed::write_type3_generic(obit, buffer, &self.proprietary, MmType34ElemIdUl::Proprietary)?;

        // Write terminating m-bit
        delimiters::write_mbit(buffer, 0);
        Ok(())
    }
}

impl fmt::Display for UOtarGckDemand {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "UOtarGckDemand {{ ksg_number: {:?} number_of_gcks_requested_by_gckn: {:?} gckn: {:?} number_of_gcks_requested_by_gssi: {:?} gssi: {:?} reserved: {:?} proprietary: {:?} }}",
            self.ksg_number,
            self.number_of_gcks_requested_by_gckn,
            self.gckn,
            self.number_of_gcks_requested_by_gssi,
            self.gssi,
            self.reserved,
            self.proprietary,
        )
    }
}
