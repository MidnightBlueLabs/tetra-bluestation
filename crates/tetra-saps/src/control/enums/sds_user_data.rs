//! User defined data of an SDS message.

/// User defined data of an SDS message (clauses 14.8.49 to 14.8.52). The variant selects the
/// short data type identifier (clause 14.8.38).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SdsUserData {
    /// Type field 0, 16 bits, short_data_type_identifier == 0
    Type1(u16),
    /// Type field 1, 32 bits, short_data_type_identifier == 1
    Type2(u32),
    /// Type field 2, 64 bits, short_data_type_identifier == 2
    Type3(u64),
    /// Type field 3, variable length, short_data_type_identifier == 3
    ///
    /// Holds the length in bits (0 to 2047, clause 14.8.24) and the data.
    Type4(u16, Vec<u8>),
}

impl SdsUserData {
    /// The short data type identifier, 0 to 3 (clause 14.8.38).
    pub fn type_identifier(&self) -> u8 {
        match self {
            SdsUserData::Type1(_) => 0,
            SdsUserData::Type2(_) => 1,
            SdsUserData::Type3(_) => 2,
            SdsUserData::Type4(_, _) => 3,
        }
    }

    /// Length of the user defined data in bits.
    pub fn length_bits(&self) -> u16 {
        match self {
            SdsUserData::Type1(_) => 16,
            SdsUserData::Type2(_) => 32,
            SdsUserData::Type3(_) => 64,
            SdsUserData::Type4(len_bits, _) => *len_bits,
        }
    }

    /// The user defined data as bytes: big-endian for types 1 to 3, the stored bytes for type 4.
    pub fn to_arr(&self) -> Vec<u8> {
        match self {
            SdsUserData::Type1(value) => value.to_be_bytes().to_vec(),
            SdsUserData::Type2(value) => value.to_be_bytes().to_vec(),
            SdsUserData::Type3(value) => value.to_be_bytes().to_vec(),
            SdsUserData::Type4(_, data) => data.clone(),
        }
    }
}
