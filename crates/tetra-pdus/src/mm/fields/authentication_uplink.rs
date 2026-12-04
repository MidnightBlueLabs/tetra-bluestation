use core::fmt;
use tetra_core::BitBuffer;
use tetra_core::PduParseErr;
use tetra_core::typed_pdu_fields::delimiters;
use tetra_core::typed_pdu_fields::typed;

/// Part 7 Clause A.7.2 Authentication uplink
/// This type 3 element shall be appended to U-LOCATION UPDATE DEMAND when the MS combines a registration
/// request with a request to authenticate the SwMI or when the MS requests the CCK (class 3) or SCK (class 2)
/// information for the cell to which it is registering.
#[derive(Debug, Clone)]
pub struct AuthenticationUplink {
    /// 1 bit
    pub ck_request_flag: bool,
    /// 80 bit, optional, type2
    pub rand2: Option<[u8; 10]>,
}

impl AuthenticationUplink {
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let ck_request_flag = buffer.read_field(1, "ck_request_flag")? != 0;

        let mut obit = delimiters::read_obit(buffer)?;

        let mut buf = [0u8; 10];
        let rand2 = if typed::parse_type2_slice(obit, buffer, &mut buf, 80, "rand2")? {
            Some(buf)
        } else {
            None
        };

        // Read trailing mbit (if not previously encountered)
        obit = if obit { buffer.read_field(1, "trailing_obit")? == 1 } else { obit };
        if obit {
            return Err(PduParseErr::InvalidTrailingMbitValue);
        }

        Ok(AuthenticationUplink { ck_request_flag, rand2 })
    }

    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bit(self.ck_request_flag as u8);

        // Check if any optional field present and place o-bit
        let obit = self.rand2.is_some();
        delimiters::write_obit(buffer, obit as u8);
        if !obit {
            return Ok(());
        }

        if let Some(rand2) = self.rand2 {
            buffer.write_bit(1);
            buffer.write_from_slice(&rand2, 80);
        } else {
            buffer.write_bit(0);
        }

        // Write terminating m-bit
        delimiters::write_mbit(buffer, 0);
        Ok(())
    }
}

impl fmt::Display for AuthenticationUplink {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "AuthenticationUplink {{ rand2: {:?} }}", self.rand2,)
    }
}
