//! Networking between BlueStation nodes: the Netcom client and server, the Brew server, and
//! the WebSocket transport, authentication and configuration they share.
//!
//! Nodes talk over two protocols, both carried in binary WebSocket messages, optionally over
//! TLS:
//!
//! - **Netcom**, BlueStation's own protocol for requests, responses and telemetry between
//!   nodes. Its wire types, codec and protocol version are defined in [`tetra_netcom_wire`]
//!   and re-exported under [`protocols::netcom`]; this crate moves them over connections.
//! - **Brew**, the protocol between a base station and a Brew backend, such as TetraPack or
//!   `bluestation-network-core`. It is specified externally, in the
//!   [Brew specification](https://wiki.tetrapack.online/tetra/specifications/brew/). This
//!   crate holds its message codec and a server, and adds HTTP Basic Auth to it; see
//!   [Brew authentication](#brew-authentication).
//!
//! # Modules
//!
//! | Module | Contents |
//! | --- | --- |
//! | [`client`] | Outbound Netcom connections: `[[netcom]]` configuration, per-endpoint workers, and the [`NetcomClient`](client::runtime::NetcomClient) runtime for nodes without a radio stack. |
//! | [`ws_server`] | Netcom server: accept loop, handshake and session loop, with a [`ConnectionHandler`] per connection. |
//! | [`brew_server`] | Brew server with HTTP Basic Auth, on the same accept and session loop. |
//! | [`transports`] | The [`NetworkTransport`](transports::NetworkTransport) trait for one outbound connection, its WebSocket implementation, and a mock for tests. |
//! | [`protocols`] | Netcom types re-exported from `tetra-netcom-wire` with their stack conversions, and the Brew messages and codec. |
//! | [`auth`] | Argon2 password hashes, HTTP Basic Auth checks, and TLS configuration loading. |
//! | [`clients`] | The authorized clients file: which nodes may connect to a server, and what they may do. |
//! | [`shutdown`] | [`NetcomShutdown`](shutdown::NetcomShutdown), which closes connections cleanly before the process exits. |
//! | [`common`] | Re-export of [`NetErrorType`](common::error::NetErrorType). |
//!
//! # Clients and servers
//!
//! Configuration decides which node connects to which. Once connected, both peers of a Netcom
//! connection may send requests.
//!
//! - **Client side.** A node connects to each of its `[[netcom]]` endpoints through a
//!   [`WebSocketTransport`](transports::websocket::WebSocketTransport). One
//!   [`TransportWorker`](client::worker::TransportWorker) thread per endpoint drives the
//!   transport, and retries every 15 s while the endpoint is unreachable. The worker answers
//!   `GetCapabilities` and the telemetry subscription requests itself. It refuses requests
//!   that the peer is not authorized for or that the node does not support. Everything else
//!   goes to the worker's owner: the base station's Netcom broker in `tetra-entities`, or
//!   [`NetcomClient`](client::runtime::NetcomClient) on other nodes.
//! - **Server side.** [`ws_server`] accepts Netcom connections and [`brew_server`] Brew
//!   connections. Each connection gets its own thread and a [`ConnectionHandler`] built by the
//!   caller. The server authenticates the peer; checking what the peer may do is up to the
//!   handler. The authorized clients file ([`clients`]) lists each client's credentials and
//!   authorizations.
//!
//! In this workspace, `bluestation-control` runs a Netcom server. `bluestation-subscriber-service`
//! runs a Netcom server and a [`NetcomClient`](client::runtime::NetcomClient).
//! `bluestation-network-core` runs a Brew server and a [`NetcomClient`](client::runtime::NetcomClient).
//! Base stations are clients only.
//!
//! # Netcom connections
//!
//! 1. The client sends a WebSocket upgrade to
//!    [`NETCOM_ENDPOINT_PATH`](protocols::netcom::NETCOM_ENDPOINT_PATH) (`/netcom/`). The
//!    request carries the subprotocol
//!    [`NETCOM_SUBPROTOCOL`](protocols::netcom::NETCOM_SUBPROTOCOL) and, if credentials are
//!    configured, an `Authorization: Basic` header.
//! 2. The server checks the credentials against its [`AuthDb`] of Argon2 hashes and answers
//!    `401` if they do not match. A server without an [`AuthDb`] accepts only requests without
//!    credentials.
//! 3. The server then checks the subprotocol, which names the protocol version. A client on
//!    another version gets `400`, with the expected subprotocol in the
//!    [`X-Expected-Subprotocol`](transports::websocket::EXPECTED_SUBPROTOCOL_HEADER) header.
//!    The client reports the endpoint as
//!    [`ProtocolMismatch`](protocols::netcom::telemetry::EndpointState::ProtocolMismatch) and
//!    keeps retrying.
//! 4. During the session, the client pings every 10 s and drops the connection after 30 s
//!    without any traffic from the server. The server drops a client that sends nothing for
//!    the configured idle timeout, by default
//!    [`DEFAULT_IDLE_TIMEOUT`](ws_server::DEFAULT_IDLE_TIMEOUT) (45 s). Either side ends the
//!    connection on a frame that does not decode.
//!
//! # Brew authentication
//!
//! The Brew specification uses HTTP Digest Auth. The client first sends a plain `GET /brew/`,
//! answers the `401` Digest challenge, and receives the WebSocket path in the body of the
//! `200` response. It then upgrades on that path without credentials.
//! [`WebSocketTransport`](transports::websocket::WebSocketTransport) does this when it is
//! given `digest_auth_credentials`. A base station uses this mode with
//! `[brew] use_digest_auth = true`, which TetraPack needs.
//!
//! BlueStation adds HTTP Basic Auth, which is the base station's default
//! (`use_digest_auth = false`). The client sends the WebSocket upgrade to `/brew/` directly,
//! with subprotocol `brew` and an `Authorization: Basic` header. [`brew_server`] accepts only
//! this form, and checks the credentials against Argon2 hashes as the Netcom server does. It
//! refuses a Digest client's plain `GET` and logs a hint to switch the base station to Basic
//! Auth. Basic Auth sends the password with every connection attempt, so use TLS on networks
//! you do not trust.
//!
//! # Shutdown
//!
//! Connection threads are detached. Before the process exits, close the
//! [`NetcomShutdown`](shutdown::NetcomShutdown) handles: the one from
//! [`NetcomClient::shutdown`](client::runtime::NetcomClient::shutdown), and the one passed to
//! a server's `run_with_shutdown`. Peers then see a WebSocket close instead of a dropped
//! connection. [`close`](shutdown::NetcomShutdown::close) waits at most
//! [`CLOSE_TIMEOUT`](shutdown::CLOSE_TIMEOUT) for the threads.
//!
//! # Examples
//!
//! A Netcom server that accepts the clients of an authorized clients file and refuses all of
//! their requests:
//!
//! ```no_run
//! use std::sync::Arc;
//!
//! use tetra_netcom::clients::AuthorizedClients;
//! use tetra_netcom::common::error::NetErrorType;
//! use tetra_netcom::protocols::netcom::NetcomAuthorization;
//! use tetra_netcom::protocols::netcom::codec::NetcomMessage;
//! use tetra_netcom::protocols::netcom::response::NetcomResponse;
//! use tetra_netcom::shutdown::NetcomShutdown;
//! use tetra_netcom::ws_server::{self, ConnectionHandler, ServerCfg, SessionEnd};
//!
//! struct Refuser {
//!     peer: String,
//! }
//!
//! impl ConnectionHandler for Refuser {
//!     fn on_connected(&mut self, peer: &str, identity: Option<&str>) {
//!         println!("{peer}: connected as {identity:?}");
//!     }
//!
//!     fn on_message(&mut self, msg: NetcomMessage, out: &mut Vec<NetcomMessage>) {
//!         if let NetcomMessage::Request(req) = msg {
//!             let error = NetErrorType::InvalidCommand(format!("{:?} is not supported", req.get_type()));
//!             out.push(NetcomMessage::Response(NetcomResponse::Error { handle: req.get_handle(), error }));
//!         }
//!     }
//!
//!     fn on_disconnected(&mut self, end: &SessionEnd) {
//!         println!("{}: disconnected: {end}", self.peer);
//!     }
//! }
//!
//! let clients = AuthorizedClients::<NetcomAuthorization>::load("authorized_clients.toml").unwrap();
//! let cfg = ServerCfg {
//!     listen: "0.0.0.0:9000".to_string(),
//!     tls: tetra_netcom::load_server_tls(Some("cert.pem"), Some("key.pem")),
//!     auth: Some(Arc::new(clients.credentials())),
//!     idle_timeout: ws_server::DEFAULT_IDLE_TIMEOUT,
//! };
//! // Close a clone of `sessions` on Ctrl-C to close every session before exiting.
//! let sessions = NetcomShutdown::default();
//! ws_server::run_with_shutdown(cfg, sessions, |peer| Refuser { peer: peer.to_string() });
//! ```
//!
//! A service that connects to the `[[netcom]]` endpoints of a remote servers file, and pushes
//! a custom telemetry event to the peers that subscribed to it:
//!
//! ```no_run
//! use tetra_netcom::client::config::RemoteServers;
//! use tetra_netcom::client::runtime::NetcomClient;
//! use tetra_netcom::protocols::netcom::custom::CustomHandlers;
//! use tetra_netcom::protocols::netcom::node::NodeType;
//! use tetra_netcom::protocols::netcom::telemetry::{TelemetryEvent, TelemetryEventType};
//!
//! let servers = RemoteServers::load("remote_servers.toml").unwrap();
//! // None if the file lists no endpoints.
//! let Some(client) = NetcomClient::start_service(&servers.netcom, NodeType::SubscriberService, CustomHandlers::new())
//! else {
//!     return;
//! };
//!
//! // Only builds the event if a connected peer subscribed to custom telemetry.
//! let telemetry = Some(client.telemetry());
//! tetra_netcom::send_telemetry_if_needed!(
//!     telemetry,
//!     TelemetryEventType::Custom,
//!     TelemetryEvent::Custom { kind: "acme.status/1".to_string(), raw_data: "{}".to_string() }
//! );
//!
//! // At exit:
//! client.shutdown().close();
//! ```
//!
//! For typed custom messages, and for answering custom requests through the
//! [`CustomHandlers`](protocols::netcom::custom::CustomHandlers) passed to the client, see
//! [Custom messages](tetra_netcom_wire#custom-messages) in `tetra-netcom-wire`.

pub mod auth;
pub mod brew_server;
pub mod client;
pub mod clients;
pub mod common;
pub mod protocols;
pub mod shutdown;
pub mod transports;
pub mod ws_server;

pub use auth::{
    AuthDb, basic_auth_username, build_tls_config, check_basic_auth, hash_password, load_server_tls, validate_password_hash,
    validate_tls_paths, verify_password,
};
pub use ws_server::{ConnectionHandler, ServerCfg, run};
