//! The coding steps of LMAC. [`errorcontrol`] chains them per logical channel.

/// Convolutional encoders and puncturing.
pub mod convenc;
/// CRC-16 ITU-T.
pub mod crc16;
/// Block and matrix interleaving.
pub mod interleaver;
/// Reed-Muller (30,14) code of the AACH.
pub mod rm3014;
/// Scrambling, and the scrambling code of a cell.
pub mod scrambler;
/// Viterbi decoder.
pub mod viterbi;

/// Encoding and decoding of the blocks of each logical channel, between type 1 and type 5 bits.
pub mod errorcontrol;
/// Coding parameters of each logical channel.
pub mod errorcontrol_params;
/// Reordering of TCH/S speech bits between codec and channel order.
pub mod tch_reorder;
