use crate::enums::otar_subtype_dl::OtarSubtypeDl;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_dl::MmPduTypeDl;
use tetra_pdus::mm::enums::type34_elem_id_dl::MmType34ElemIdDl;
use tetra_pdus::mm::fields::cck_information::CckInformation;

/// Representation of the D-OTAR CCK PROVIDE PDU (Clause ETSI TS 100 392-7 V4.1.1 (2022-10), Annex A.2.1).
/// Shall be used by the infrastructure to provide CCK to an MS.
#[derive(Debug)]
pub struct DOtarCckProvide {
    // Type1, 1 bits, CCK provision flag
    // pub cck_provision_flag: bool,
    /// Conditional If CCK provision flag is true,
    pub cck_information: Option<CckInformation>,
    /// Type3, proprietary
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl DOtarCckProvide {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeDl::DOtar)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarSubtypeDl::CckProvide)?;

        // Type1
        let cck_provision_flag = buffer.read_field(1, "cck_provision_flag")? != 0;

        // Conditional
        let cck_information = if cck_provision_flag {
            Some(CckInformation::from_bitbuf(buffer)?)
        } else {
            None
        };

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type3
        let proprietary = typed::parse_type3_generic(obit, buffer, MmType34ElemIdDl::Proprietary)?;

        // Read trailing mbit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(DOtarCckProvide {
            // cck_provision_flag: cck_provision_flag,
            cck_information,
            proprietary,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeDl::DOtar.into_raw(), 4);
        buffer.write_bits(OtarSubtypeDl::CckProvide.into_raw(), 4);

        // Type1 followed by conditional field
        if let Some(cck_information) = &self.cck_information {
            buffer.write_bit(1);
            cck_information.to_bitbuf(buffer)?;
        } else {
            buffer.write_bit(0);
        }

        // Check if any optional field present and place o-bit
        let obit = self.proprietary.is_some();
        delimiters::write_obit(buffer, obit as u8);
        if !obit {
            return Ok(());
        }

        // Type3
        typed::write_type3_generic(obit, buffer, &self.proprietary, MmType34ElemIdDl::Proprietary)?;

        // Write terminating m-bit
        delimiters::write_mbit(buffer, 0);
        Ok(())
    }
}

impl fmt::Display for DOtarCckProvide {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "DOtarCckProvide {{ cck_information: {:?} proprietary: {:?} }}",
            self.cck_information, self.proprietary,
        )
    }
}
