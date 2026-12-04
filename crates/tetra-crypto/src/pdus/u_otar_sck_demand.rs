use crate::enums::otar_subtype_ul::OtarSubtypeUl;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_ul::MmPduTypeUl;
use tetra_pdus::mm::enums::type34_elem_id_ul::MmType34ElemIdUl;

/// Representation of the U-OTAR SCK DEMAND PDU (Clause ETSI TS 100 392-7 V4.1.1 (2022-10), Annex A.2.8).
/// Shall be used by the MS to request SCK or SCKX from the SwMI.
// note 1: This element is repeated according to the "Number of SCKs element. Requested" value.
// note 2: The Address extension element shall be present only if the network code for which the requested SCK relates is different to the serving network.
#[derive(Debug)]
pub struct UOtarSckDemand {
    /// Type1, 4 bits, Associates SCK/SCKX with a particular encryption algorithm,
    pub ksg_number: u8,
    /// Type1, 3 bits, Number of SCKs requested
    pub number_of_scks_requested: u8,
    /// Conditional 5 bits, See note 1,
    pub sck_number_sckn_: Option<u64>,
    /// Type2, 24 bits, See note 2,
    pub address_extension: Option<u64>,
    /// Type3, proprietary
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl UOtarSckDemand {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeUl::UOtar)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarSubtypeUl::SckDemand)?;

        // Type1
        let ksg_number = buffer.read_field(4, "ksg_number")? as u8;

        // Type1
        let number_of_scks_requested = buffer.read_field(3, "number_of_scks_requested")? as u8;
        // Conditional
        unimplemented!("conditional");
        let sck_number_sckn_ = if true { Some(0) } else { None };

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
        Ok(UOtarSckDemand {
            ksg_number,
            number_of_scks_requested,
            sck_number_sckn_,
            address_extension,
            proprietary,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeUl::UOtar.into_raw(), 4);
        buffer.write_bits(OtarSubtypeUl::SckDemand.into_raw(), 4);
        // Type1
        buffer.write_bits(self.ksg_number as u64, 4);
        // Type1
        buffer.write_bits(self.number_of_scks_requested as u64, 3);
        // Conditional
        if let Some(ref value) = self.sck_number_sckn_ {
            buffer.write_bits(*value, 5);
        }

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

impl fmt::Display for UOtarSckDemand {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "UOtarSckDemand {{ ksg_number: {:?} number_of_scks_requested: {:?} sck_number_sckn_: {:?} address_extension: {:?} proprietary: {:?} }}",
            self.ksg_number, self.number_of_scks_requested, self.sck_number_sckn_, self.address_extension, self.proprietary,
        )
    }
}
