//! DTMF information element, TS 100 392-2 clauses 14.8.19 to 14.8.19b.

use tetra_core::{BitBuffer, pdu_parse_error::PduParseErr, typed_pdu_fields::Type3FieldGeneric};

use crate::cmce::enums::type3_elem_id::CmceType3ElemId;

use tetra_core::dtmf::DTMF_DIGITS as DIGITS;
pub use tetra_core::dtmf::{DtmfSignal as Dtmf, MAX_DTMF_DIGITS, MAX_LEGACY_DTMF_DIGITS, is_dtmf_digit};

/// Air-interface encoding of a transport-independent DTMF indication.
pub trait DtmfField: Sized {
    fn from_field(field: &Type3FieldGeneric) -> Result<Self, PduParseErr>;
    fn to_field(&self) -> Result<Type3FieldGeneric, PduParseErr>;
}

impl DtmfField for Dtmf {
    fn from_field(field: &Type3FieldGeneric) -> Result<Self, PduParseErr> {
        if field.field_id != CmceType3ElemId::Dtmf.into_raw() {
            return Err(PduParseErr::InvalidElemId { found: field.field_id });
        }
        let legacy = field.len % 4 == 0;
        let maximum = if legacy { MAX_LEGACY_DTMF_DIGITS } else { MAX_DTMF_DIGITS };
        let prefix = if legacy { 0 } else { 3 };
        if field.len == 0 || field.len > prefix + 4 * maximum {
            return Err(PduParseErr::InvalidValue {
                field: "DTMF length",
                value: field.len as u64,
            });
        }
        if field.raw.len() < field.len.div_ceil(8) {
            return Err(PduParseErr::BufferEnded { field: Some("DTMF") });
        }
        let mut bits = BitBuffer::from_bytes(&field.raw);
        bits.set_raw_end(field.len);
        if !legacy && field.len % 4 != 3 {
            return Err(PduParseErr::InvalidValue {
                field: "DTMF length",
                value: field.len as u64,
            });
        }
        let kind = if legacy { 0 } else { bits.read_field(3, "DTMF type")? };
        if kind != 0 {
            if field.len != 3 {
                return Err(PduParseErr::InconsistentLength {
                    expected: 3,
                    found: field.len,
                });
            }
            return match kind {
                1 => Ok(Self::End),
                2 => Ok(Self::NotSupported),
                3 => Ok(Self::NotSubscribed),
                _ => Err(PduParseErr::InvalidValue {
                    field: "DTMF type",
                    value: kind,
                }),
            };
        }
        let count = bits.get_len_remaining() / 4;
        if !(1..=maximum).contains(&count) {
            return Err(PduParseErr::InvalidValue {
                field: "DTMF digit count",
                value: count as u64,
            });
        }
        let digits = (0..count)
            .map(|_| bits.read_field(4, "DTMF digit").map(|digit| DIGITS[digit as usize]))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(if legacy { Self::Legacy(digits) } else { Self::Start(digits) })
    }

    fn to_field(&self) -> Result<Type3FieldGeneric, PduParseErr> {
        let mut bits = BitBuffer::new_autoexpand(32);
        let digits = match self {
            Self::Start(digits) => {
                bits.write_bits(0, 3);
                Some(digits)
            }
            Self::Legacy(digits) => Some(digits),
            Self::End => {
                bits.write_bits(1, 3);
                None
            }
            Self::NotSupported => {
                bits.write_bits(2, 3);
                None
            }
            Self::NotSubscribed => {
                bits.write_bits(3, 3);
                None
            }
        };
        if let Some(digits) = digits {
            let maximum = if matches!(self, Self::Legacy(_)) {
                MAX_LEGACY_DTMF_DIGITS
            } else {
                MAX_DTMF_DIGITS
            };
            if !(1..=maximum).contains(&digits.len()) {
                return Err(PduParseErr::InvalidValue {
                    field: "DTMF digit count",
                    value: digits.len() as u64,
                });
            }
            for &digit in digits {
                let value = DIGITS
                    .iter()
                    .position(|&candidate| candidate == digit)
                    .ok_or(PduParseErr::InvalidValue {
                        field: "DTMF digit",
                        value: u64::from(digit),
                    })?;
                bits.write_bits(value as u64, 4);
            }
        }
        let len = bits.get_len_written();
        bits.seek(0);
        let data = bits.read_field(len.min(64), "DTMF")?;
        let mut raw = bits.into_bytes();
        raw.truncate(len.div_ceil(8));
        Ok(Type3FieldGeneric {
            field_id: CmceType3ElemId::Dtmf.into_raw(),
            len,
            data,
            raw,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_standard_types_and_digit_alphabet() {
        for (dtmf, len, data) in [
            (Dtmf::Start(b"1".to_vec()), 7, 1),
            (Dtmf::Start(b"#".to_vec()), 7, 11),
            (Dtmf::End, 3, 1),
            (Dtmf::NotSupported, 3, 2),
            (Dtmf::NotSubscribed, 3, 3),
        ] {
            let field = dtmf.to_field().unwrap();
            assert_eq!((field.len, field.data), (len, data));
            assert_eq!(Dtmf::from_field(&field), Ok(dtmf));
        }
        for dtmf in [Dtmf::Start(DIGITS.to_vec()), Dtmf::Legacy(DIGITS.to_vec())] {
            assert_eq!(Dtmf::from_field(&dtmf.to_field().unwrap()), Ok(dtmf));
        }
    }

    #[test]
    fn preserves_long_digit_lists_without_integer_truncation() {
        for count in [17, 32, MAX_DTMF_DIGITS] {
            let digits: Vec<_> = DIGITS.iter().copied().cycle().take(count).collect();
            for dtmf in [Dtmf::Start(digits.clone()), Dtmf::Legacy(digits)] {
                assert_eq!(Dtmf::from_field(&dtmf.to_field().unwrap()), Ok(dtmf));
            }
            let legacy = Dtmf::Legacy(vec![b'5'; MAX_LEGACY_DTMF_DIGITS]);
            let field = legacy.to_field().unwrap();
            assert_eq!(field.len, 1020);
            assert_eq!(Dtmf::from_field(&field), Ok(legacy));
            assert!(Dtmf::Legacy(vec![b'5'; MAX_LEGACY_DTMF_DIGITS + 1]).to_field().is_err());
            assert!(Dtmf::Start(vec![b'5'; MAX_LEGACY_DTMF_DIGITS]).to_field().is_err());
        }
    }

    #[test]
    fn rejects_invalid_lengths_reserved_types_and_digits() {
        for (len, byte) in [(0, 0), (1, 0), (2, 0), (3, 0), (5, 0), (6, 0), (7, 0x20), (3, 0x80)] {
            let field = Type3FieldGeneric {
                field_id: CmceType3ElemId::Dtmf.into_raw(),
                len,
                data: 0,
                raw: vec![byte],
            };
            assert!(Dtmf::from_field(&field).is_err(), "len={len}, byte={byte}");
        }
        for digits in [vec![], vec![b'X'], vec![b'1'; MAX_DTMF_DIGITS + 1]] {
            assert!(Dtmf::Start(digits).to_field().is_err());
        }
        let mut field = Dtmf::Start(b"12".to_vec()).to_field().unwrap();
        field.raw.pop();
        assert!(Dtmf::from_field(&field).is_err());
    }
}
