//! Brew, the protocol between a base station and a Brew backend. Its messages are specified in
//! the [Brew specification](https://wiki.tetrapack.online/tetra/specifications/brew/); see
//! [Brew authentication](crate#brew-authentication) for the HTTP Basic Auth that BlueStation
//! adds.

pub mod codec;
pub mod protocol;
