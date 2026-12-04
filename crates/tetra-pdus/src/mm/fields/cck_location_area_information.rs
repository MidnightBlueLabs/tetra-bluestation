use core::fmt;
use tetra_core::BitBuffer;
use tetra_core::PduParseErr;

/// Clause A.8.9 CCK Location area information
#[derive(Debug, Clone)]
pub struct CckLocationAreaInformation {
    /// 2 bit, 00 = all location areas, 01 = LA list, 10 = bitmask + selector, 11 = LA range
    pub field_type: u8,
    /// To be implemented
    pub location_area_list: Option<u64>,
    /// 14 bit, optional
    pub location_area_bitmask: Option<u16>,
    /// 14 bit, optional
    pub location_area_selector: Option<u16>,
    /// 28 bit, optional
    pub location_area_range: Option<u32>,
}

impl CckLocationAreaInformation {
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let field_type = buffer.read_field(2, "field_type")? as u8;

        let location_area_list = if field_type == 1 {
            Some(buffer.read_field(999, "location_area_list")? as u64)
        } else {
            None
        };

        let (location_area_bitmask, location_area_selector) = if field_type == 2 {
            (
                Some(buffer.read_field(14, "location_area_bitmask")? as u16),
                Some(buffer.read_field(14, "location_area_selector")? as u16),
            )
        } else {
            (None, None)
        };

        let location_area_range = if field_type == 3 {
            Some(buffer.read_field(28, "location_area_range")? as u32)
        } else {
            None
        };

        let s = CckLocationAreaInformation {
            field_type,
            location_area_list,
            location_area_bitmask,
            location_area_selector,
            location_area_range,
        };

        Ok(s)
    }

    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        // Compute field type and also do sanity check
        let field_type = match (
            self.location_area_list,
            self.location_area_bitmask,
            self.location_area_selector,
            self.location_area_range,
        ) {
            (None, None, None, None) => 0,
            (Some(_), _, _, _) => 1,
            (_, Some(_), Some(_), _) => 2,
            (_, _, _, Some(_)) => 3,
            (_, _, _, _) => {
                panic!("incompatible combination of optional fields")
            }
        };

        buffer.write_bits(field_type as u64, 2);
        if let Some(v) = self.location_area_list {
            buffer.write_bits(v as u64, 999);
        }
        if let Some(v) = self.location_area_bitmask {
            buffer.write_bits(v as u64, 14);
        }
        if let Some(v) = self.location_area_selector {
            buffer.write_bits(v as u64, 14);
        }
        if let Some(v) = self.location_area_range {
            buffer.write_bits(v as u64, 28);
        }
        Ok(())
    }
}

impl fmt::Display for CckLocationAreaInformation {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "CckLocationAreaInformation {{ field_type: {:?} location_area_list: {:?} location_area_bitmask: {:?} location_area_selector: {:?} location_area_range: {:?} }}",
            self.field_type, self.location_area_list, self.location_area_bitmask, self.location_area_selector, self.location_area_range,
        )
    }
}
