use crate::enums::otar_subtype_dl::OtarSubtypeDl;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_dl::MmPduTypeDl;
use tetra_pdus::mm::enums::type34_elem_id_dl::MmType34ElemIdDl;

/// Representation of the D-OTAR SCK REJECT PDU (Clause ETSI TS 100 392-7 V4.1.1 (2022-10), Annex A.2.9a).
/// Shall be used by the infrastructure to reject provision of SCK or SCKX to an MS.
// note 1: This element is repeated according to the "Number of SCKs rejected" value. Each rejected SCK/SCKX shall be associated with its own OTAR reject reason.
// note 2: The Address extension element shall be present only if the network code for which the requested SCK/SCKX relates is different to the serving network.
#[derive(Debug)]
pub struct DOtarSckReject {
    /// Type1, 3 bits, Number of SCKs rejected
    pub number_of_scks_rejected: u8,
    /// Conditional 8 bits, See note 1,
    pub sck_rejected: Option<u64>,
    /// Type1, 3 bits, OTAR Retry Interval
    pub otar_retry_interval: u8,
    /// Type2, 24 bits, See note 2,
    pub address_extension: Option<u64>,
    /// Type3, proprietary
    pub proprietary: Option<Type3FieldGeneric>,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl DOtarSckReject {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeDl::DOtar)?;

        let otar_subtype = buffer.read_field(4, "otar_subtype")?;
        expect_pdu_type!(pdu_type, OtarSubtypeDl::SckReject)?;

        // Type1
        let number_of_scks_rejected = buffer.read_field(3, "number_of_scks_rejected")? as u8;
        // Conditional
        unimplemented!("conditional");
        let sck_rejected = if true { Some(0) } else { None };

        // Type1
        let otar_retry_interval = buffer.read_field(3, "otar_retry_interval")? as u8;

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Type2
        let address_extension = typed::parse_type2_generic(obit, buffer, 24, "address_extension")?;

        // Type3
        let proprietary = typed::parse_type3_generic(obit, buffer, MmType34ElemIdDl::Proprietary)?;

        // Read trailing mbit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(DOtarSckReject {
            number_of_scks_rejected,
            sck_rejected,
            otar_retry_interval,
            address_extension,
            proprietary,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeDl::DOtar.into_raw(), 4);
        buffer.write_bits(OtarSubtypeDl::SckReject.into_raw(), 4);
        // Type1
        buffer.write_bits(self.number_of_scks_rejected as u64, 3);
        // Conditional
        if let Some(ref value) = self.sck_rejected {
            buffer.write_bits(*value, 8);
        }
        // Type1
        buffer.write_bits(self.otar_retry_interval as u64, 3);

        // Check if any optional field present and place o-bit
        let obit = self.address_extension.is_some() || self.proprietary.is_some();
        delimiters::write_obit(buffer, obit as u8);
        if !obit {
            return Ok(());
        }

        // Type2
        typed::write_type2_generic(obit, buffer, self.address_extension, 24);
        // Type3
        typed::write_type3_generic(obit, buffer, &self.proprietary, MmType34ElemIdDl::Proprietary)?;

        // Write terminating m-bit
        delimiters::write_mbit(buffer, 0);
        Ok(())
    }
}

impl fmt::Display for DOtarSckReject {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "DOtarSckReject {{ number_of_scks_rejected: {:?} sck_rejected: {:?} otar_retry_interval: {:?} address_extension: {:?} proprietary: {:?} }}",
            self.number_of_scks_rejected, self.sck_rejected, self.otar_retry_interval, self.address_extension, self.proprietary,
        )
    }
}
