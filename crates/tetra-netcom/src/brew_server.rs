//! Server side of the Brew connection, for base stations whose Brew client uses HTTP Basic
//! Auth (`[brew] use_digest_auth = false`, the default): the client upgrades `/brew/` to
//! WebSocket with subprotocol `brew` and an `Authorization: Basic` header, checked against an
//! [`AuthDb`] of Argon2 hashes, as on the Netcom endpoints. The Brew specification uses Digest
//! Auth instead, which this server does not support; see
//! [Brew authentication](crate#brew-authentication).
//!
//! After that, binary Brew messages flow through the shared session loop, delivered to a
//! [`ConnectionHandler<BrewFrame>`] as undecoded bytes.

use std::io::{Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::protocols::brew::protocol::{BREW_ENDPOINT_PATH, BREW_SUBPROTOCOL, DTMF_SIGNALLING_HEADER};
use tracing::{debug, warn};
use tungstenite::error::ProtocolError;
use tungstenite::handshake::HandshakeError;
use tungstenite::handshake::server::{ErrorResponse, Request, Response};

use crate::auth::{AuthDb, basic_auth_username};
use crate::shutdown::NetcomShutdown;
use crate::ws_server::{ConnectionHandler, SessionEnd, accept_loop, negotiate_subprotocol, session_loop, unauthorized};

/// Short read timeout: outbound traffic for a connection is produced by other connections'
/// threads and only flushed between reads, so this bounds the added relay latency.
const READ_TIMEOUT: Duration = Duration::from_millis(10);
/// Time a peer gets to complete the WebSocket handshake.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
/// Realm of the Basic Auth challenge sent with a `401` response.
const BASIC_REALM: &str = "bluestation-brew";

/// One raw binary Brew message.
#[derive(Clone, PartialEq, Eq)]
pub struct BrewFrame(pub Vec<u8>);

impl std::fmt::Debug for BrewFrame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0.as_slice() {
            [class, kind, ..] => write!(f, "BrewFrame(0x{:02x}/{}, {} bytes)", class, kind, self.0.len()),
            _ => write!(f, "BrewFrame({} bytes)", self.0.len()),
        }
    }
}

pub struct BrewServerCfg {
    pub listen: String,
    pub tls: Option<Arc<rustls::ServerConfig>>,
    /// Credentials (username → Argon2 PHC hash) a base station must present.
    pub auth: Arc<AuthDb>,
    /// Drop a peer that sends nothing for this long. Brew clients ping every 10 s.
    pub idle_timeout: Duration,
    /// The handler supports transparent DTMF; offers are sent only to explicitly opting-in clients.
    pub dtmf_signalling: bool,
}

/// Listen on `cfg.listen` and serve every accepted Brew connection on its own thread.
/// The handler learns the authenticated username through [`ConnectionHandler::on_connected`].
/// Blocks forever.
pub fn run<F, H>(cfg: BrewServerCfg, make_handler: F)
where
    F: Fn(&str) -> H + Send + Sync + 'static,
    H: ConnectionHandler<BrewFrame> + 'static,
{
    run_with_shutdown(cfg, NetcomShutdown::default(), make_handler);
}

/// As [`run`]; closing `shutdown` closes every session and stops accepting new ones.
pub fn run_with_shutdown<F, H>(cfg: BrewServerCfg, shutdown: NetcomShutdown, make_handler: F)
where
    F: Fn(&str) -> H + Send + Sync + 'static,
    H: ConnectionHandler<BrewFrame> + 'static,
{
    let auth = cfg.auth;
    let idle_timeout = cfg.idle_timeout;
    let dtmf_signalling = cfg.dtmf_signalling;
    let sessions = shutdown.clone();
    accept_loop(
        &cfg.listen,
        cfg.tls,
        READ_TIMEOUT,
        "Brew server (Basic Auth)",
        shutdown,
        move |stream, peer| {
            let mut handler = make_handler(peer);
            if let Some(end) = serve(stream, peer, &auth, idle_timeout, dtmf_signalling, &sessions, &mut handler) {
                handler.on_disconnected(&end);
            }
        },
    );
}

fn serve<S: Read + Write>(
    stream: S,
    peer: &str,
    auth: &AuthDb,
    idle_timeout: Duration,
    dtmf_signalling: bool,
    shutdown: &NetcomShutdown,
    handler: &mut dyn ConnectionHandler<BrewFrame>,
) -> Option<SessionEnd> {
    let mut identity = None;
    let mut offer_dtmf = false;
    let callback = |req: &Request, mut response: Response| -> Result<Response, ErrorResponse> {
        if req.uri().path() != BREW_ENDPOINT_PATH {
            warn!("[{}] Brew: WebSocket upgrade on unknown path '{}'", peer, req.uri().path());
            return Err(ErrorResponse::new(Some("404 Not Found".to_string())));
        }
        let Some(username) = basic_auth_username(req, auth) else {
            warn!("[{}] Brew: rejected: invalid, unknown or missing Basic Auth credentials", peer);
            return Err(unauthorized(BASIC_REALM));
        };
        negotiate_subprotocol(req, &mut response, BREW_SUBPROTOCOL, peer, Some(&username))?;
        offer_dtmf = dtmf_signalling && req.headers().get(DTMF_SIGNALLING_HEADER).is_some_and(|value| value == "1");
        identity = Some(username);
        Ok(response)
    };

    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    let mut result = tungstenite::accept_hdr(stream, callback);
    let mut ws = loop {
        match result {
            Ok(ws) => break ws,
            Err(HandshakeError::Interrupted(mid)) if Instant::now() < deadline => result = mid.handshake(),
            Err(HandshakeError::Interrupted(_)) => {
                warn!("[{}] Brew: WebSocket handshake timed out", peer);
                return None;
            }
            Err(HandshakeError::Failure(tungstenite::Error::Protocol(
                ProtocolError::MissingConnectionUpgradeHeader | ProtocolError::MissingUpgradeWebSocketHeader,
            ))) => {
                // A Digest Auth client starts with a plain HTTP request.
                warn!(
                    "[{}] Brew: plain HTTP request instead of a WebSocket upgrade; base stations must use \
                     HTTP Basic Auth (`use_digest_auth = false` in their [brew] section)",
                    peer
                );
                return None;
            }
            Err(HandshakeError::Failure(tungstenite::Error::Protocol(ProtocolError::HandshakeIncomplete))) => {
                debug!("[{}] Brew: connection closed before a WebSocket upgrade", peer);
                return None;
            }
            Err(HandshakeError::Failure(e)) => {
                warn!("[{}] Brew: WebSocket handshake failed: {}", peer, e);
                return None;
            }
        }
    };
    let identity = identity.expect("callback accepted the upgrade");
    if offer_dtmf {
        let offer = crate::protocols::brew::codec::build_dtmf_capability();
        if let Err(error) = ws.send(tungstenite::Message::Binary(offer.into())) {
            warn!("[{peer}] Brew: failed to offer DTMF signalling: {error}");
            return None;
        }
    }

    debug!("[{}] Brew: WebSocket connected as '{}'", peer, identity);
    handler.on_connected(peer, Some(&identity));
    Some(session_loop(
        &mut ws,
        peer,
        handler,
        |frame: &BrewFrame| frame.0.clone(),
        |data| Ok(BrewFrame(data.to_vec())),
        idle_timeout,
        shutdown,
    ))
}
