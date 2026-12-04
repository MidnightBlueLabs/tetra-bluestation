use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_dl::MmPduTypeDl;
use tetra_pdus::mm::enums::type34_elem_id_dl::MmType34ElemIdDl;

/// Representation of the D-DISABLE PDU (Clause ETSI TS 100 392-7 V4.1.1, Annex A.6.1).
/// Sent by the infrastructure to indicate that the mobile station shall be disabled, permanently or temporarily.
#[derive(Debug)]
pub struct DDisable {
    /// Type1, 1 bits, Intent or confirm,
    pub intent_confirm: bool,
    /// Type1, 1 bits, Temporary or permanent,
    pub disabling_type: bool,
    /// Type1, 1 bits, Disable equipment,
    pub equipment_disable: bool,
    /// Conditional 60 bits, Present if equipment disable = 1,
    pub tetra_equipment_identity: Option<u64>,
    /// Type1, 1 bits, Disable subscription,
    pub subscription_disable: bool,
    /// Conditional 24 bits, Present if Subscription disable = 1,
    pub address_extension: Option<u64>,
    /// Conditional 24 bits, Present if Subscription disable = 1,
    pub ssi: Option<u64>,
    /// Type2, 160 bits, Authentication challenge
    pub authentication_challenge: Option<u64>,
    /// Type3, Proprietary
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl DDisable {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeDl::DDisable)?;

        // Type1
        let intent_confirm = buffer.read_field(1, "intent_confirm")? != 0;

        // Type1
        let disabling_type = buffer.read_field(1, "disabling_type")? != 0;

        // Type1
        let equipment_disable = buffer.read_field(1, "equipment_disable")? != 0;
        // Conditional
        unimplemented!("conditional");
        let tetra_equipment_identity = if true { Some(0) } else { None };

        // Type1
        let subscription_disable = buffer.read_field(1, "subscription_disable")? != 0;
        // Conditional
        unimplemented!("conditional");
        let address_extension = if true { Some(0) } else { None };
        // Conditional
        unimplemented!("conditional");
        let ssi = if true { Some(0) } else { None };

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type2
        let authentication_challenge = typed::parse_type2_generic(obit, buffer, 160, "authentication_challenge")?;

        // Type3
        let proprietary = typed::parse_type3_generic(obit, buffer, MmType34ElemIdDl::Proprietary)?;

        // Read trailing mbit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(DDisable {
            intent_confirm,
            disabling_type,
            equipment_disable,
            tetra_equipment_identity,
            subscription_disable,
            address_extension,
            ssi,
            authentication_challenge,
            proprietary,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeDl::DDisable.into_raw(), 4);
        // Type1
        buffer.write_bits(self.intent_confirm as u64, 1);
        // Type1
        buffer.write_bits(self.disabling_type as u64, 1);
        // Type1
        buffer.write_bits(self.equipment_disable as u64, 1);
        // Conditional
        if let Some(ref value) = self.tetra_equipment_identity {
            buffer.write_bits(*value, 60);
        }
        // Type1
        buffer.write_bits(self.subscription_disable as u64, 1);
        // Conditional
        if let Some(ref value) = self.address_extension {
            buffer.write_bits(*value, 24);
        }
        // Conditional
        if let Some(ref value) = self.ssi {
            buffer.write_bits(*value, 24);
        }

        // Check if any optional field present and place o-bit
        let obit = self.authentication_challenge.is_some() || self.proprietary.is_some();
        delimiters::write_obit(buffer, obit as u8);
        if !obit {
            return Ok(());
        }

        // Type2
        typed::write_type2_generic(obit, buffer, self.authentication_challenge, 160);
        // Type3
        typed::write_type3_generic(obit, buffer, &self.proprietary, MmType34ElemIdDl::Proprietary)?;

        // Write terminating m-bit
        delimiters::write_mbit(buffer, 0);
        Ok(())
    }
}

impl fmt::Display for DDisable {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "DDisable {{ intent_confirm: {:?} disabling_type: {:?} equipment_disable: {:?} tetra_equipment_identity: {:?} subscription_disable: {:?} address_extension: {:?} ssi: {:?} authentication_challenge: {:?} proprietary: {:?} }}",
            self.intent_confirm,
            self.disabling_type,
            self.equipment_disable,
            self.tetra_equipment_identity,
            self.subscription_disable,
            self.address_extension,
            self.ssi,
            self.authentication_challenge,
            self.proprietary,
        )
    }
}
