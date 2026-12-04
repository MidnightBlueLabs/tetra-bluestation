use crate::enums::otar_subtype_ul::OtarSubtypeUl;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_ul::MmPduTypeUl;
use tetra_pdus::mm::enums::type34_elem_id_ul::MmType34ElemIdUl;

/// Representation of the U-OTAR CCK RESULT PDU (Clause ETSI TS 100 392-7 V4.1.1 (2022-10), Annex A.2.3).
/// Shall be used by MS-MM to explicitly accept or reject some or all of the CCKs or CCKXs provided by the SwMI.
// note: If D-OTAR CCK PROVIDE, D-OTAR CCKX PROVIDE or D-LOCATION UPDATE ACCEPT gives both current and future CCK/CCKX then this flag is set true and this PDU shall contain two provision result fields. If D-OTAR CCK PROVIDE, D-OTAR CCKX PROVIDE or D-LOCATION UPDATE ACCEPT provides only a future CCK/CCKX then this flag shall be false.
#[derive(Debug)]
pub struct UOtarCckResult {
    /// Type1, 3 bits, Provision result for CCK/CCKX,
    pub provision_result: u8,
    /// Type1, 1 bits, Future key flag
    pub future_key_flag: bool,
    /// Conditional 3 bits, If future key flag is true (see note),
    pub provision_result_future_key_: Option<u64>,
    /// Type3, proprietary
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl UOtarCckResult {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeUl::UOtar)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarSubtypeUl::CckResult)?;

        // Type1
        let provision_result = buffer.read_field(3, "provision_result")? as u8;

        // Type1
        let future_key_flag = buffer.read_field(1, "future_key_flag")? != 0;
        // Conditional
        unimplemented!("conditional");
        let provision_result_future_key_ = if true { Some(0) } else { None };

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type3
        let proprietary = typed::parse_type3_generic(obit, buffer, MmType34ElemIdUl::Proprietary)?;

        // Read trailing mbit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(UOtarCckResult {
            provision_result,
            future_key_flag,
            provision_result_future_key_,
            proprietary,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeUl::UOtar.into_raw(), 4);
        buffer.write_bits(OtarSubtypeUl::CckResult.into_raw(), 4);
        // Type1
        buffer.write_bits(self.provision_result as u64, 3);
        // Type1
        buffer.write_bits(self.future_key_flag as u64, 1);
        // Conditional
        if let Some(ref value) = self.provision_result_future_key_ {
            buffer.write_bits(*value, 3);
        }

        // Check if any optional field present and place o-bit
        let obit = self.proprietary.is_some();
        delimiters::write_obit(buffer, obit as u8);
        if !obit {
            return Ok(());
        }

        // Type3
        typed::write_type3_generic(obit, buffer, &self.proprietary, MmType34ElemIdUl::Proprietary)?;

        // Write terminating m-bit
        delimiters::write_mbit(buffer, 0);
        Ok(())
    }
}

impl fmt::Display for UOtarCckResult {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "UOtarCckResult {{ provision_result: {:?} future_key_flag: {:?} provision_result_future_key_: {:?} proprietary: {:?} }}",
            self.provision_result, self.future_key_flag, self.provision_result_future_key_, self.proprietary,
        )
    }
}
