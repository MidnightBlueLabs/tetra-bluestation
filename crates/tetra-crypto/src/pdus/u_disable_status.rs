use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_ul::MmPduTypeUl;
use tetra_pdus::mm::enums::type34_elem_id_ul::MmType34ElemIdUl;

/// Representation of the U-DISABLE STATUS PDU (Clause ETSI TS 100 392-7 V4.1.1, Annex A.6.3).
/// Sent by the mobile station to inform the infrastructure of its response to an enable or disable request and its resulting status.
#[derive(Debug)]
pub struct UDisableStatus {
    /// Type1, 2 bits, Indicates disabled state of equipment,
    pub equipment_status: u8,
    /// Type1, 2 bits, Indicates disabled state of subscription,
    pub subscription_status: u8,
    /// Type1, 3 bits, Enable/Disable result
    pub enable_disable_result: u8,
    /// Type2, 24 bits, Present only if in response to enable/disable of subscription,
    pub address_extension: Option<u64>,
    /// Type2, 24 bits, Present only if in response to enable/disable of subscription,
    pub ssi: Option<u64>,
    /// Type2, 60 bits, Present only if in response to enable/disable of equipment,
    pub tetra_equipment_identity: Option<u64>,
    /// Type3, Proprietary
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl UDisableStatus {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeUl::UDisableStatus)?;

        // Type1
        let equipment_status = buffer.read_field(2, "equipment_status")? as u8;

        // Type1
        let subscription_status = buffer.read_field(2, "subscription_status")? as u8;

        // Type1
        let enable_disable_result = buffer.read_field(3, "enable_disable_result")? as u8;

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type2
        let address_extension = typed::parse_type2_generic(obit, buffer, 24, "address_extension")?;

        // Type2
        let ssi = typed::parse_type2_generic(obit, buffer, 24, "ssi")?;

        // Type2
        let tetra_equipment_identity = typed::parse_type2_generic(obit, buffer, 60, "tetra_equipment_identity")?;

        // Type3
        let proprietary = typed::parse_type3_generic(obit, buffer, MmType34ElemIdUl::Proprietary)?;

        // Read trailing mbit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(UDisableStatus {
            equipment_status,
            subscription_status,
            enable_disable_result,
            address_extension,
            ssi,
            tetra_equipment_identity,
            proprietary,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeUl::UDisableStatus.into_raw(), 4);
        // Type1
        buffer.write_bits(self.equipment_status as u64, 2);
        // Type1
        buffer.write_bits(self.subscription_status as u64, 2);
        // Type1
        buffer.write_bits(self.enable_disable_result as u64, 3);

        // Check if any optional field present and place o-bit
        let obit =
            self.address_extension.is_some() || self.ssi.is_some() || self.tetra_equipment_identity.is_some() || self.proprietary.is_some();
        delimiters::write_obit(buffer, obit as u8);
        if !obit {
            return Ok(());
        }

        // Type2
        typed::write_type2_generic(obit, buffer, self.address_extension, 24);
        // Type2
        typed::write_type2_generic(obit, buffer, self.ssi, 24);
        // Type2
        typed::write_type2_generic(obit, buffer, self.tetra_equipment_identity, 60);
        // Type3
        typed::write_type3_generic(obit, buffer, &self.proprietary, MmType34ElemIdUl::Proprietary)?;

        // Write terminating m-bit
        delimiters::write_mbit(buffer, 0);
        Ok(())
    }
}

impl fmt::Display for UDisableStatus {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "UDisableStatus {{ equipment_status: {:?} subscription_status: {:?} enable_disable_result: {:?} address_extension: {:?} ssi: {:?} tetra_equipment_identity: {:?} proprietary: {:?} }}",
            self.equipment_status,
            self.subscription_status,
            self.enable_disable_result,
            self.address_extension,
            self.ssi,
            self.tetra_equipment_identity,
            self.proprietary,
        )
    }
}
