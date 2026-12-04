use core::fmt;

use tetra_core::{BitBuffer, PduParseErr};

/// Part 7 Claause A.7.3 Security downlink - This type 3 element shall be appended to D-LOCATION UPDATE ACCEPT to inform the MS about the result of an authentication procedure which has been combined with registration, and/or to request that an MS supplies its TEI and/or version numbering and/or other information related to the MS. This element may also supply the MS with one or more sealed CCKs or CCKXs (class 3 operation), and may supply the MS with one or more sealed SCKs or SCKXs  (class 2 operation).
#[derive(Debug, Clone)]
pub struct SecurityDownlink {
    /// 1 bit, Only valid if part of authentication exchange
    pub result1: bool,
    /// 1 bit
    pub tei_request_flag: bool,
    /// 1 bit
    pub model_number_information_request_flag: bool,
    /// 1 bit
    pub hw_sw_version_request_flag: bool,
    /// 1 bit
    pub ai_algorithm_information_request_flag: bool,
    /// 1 bit
    pub additional_security: bool,
    /// 1 bit, optional
    pub ck_provision_flag: Option<bool>,
    /// 4 bit, optional
    pub ksg_number: Option<u8>,
    /// 1 bit, optional
    pub sck_provision_flag: Option<bool>,
    /// 1 bit, optional, Identifies if encrypted with group or individual encryption session key. 0: individually generated session key KSO or SOX for MS. 1: generated using Group Session Key for OTAR known to group of MSs
    pub session_key: Option<u8>,
    /// 80 bit, optional
    pub random_seed_for_otar: Option<u64>,
    /// 16 bit, optional
    pub gsko_vn: Option<u16>,
    /// 5 bit, optional
    pub sck1_n: Option<u8>,
    /// 16 bit, optional
    pub sck1_vn: Option<u16>,
    /// 120 bit, optional
    pub ssck1: Option<u64>,
    /// 224 bit, optional
    pub ssckx1: Option<u64>,
    /// 1 bit, optional
    pub future_key_flag_for_sck: Option<bool>,
    /// 5 bit, optional
    pub sck2_n: Option<u8>,
    /// 16 bit, optional
    pub sck2_vn: Option<u16>,
    /// 120 bit, optional
    pub ssck2: Option<u64>,
    /// 224 bit, optional
    pub ssckx2: Option<u64>,
    /// 1 bit, optional
    pub cck_provision_flag: Option<bool>,
    /// 16 bit, optional
    pub cck_id: Option<u16>,
    /// 1 bit, optional
    pub key_type_flag: Option<bool>,
    /// 120 bit, optional
    pub scck1: Option<u64>,
    /// 224 bit, optional
    pub scckx1: Option<u64>,
    /// To be implemented
    pub cck_location_area_information: Option<u64>,
    /// 1 bit, optional
    pub future_key_flag_for_cck: Option<bool>,
    /// 120 bit, optional
    pub scck2: Option<u64>,
    /// 224 bit, optional
    pub scckx2: Option<u64>,
    /// 1 bit, optional
    pub identity_encryption: Option<bool>,
    /// 1 bit, optional
    pub reserved: Option<bool>,
}

impl SecurityDownlink {
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let result1 = buffer.read_field(1, "result1")? != 0;
        let tei_request_flag = buffer.read_field(1, "tei_request_flag")? != 0;
        let model_number_information_request_flag = buffer.read_field(1, "model_number_information_request_flag")? != 0;
        let hw_sw_version_request_flag = buffer.read_field(1, "hw_sw_version_request_flag")? != 0;
        let ai_algorithm_information_request_flag = buffer.read_field(1, "ai_algorithm_information_request_flag")? != 0;

        let additional_security = buffer.read_field(1, "additional_security")? != 0;

        // Bare-bones without optional elements. We'll parse these next
        let mut s = SecurityDownlink {
            result1,
            tei_request_flag,
            model_number_information_request_flag,
            hw_sw_version_request_flag,
            ai_algorithm_information_request_flag,
            additional_security,
            ck_provision_flag: None,
            ksg_number: None,
            sck_provision_flag: None,
            session_key: None,
            random_seed_for_otar: None,
            gsko_vn: None,
            sck1_n: None,
            sck1_vn: None,
            ssck1: None,
            ssckx1: None,
            future_key_flag_for_sck: None,
            sck2_n: None,
            sck2_vn: None,
            ssck2: None,
            ssckx2: None,
            cck_provision_flag: None,
            cck_id: None,
            key_type_flag: None,
            scck1: None,
            scckx1: None,
            cck_location_area_information: None,
            future_key_flag_for_cck: None,
            scck2: None,
            scckx2: None,
            identity_encryption: None,
            reserved: None,
        };

        if additional_security {
            let ck_provision_flag = buffer.read_field(1, "ck_provision_flag")? != 0;
            s.ck_provision_flag = Some(ck_provision_flag);

            if ck_provision_flag {
                let ksg_number = buffer.read_field(4, "ksg_number")? as u8;
                s.ksg_number = Some(ksg_number);
                let sck_provision_flag = buffer.read_field(1, "sck_provision_flag")? != 0;
                s.sck_provision_flag = Some(sck_provision_flag);

                if sck_provision_flag {
                    let session_key = buffer.read_field(1, "session_key")? as u8;
                    s.session_key = Some(session_key);
                    if session_key == 0 {
                        // Individual
                        s.random_seed_for_otar = Some(buffer.read_field(80, "random_seed_for_otar")? as u64);
                    } else {
                        // session_key == 1
                        s.gsko_vn = Some(buffer.read_field(16, "gsko_vn")? as u16);
                    };

                    s.sck1_n = Some(buffer.read_field(5, "sck1_n")? as u8);
                    s.sck1_vn = Some(buffer.read_field(16, "sck1_vn")? as u16);
                    if ksg_number <= 3 {
                        // Algorithm set A
                        s.ssck1 = Some(buffer.read_field(120, "ssck1")? as u64);
                    } else if ksg_number >= 4 && ksg_number <= 6 {
                        // Algorithm set B
                        s.ssckx1 = Some(buffer.read_field(224, "ssckx1")? as u64);
                    } else {
                        return Err(PduParseErr::InvalidValue {
                            field: "ksg_number",
                            value: ksg_number as u64,
                        });
                    };

                    let future_key_flag_for_sck = buffer.read_field(1, "future_key_flag_for_sck")? != 0;
                    s.future_key_flag_for_sck = Some(future_key_flag_for_sck);
                    if future_key_flag_for_sck {
                        s.sck2_n = Some(buffer.read_field(5, "sck2_n")? as u8);
                        s.sck2_vn = Some(buffer.read_field(16, "sck2_vn")? as u16);
                        let (ssck2, ssckx2) = if ksg_number <= 3 {
                            // Algorithm set A
                            (Some(buffer.read_field(120, "ssck2")? as u64), None)
                        } else if ksg_number >= 4 && ksg_number <= 6 {
                            // Algorithm set B
                            (None, Some(buffer.read_field(224, "ssckx2")? as u64))
                        } else {
                            return Err(PduParseErr::InvalidValue {
                                field: "ksg_number",
                                value: ksg_number as u64,
                            });
                        };
                        s.ssck2 = ssck2;
                        s.ssckx2 = ssckx2;
                    }
                }

                let cck_provision_flag = buffer.read_field(1, "cck_provision_flag")? != 0;
                s.cck_provision_flag = Some(cck_provision_flag);
                if cck_provision_flag {
                    s.cck_id = Some(buffer.read_field(16, "cck_id")? as u16);

                    // 0: current, 1: future
                    s.key_type_flag = Some(buffer.read_field(1, "key_type_flag")? != 0);
                    let (scck1, scckx1) = if ksg_number <= 3 {
                        // Algorithm set A
                        (Some(buffer.read_field(120, "scck1")? as u64), None)
                    } else if ksg_number >= 4 && ksg_number <= 6 {
                        // Algorithm set B
                        (None, Some(buffer.read_field(224, "scckx1")? as u64))
                    } else {
                        return Err(PduParseErr::InvalidValue {
                            field: "ksg_number",
                            value: ksg_number as u64,
                        });
                    };
                    s.scck1 = scck1;
                    s.scckx1 = scckx1;

                    s.cck_location_area_information = Some(buffer.read_field(999, "cck_location_area_information")? as u64);

                    let future_key_flag_for_cck = buffer.read_field(1, "future_key_flag_for_cck")? != 0;
                    s.future_key_flag_for_cck = Some(future_key_flag_for_cck);
                    if future_key_flag_for_cck {
                        let (scck2, scckx2) = if ksg_number <= 3 {
                            // Algorithm set A
                            (Some(buffer.read_field(120, "scck2")? as u64), None)
                        } else if ksg_number >= 4 && ksg_number <= 6 {
                            // Algorithm set B
                            (None, Some(buffer.read_field(224, "scckx2")? as u64))
                        } else {
                            return Err(PduParseErr::InvalidValue {
                                field: "ksg_number",
                                value: ksg_number as u64,
                            });
                        };
                        s.scck2 = scck2;
                        s.scckx2 = scckx2;
                    };
                }
            }

            s.identity_encryption = Some(buffer.read_field(1, "identity_encryption")? != 0);
            s.reserved = Some(buffer.read_field(1, "reserved")? != 0);
        }

        Ok(s)
    }

    pub fn to_bitbuf(&self, buf: &mut BitBuffer) {
        buf.write_bits(self.result1 as u8 as u64, 1);
        buf.write_bits(self.tei_request_flag as u8 as u64, 1);
        buf.write_bits(self.model_number_information_request_flag as u8 as u64, 1);
        buf.write_bits(self.hw_sw_version_request_flag as u8 as u64, 1);
        buf.write_bits(self.ai_algorithm_information_request_flag as u8 as u64, 1);
        buf.write_bits(self.additional_security as u8 as u64, 1);
        // TODO REVIEW: conditional write of ck_provision_flag
        if let Some(v) = self.ck_provision_flag {
            buf.write_bits(v as u64, 1);
        }
        // TODO REVIEW: conditional write of ksg_number
        if let Some(v) = self.ksg_number {
            buf.write_bits(v as u64, 4);
        }
        // TODO REVIEW: conditional write of sck_provision_flag
        if let Some(v) = self.sck_provision_flag {
            buf.write_bits(v as u64, 1);
        }
        // TODO REVIEW: conditional write of session_key
        if let Some(v) = self.session_key {
            buf.write_bits(v as u64, 1);
        }
        // TODO REVIEW: conditional write of random_seed_for_otar
        if let Some(v) = self.random_seed_for_otar {
            buf.write_bits(v as u64, 80);
        }
        // TODO REVIEW: conditional write of gsko_vn
        if let Some(v) = self.gsko_vn {
            buf.write_bits(v as u64, 16);
        }
        // TODO REVIEW: conditional write of sck1_n
        if let Some(v) = self.sck1_n {
            buf.write_bits(v as u64, 5);
        }
        // TODO REVIEW: conditional write of sck1_vn
        if let Some(v) = self.sck1_vn {
            buf.write_bits(v as u64, 16);
        }
        // TODO REVIEW: conditional write of ssck1
        if let Some(v) = self.ssck1 {
            buf.write_bits(v as u64, 120);
        }
        // TODO REVIEW: conditional write of ssckx1
        if let Some(v) = self.ssckx1 {
            buf.write_bits(v as u64, 224);
        }
        // TODO REVIEW: conditional write of future_key_flag_for_sck
        if let Some(v) = self.future_key_flag_for_sck {
            buf.write_bits(v as u64, 1);
        }
        // TODO REVIEW: conditional write of sck2_n
        if let Some(v) = self.sck2_n {
            buf.write_bits(v as u64, 5);
        }
        // TODO REVIEW: conditional write of sck2_vn
        if let Some(v) = self.sck2_vn {
            buf.write_bits(v as u64, 16);
        }
        // TODO REVIEW: conditional write of ssck2
        if let Some(v) = self.ssck2 {
            buf.write_bits(v as u64, 120);
        }
        // TODO REVIEW: conditional write of ssckx2
        if let Some(v) = self.ssckx2 {
            buf.write_bits(v as u64, 224);
        }
        // TODO REVIEW: conditional write of cck_provision_flag
        if let Some(v) = self.cck_provision_flag {
            buf.write_bits(v as u64, 1);
        }
        // TODO REVIEW: conditional write of cck_id
        if let Some(v) = self.cck_id {
            buf.write_bits(v as u64, 16);
        }
        // TODO REVIEW: conditional write of key_type_flag
        if let Some(v) = self.key_type_flag {
            buf.write_bits(v as u64, 1);
        }
        // TODO REVIEW: conditional write of scck1
        if let Some(v) = self.scck1 {
            buf.write_bits(v as u64, 120);
        }
        // TODO REVIEW: conditional write of scckx1
        if let Some(v) = self.scckx1 {
            buf.write_bits(v as u64, 224);
        }
        // TODO REVIEW: conditional write of cck_location_area_information
        if let Some(v) = self.cck_location_area_information {
            buf.write_bits(v as u64, 999);
        }
        // TODO REVIEW: conditional write of future_key_flag_for_cck
        if let Some(v) = self.future_key_flag_for_cck {
            buf.write_bits(v as u64, 1);
        }
        // TODO REVIEW: conditional write of scck2
        if let Some(v) = self.scck2 {
            buf.write_bits(v as u64, 120);
        }
        // TODO REVIEW: conditional write of scckx2
        if let Some(v) = self.scckx2 {
            buf.write_bits(v as u64, 224);
        }
        // TODO REVIEW: conditional write of identity_encryption
        if let Some(v) = self.identity_encryption {
            buf.write_bits(v as u64, 1);
        }
        // TODO REVIEW: conditional write of reserved
        if let Some(v) = self.reserved {
            buf.write_bits(v as u64, 1);
        }
    }
}

impl fmt::Display for SecurityDownlink {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "SecurityDownlink {{ result1: {:?} tei_request_flag: {:?} model_number_information_request_flag: {:?} hw_sw_version_request_flag: {:?} ai_algorithm_information_request_flag: {:?} additional_security: {:?} ck_provision_flag: {:?} ksg_number: {:?} sck_provision_flag: {:?} session_key: {:?} random_seed_for_otar: {:?} gsko_vn: {:?} sck1_n: {:?} sck1_vn: {:?} ssck1: {:?} ssckx1: {:?} future_key_flag_for_sck: {:?} sck2_n: {:?} sck2_vn: {:?} ssck2: {:?} ssckx2: {:?} cck_provision_flag: {:?} cck_id: {:?} key_type_flag: {:?} scck1: {:?} scckx1: {:?} cck_location_area_information: {:?} future_key_flag_for_cck: {:?} scck2: {:?} scckx2: {:?} identity_encryption: {:?} reserved: {:?} }}",
            self.result1,
            self.tei_request_flag,
            self.model_number_information_request_flag,
            self.hw_sw_version_request_flag,
            self.ai_algorithm_information_request_flag,
            self.additional_security,
            self.ck_provision_flag,
            self.ksg_number,
            self.sck_provision_flag,
            self.session_key,
            self.random_seed_for_otar,
            self.gsko_vn,
            self.sck1_n,
            self.sck1_vn,
            self.ssck1,
            self.ssckx1,
            self.future_key_flag_for_sck,
            self.sck2_n,
            self.sck2_vn,
            self.ssck2,
            self.ssckx2,
            self.cck_provision_flag,
            self.cck_id,
            self.key_type_flag,
            self.scck1,
            self.scckx1,
            self.cck_location_area_information,
            self.future_key_flag_for_cck,
            self.scck2,
            self.scckx2,
            self.identity_encryption,
            self.reserved,
        )
    }
}
