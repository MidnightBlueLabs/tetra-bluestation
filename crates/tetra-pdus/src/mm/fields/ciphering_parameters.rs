use core::fmt;
use tetra_core::BitBuffer;
use tetra_core::PduParseErr;

/// Clause A.8.12 Ciphering parameters
#[derive(Debug, Clone)]
pub struct CipheringParameters {
    /// 4 bit
    pub ksg_number: u8,
    // 1 0 = class 2, 1 = class 3
    // pub is_class3: bool,
    /// 5 bit, optional, provided if class2
    pub sck_number: Option<u8>,
    /// 1 bit, optional, provided if class3. Always 0 on downlink
    pub tm_sck_otar: Option<bool>,
    /// 1 bit, optional, provided if class3. Always 0 on downlink
    pub dm_sck_otar: Option<bool>,
    /// 1 bit, optional, provided if class3. Always 0 on downlink
    pub gck_otar: Option<bool>,
    /// 1 bit, optional, provided if class3. Always 0 on downlink
    pub security_information_protocol_support: Option<bool>,
    /// 1 bit, optional, provided if class3. See standards document.
    pub sck_otar_for_setb: Option<bool>,
}

impl CipheringParameters {
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let ksg_number = buffer.read_field(4, "ksg_number")? as u8;

        let is_class3 = buffer.read_field(1, "security_class")? != 0;

        // Class 2: read the SCK number
        let sck_number = if !is_class3 {
            Some(buffer.read_field(5, "sck_number")? as u8)
        } else {
            None
        };

        // Class 3: read a set of capability bits
        let (tm_sck_otar, dm_sck_otar, gck_otar, security_information_protocol_support, sck_otar_for_setb) = if is_class3 {
            (
                Some(buffer.read_field(1, "tm_sck_otar")? != 0),
                Some(buffer.read_field(1, "dm_sck_otar")? != 0),
                Some(buffer.read_field(1, "gck_otar")? != 0),
                Some(buffer.read_field(1, "security_information_protocol_support")? != 0),
                Some(buffer.read_field(1, "sck_otar_for_setb")? != 0),
            )
        } else {
            (None, None, None, None, None)
        };

        let s = CipheringParameters {
            ksg_number,
            // is_class3,
            sck_number,
            tm_sck_otar,
            dm_sck_otar,
            gck_otar,
            security_information_protocol_support,
            sck_otar_for_setb,
        };

        Ok(s)
    }

    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(self.ksg_number as u64, 4);

        let is_class3 = !self.sck_number.is_some();

        if !is_class3 {
            // Class 2
            if self.sck_number.is_none()
                || self.tm_sck_otar.is_some()
                || self.dm_sck_otar.is_some()
                || self.gck_otar.is_some()
                || self.security_information_protocol_support.is_some()
                || self.sck_otar_for_setb.is_some()
            {
                return Err(PduParseErr::Inconsistency {
                    field: "subfield",
                    reason: "class2 mandatory/forbidden field",
                });
            }
        } else {
            // Class 3
            if self.sck_number.is_some()
                || self.tm_sck_otar.is_none()
                || self.dm_sck_otar.is_none()
                || self.gck_otar.is_none()
                || self.security_information_protocol_support.is_none()
                || self.sck_otar_for_setb.is_none()
            {
                return Err(PduParseErr::Inconsistency {
                    field: "subfield",
                    reason: "class3 mandatory/forbidden field",
                });
            }
        }

        buffer.write_bits(is_class3 as u64, 1);
        if let Some(v) = self.sck_number {
            buffer.write_bits(v as u64, 5);
        }
        if let Some(v) = self.tm_sck_otar {
            buffer.write_bits(v as u64, 1);
        }
        if let Some(v) = self.dm_sck_otar {
            buffer.write_bits(v as u64, 1);
        }
        if let Some(v) = self.gck_otar {
            buffer.write_bits(v as u64, 1);
        }
        if let Some(v) = self.security_information_protocol_support {
            buffer.write_bits(v as u64, 1);
        }
        if let Some(v) = self.sck_otar_for_setb {
            buffer.write_bits(v as u64, 1);
        }
        Ok(())
    }
}

impl fmt::Display for CipheringParameters {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "CipheringParameters {{ ksg_number: {:?} sck_number: {:?} tm_sck_otar: {:?} dm_sck_otar: {:?} gck_otar: {:?} security_information_protocol_support: {:?} sck_otar_for_setb: {:?} }}",
            self.ksg_number,
            self.sck_number,
            self.tm_sck_otar,
            self.dm_sck_otar,
            self.gck_otar,
            self.security_information_protocol_support,
            self.sck_otar_for_setb,
        )
    }
}
