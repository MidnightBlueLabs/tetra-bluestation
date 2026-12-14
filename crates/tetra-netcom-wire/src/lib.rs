//! The Netcom wire format: every type that goes over a Netcom connection, and the codec.
//!
//! The types and the codec live in `src/wire/`. `build.rs` hashes that folder and checks
//! the hash against the last entry of `wire.lock`, so any change to the wire format fails
//! the build until a new protocol version is recorded there. Peers exchange the version
//! and hash as the WebSocket subprotocol [`NETCOM_SUBPROTOCOL`] and refuse to talk to a
//! peer with a different one.
//!
//! This crate depends on nothing but bitcode and serde, so no stack type can end up on
//! the wire. `src/impls/` and the [`custom`] module hold helpers that do not affect the
//! encoding.
//!
//! # Overview
//!
//! Every WebSocket binary message carries exactly one bitcode-encoded
//! [`NetcomMessage`](codec::NetcomMessage), which is one of:
//!
//! - a [`NetcomRequest`](request::NetcomRequest), answered by exactly one
//!   [`NetcomResponse`](response::NetcomResponse) with the same `handle`. Both peers may
//!   send requests over the same connection.
//! - a [`TelemetryEvent`](telemetry::TelemetryEvent), pushed by a node to peers that
//!   subscribed to its [`TelemetryEventType`](telemetry::TelemetryEventType).
//!
//! A node checks each request against the [`NetcomAuthorization`](authorization::NetcomAuthorization)s
//! it granted the peer. [`NetcomRequest::GetCapabilities`](request::NetcomRequest::GetCapabilities)
//! tells a peer which requests and telemetry it may use. Modified stacks can add messages of
//! their own without changing the wire format; see [Custom messages](#custom-messages).
//!
//! The serde derives give every type a JSON form, which `bluestation-control` uses for its
//! dashboard and event store. That form is not part of the wire encoding, and the protocol
//! version does not cover it.
//!
//! ```
//! use tetra_netcom_wire::codec::{NetcomMessage, decode, encode};
//! use tetra_netcom_wire::request::NetcomRequest;
//!
//! let frame = encode(&NetcomMessage::Request(NetcomRequest::GetCapabilities { handle: 1 }));
//! let NetcomMessage::Request(request) = decode(&frame).unwrap() else { panic!() };
//! assert_eq!(request.get_handle(), 1);
//! ```
//!
//! # Custom messages
//!
//! A modified stack can carry messages of its own over Netcom without changing the wire
//! format, so its nodes keep the protocol version and still talk to unmodified nodes. Use
//! this for messages only your own nodes understand; a feature meant for every node belongs
//! in the wire format itself (see [Changing the wire format](#changing-the-wire-format)).
//!
//! - [`NetcomRequest::CustomRequest`](request::NetcomRequest::CustomRequest) is answered by a
//!   [`NetcomResponse::CustomResponse`](response::NetcomResponse::CustomResponse) with the
//!   same `kind`, or by an error. A receiver without a handler for the `kind` answers
//!   [`NetErrorType::InvalidArgument`](error::NetErrorType::InvalidArgument).
//! - [`TelemetryEvent::Custom`](telemetry::TelemetryEvent::Custom) is pushed to the peers
//!   subscribed to [`TelemetryEventType::Custom`](telemetry::TelemetryEventType::Custom).
//!   A subscription covers every kind, so a receiver ignores the kinds it does not know.
//!
//! **Kinds.** `kind` names the message, and `raw_data` holds its payload in an encoding you
//! choose, such as JSON. Prefix the kind with a name for your extension and include a
//! version, e.g. `"acme.page/1"`, so that extensions do not collide and an incompatible change
//! gets a new kind instead of confusing older nodes.
//!
//! **Authorization and capabilities.** A node only answers custom requests from peers it
//! granted [`NetcomAuthorization::CustomRequest`](authorization::NetcomAuthorization::CustomRequest)
//! (`"CustomRequest"` in an authorized clients file or `[[netcom]]` entry). That one
//! authorization covers every kind. A node that answers any custom request lists
//! [`NetcomRequestType::CustomRequest`](request::NetcomRequestType::CustomRequest) in its
//! capabilities; which kinds it knows, a peer only finds out by trying. Custom telemetry
//! needs the `Telemetry` authorization, like all telemetry.
//!
//! **Typed messages.** Implement [`custom::CustomMessage`] for each message type to get typed
//! constructors and decoders on the wire types. A request type and its response type share
//! one `KIND`. A node that answers on the spot registers its handlers in a
//! [`custom::CustomHandlers`]; one that answers later, such as a base station entity, takes the
//! request apart with [`NetcomRequest::decode_custom`](request::NetcomRequest::decode_custom)
//! and answers with [`NetcomResponse::custom`](response::NetcomResponse::custom).
//!
//! **Where to plug in.** In this workspace, a base station routes each custom kind to an
//! entity: pass the routes to `tetra_entities::netcom::helpers::start_netcom`, and add a match
//! arm for the request to that entity's Netcom command handling. Services built on the
//! `tetra_netcom` client runtime pass their [`custom::CustomHandlers`] as one of the request
//! handlers of `NetcomClient::start_service`, and the subscriber service also takes them for
//! its server.
//! Any node can push custom telemetry into its telemetry sink.
//!
//! The example encodes its messages as JSON with `serde_json`, which is not a dependency of
//! this crate: pick whatever encoding suits the extension.
//!
//! ```
//! use serde::{Deserialize, Serialize};
//! use tetra_netcom_wire::codec::{NetcomMessage, decode, encode};
//! use tetra_netcom_wire::custom::{CustomHandlers, CustomMessage};
//! use tetra_netcom_wire::error::NetErrorType;
//! use tetra_netcom_wire::request::NetcomRequest;
//! use tetra_netcom_wire::telemetry::TelemetryEvent;
//!
//! /// Asks a node to page a radio with a short text.
//! #[derive(Serialize, Deserialize)]
//! struct PageRequest {
//!     issi: u32,
//!     text: String,
//! }
//!
//! /// The answer to a `PageRequest`, and a telemetry event when a page was acknowledged.
//! #[derive(Debug, PartialEq, Serialize, Deserialize)]
//! struct PageResult {
//!     issi: u32,
//!     delivered: bool,
//! }
//!
//! /// Encodes a message type as JSON under the given kind.
//! macro_rules! json_message {
//!     ($ty:ty, $kind:literal) => {
//!         impl CustomMessage for $ty {
//!             const KIND: &'static str = $kind;
//!             fn to_raw(&self) -> String {
//!                 serde_json::to_string(self).expect("serializable")
//!             }
//!             fn from_raw(raw_data: &str) -> Result<Self, String> {
//!                 serde_json::from_str(raw_data).map_err(|e| e.to_string())
//!             }
//!         }
//!     };
//! }
//! // A response repeats the kind of its request.
//! json_message!(PageRequest, "acme.page/1");
//! json_message!(PageResult, "acme.page/1");
//!
//! // The receiving node registers a handler for the kind.
//! let mut handlers = CustomHandlers::new();
//! handlers.register(|req: PageRequest| {
//!     if req.text.is_empty() {
//!         return Err(NetErrorType::InvalidArgument("empty text".into()));
//!     }
//!     Ok(PageResult { issi: req.issi, delivered: true })
//! });
//!
//! // The sender wraps its request, which goes over the wire like any other.
//! let request = NetcomRequest::custom(7, &PageRequest { issi: 1001, text: "hello".into() });
//! let frame = encode(&NetcomMessage::Request(request));
//!
//! // The receiver answers it; the authorization check comes before this.
//! let NetcomMessage::Request(request) = decode(&frame).unwrap() else { panic!() };
//! let response = handlers.answer(&request).expect("a custom request");
//!
//! // The sender decodes the answer, which may also be an error from the receiver.
//! assert_eq!(response.get_handle(), 7);
//! assert_eq!(response.decode_custom::<PageResult>(), Ok(PageResult { issi: 1001, delivered: true }));
//!
//! let empty = NetcomRequest::custom(8, &PageRequest { issi: 1001, text: String::new() });
//! let refused = handlers.answer(&empty).unwrap().decode_custom::<PageResult>();
//! assert_eq!(refused, Err(NetErrorType::InvalidArgument("empty text".into())));
//!
//! // Custom telemetry works the same way, without an answer.
//! let event = TelemetryEvent::custom(&PageResult { issi: 1001, delivered: true });
//! let decoded = event.decode_custom::<PageResult>().expect("kind matches").unwrap();
//! assert!(decoded.delivered);
//! ```
//!
//! # Changing the wire format
//!
//! Peers only talk to the exact same protocol version, so every node in a network has to be
//! upgraded together; a node that finds a peer on another version reports it as
//! [`EndpointState::ProtocolMismatch`](telemetry::EndpointState::ProtocolMismatch) and keeps
//! retrying.
//!
//! **What counts as a change.** The hash covers the Rust tokens of every file in
//! `src/wire/`, together with the file paths. Comments, doc comments, formatting and the
//! order of `use` imports are ignored. Everything else counts, including renaming or
//! reordering fields and variants, adding a variant, changing a type, and adding, moving or
//! renaming a file. Bitcode encodes fields and variants by position, so reordering or
//! inserting one silently changes what the bytes on the wire mean. `#[cfg]` and `#[cfg_attr]`
//! are rejected, and only `.rs` files may live in `src/wire/`.
//!
//! **What does not count.** Methods, trait impls such as `Debug`, and other helpers belong
//! in `src/impls/`, which is not hashed. Put new helpers there so they don't need a new
//! protocol version.
//!
//! **Steps.**
//!
//! 1. Change the types in `src/wire/`.
//! 2. Build the crate with `cargo build -p tetra-netcom-wire`. The build fails and prints the
//!    line to append to `wire.lock`, with the next version and the new hash.
//! 3. Append that line to `wire.lock`. Never edit or remove earlier lines, and never reuse a
//!    version: versions must increase, even when a format returns to an earlier hash.
//! 4. Regenerate the golden samples with `NETCOM_GOLDEN_UPDATE=1 cargo test -p tetra-netcom-wire`
//!    and review the diff of `tests/golden.txt`. For a new message or variant, first add a
//!    sample to `samples()` in `tests/golden.rs`.
//! 5. Commit the type change, `wire.lock` and `tests/golden.txt` together.
//!
//! **Bitcode upgrades.** The hash does not cover how bitcode encodes the types. If
//! `tests/golden.rs` fails after a bitcode upgrade, without any change to `src/wire/`, the
//! bytes on the wire changed. Append a new version with the unchanged hash to `wire.lock`,
//! then regenerate the golden samples as above.

pub mod custom;
mod impls;
mod wire;

pub use wire::*;

/// Protocol version recorded for the current wire format in `wire.lock`, e.g. "0.6"
pub const NETCOM_WIRE_VERSION: &str = env!("NETCOM_WIRE_VERSION");

/// SHA-256 over the wire format definition in `src/wire/`, in hex
pub const NETCOM_WIRE_HASH: &str = env!("NETCOM_WIRE_HASH");

/// WebSocket subprotocol naming the wire format: `bluestation-netcom-v<version>-<hash prefix>`
pub const NETCOM_SUBPROTOCOL: &str = env!("NETCOM_SUBPROTOCOL");
