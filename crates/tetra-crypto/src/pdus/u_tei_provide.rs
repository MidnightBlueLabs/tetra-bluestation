use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_ul::MmPduTypeUl;
use tetra_pdus::mm::enums::type34_elem_id_ul::MmType34ElemIdUl;

/// Representation of the U-TEI PROVIDE PDU (Clause ETSI TS 100 392-7 V4.1.1, Annex A.5.1).
/// Used by MS-MM to inform the SwMI of its terminal equipment identifier.
#[derive(Debug)]
pub struct UTeiProvide {
    /// Type1, 60 bits, TEI
    pub tei: u64,
    /// Type1, 24 bits, SSI
    pub ssi: u32,
    /// Type2, 24 bits, Address extension
    pub address_extension: Option<u64>,
    /// Type3, proprietary
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl UTeiProvide {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeUl::UTeiProvide)?;

        // Type1
        let tei = buffer.read_field(60, "tei")? as u64;

        // Type1
        let ssi = buffer.read_field(24, "ssi")? as u32;

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type2
        let address_extension = typed::parse_type2_generic(obit, buffer, 24, "address_extension")?;

        // Type3
        let proprietary = typed::parse_type3_generic(obit, buffer, MmType34ElemIdUl::Proprietary)?;

        // Read trailing mbit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(UTeiProvide {
            tei,
            ssi,
            address_extension,
            proprietary,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeUl::UTeiProvide.into_raw(), 4);
        // Type1
        buffer.write_bits(self.tei as u64, 60);
        // Type1
        buffer.write_bits(self.ssi as u64, 24);

        // Check if any optional field present and place o-bit
        let obit = self.address_extension.is_some() || self.proprietary.is_some();
        delimiters::write_obit(buffer, obit as u8);
        if !obit {
            return Ok(());
        }

        // Type2
        typed::write_type2_generic(obit, buffer, self.address_extension, 24);
        // Type3
        typed::write_type3_generic(obit, buffer, &self.proprietary, MmType34ElemIdUl::Proprietary)?;

        // Write terminating m-bit
        delimiters::write_mbit(buffer, 0);
        Ok(())
    }
}

impl fmt::Display for UTeiProvide {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "UTeiProvide {{ tei: {:?} ssi: {:?} address_extension: {:?} proprietary: {:?} }}",
            self.tei, self.ssi, self.address_extension, self.proprietary,
        )
    }
}
