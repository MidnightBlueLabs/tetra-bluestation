use crate::enums::authentication_reject_reason::AuthenticationRejectReason;
use crate::enums::authentication_subtype::AuthenticationSubtype;
use core::fmt;
use tetra_core::expect_pdu_type;
use tetra_core::typed_pdu_fields::*;
use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr};
use tetra_pdus::mm::enums::mm_pdu_type_dl::MmPduTypeDl;

/// Representation of the D-AUTHENTICATION REJECT PDU (Clause ETSI TS 100 392-7 V4.1.1 (2022-10), Annex A.1.2).
/// Shall be used by the infrastructure to report to the MS any rejection of an authentication demand.
#[derive(Debug)]
pub struct DAuthenticationReject {
    /// Type1, 3 bits, Authentication reject reason
    pub authentication_reject_reason: AuthenticationRejectReason,
}

#[allow(unused_variables, unreachable_code)] // TODO FIXME review, finalize and remove this
impl DAuthenticationReject {
    /// Parse from BitBuffer
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let pdu_type = buffer.read_field(4, "pdu_type")?;
        expect_pdu_type!(pdu_type, MmPduTypeDl::DAuthentication)?;

        let authentication_subtype = buffer.read_field(2, "authentication_subtype")?;
        expect_pdu_type!(authentication_subtype, AuthenticationSubtype::Reject)?;

        // Type1
        let val = buffer.read_field(3, "authentication_reject_reason")?;
        let authentication_reject_reason = AuthenticationRejectReason::try_from(val).map_err(|_| PduParseErr::InvalidValue {
            field: "authentication_reject_reason",
            value: val,
        })?;

        // obit designates presence of any further type2, type3 or type4 fields
        let mut obit = delimiters::read_obit(buffer)?;

        // Read trailing obit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }
        Ok(DAuthenticationReject {
            authentication_reject_reason,
        })
    }

    /// Serialize this PDU into the given BitBuffer.
    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(MmPduTypeDl::DAuthentication.into_raw(), 4);
        buffer.write_bits(AuthenticationSubtype::Reject.into_raw(), 2);
        // Type1
        buffer.write_bits(self.authentication_reject_reason as u64, 3);

        // Write terminating m-bit
        delimiters::write_mbit(buffer, 0);
        Ok(())
    }
}

impl fmt::Display for DAuthenticationReject {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "DAuthenticationReject {{ authentication_reject_reason: {:?} }}",
            self.authentication_reject_reason,
        )
    }
}
