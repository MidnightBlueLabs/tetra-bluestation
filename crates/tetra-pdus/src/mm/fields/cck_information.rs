use core::fmt;
use tetra_core::BitBuffer;
use tetra_core::PduParseErr;

use crate::mm::fields::cck_location_area_information::CckLocationAreaInformation;

/// Clause A.8.8 CCK information
#[derive(Debug, Clone)]
pub struct CckInformation {
    /// 16 bit
    pub cck_id: u16,

    /// 120 bit, sealed currently-used SCK
    pub current_scck: Option<[u8; 15]>,

    pub cck_location_area_information: CckLocationAreaInformation,

    /// 120 bit, sealed future SCK
    pub future_scck: Option<[u8; 15]>,
}

impl CckInformation {
    pub fn from_bitbuf(buffer: &mut BitBuffer) -> Result<Self, PduParseErr> {
        let cck_id = buffer.read_field(16, "cck_id")? as u16;
        let only_has_future = buffer.read_field(1, "keytype_flag")? != 0;

        let mut scck1 = [0u8; 15];
        buffer
            .read_bits_into_slice(&mut scck1, 120)
            .ok_or(PduParseErr::BufferEnded { field: Some("scck1") })?;

        let cck_location_area_information = CckLocationAreaInformation::from_bitbuf(buffer)?;

        let has_future = buffer.read_field(1, "future_key_flag")? != 0;

        let scck2 = if has_future {
            let mut scck2 = [0u8; 15];
            buffer
                .read_bits_into_slice(&mut scck2, 120)
                .ok_or(PduParseErr::BufferEnded { field: Some("scck2") })?;
            Some(scck2)
        } else {
            None
        };

        let (current_scck, future_scck) = if only_has_future {
            // Only future
            (None, Some(scck1))
        } else {
            // Current and possibly future
            (Some(scck1), scck2)
        };

        let s = CckInformation {
            cck_id,
            // keytype_flag: only_has_future,
            current_scck,
            cck_location_area_information,
            // future_key_flag: has_future,
            future_scck,
        };

        Ok(s)
    }

    pub fn to_bitbuf(&self, buffer: &mut BitBuffer) -> Result<(), PduParseErr> {
        buffer.write_bits(self.cck_id as u64, 16);

        if self.current_scck.is_none() && self.future_scck.is_some() {
            // Only a future SCK is sent
            buffer.write_bit(1);
            buffer.write_from_slice(self.future_scck.unwrap().as_ref(), 120);
        } else {
            // Either only current or current and future SCK are sent
            buffer.write_bit(0);
            buffer.write_from_slice(self.current_scck.unwrap().as_ref(), 120);
        }

        self.cck_location_area_information.to_bitbuf(buffer)?;

        if self.current_scck.is_some() && self.future_scck.is_some() {
            // Current and future SCK are sent
            buffer.write_bit(1);
            buffer.write_from_slice(self.future_scck.unwrap().as_ref(), 120);
        } else {
            // Only a current SCK was sent
            buffer.write_bit(0);
        }

        Ok(())
    }
}

impl fmt::Display for CckInformation {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "CckInformation {{ cck_id: {:?} current_scck: {:?} cck_location_area_information: {:?} future_scck: {:?} }}",
            self.cck_id, self.current_scck, self.cck_location_area_information, self.future_scck,
        )
    }
}
