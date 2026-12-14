//! DTMF indications shared by call control and network adapters, without wire encoding.

/// Maximum number of digits in a type-prefixed TETRA DTMF indication.
pub const MAX_DTMF_DIGITS: usize = 254;
/// Edition-1 DTMF has no type prefix and permits one additional digit.
pub const MAX_LEGACY_DTMF_DIGITS: usize = 255;
/// ASCII digits in the order of the four-bit TETRA digit values.
pub const DTMF_DIGITS: &[u8; 16] = b"0123456789*#ABCD";

/// A DTMF indication. Digit lists contain ASCII, not codec or RTP event numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DtmfSignal {
    Start(Vec<u8>),
    End,
    NotSupported,
    NotSubscribed,
    /// An edition-1 list with no start/end delimiters.
    Legacy(Vec<u8>),
}

pub fn is_dtmf_digit(digit: u8) -> bool {
    DTMF_DIGITS.contains(&digit)
}

impl DtmfSignal {
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Start(digits) => valid_digits(digits, MAX_DTMF_DIGITS),
            Self::Legacy(digits) => valid_digits(digits, MAX_LEGACY_DTMF_DIGITS),
            Self::End | Self::NotSupported | Self::NotSubscribed => true,
        }
    }
}

fn valid_digits(digits: &[u8], maximum: usize) -> bool {
    (1..=maximum).contains(&digits.len()) && digits.iter().all(|&digit| is_dtmf_digit(digit))
}
