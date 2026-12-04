//! Netcom server: accept loop and per-connection WebSocket session.
//!
//! Generic over what the endpoint does with the traffic: the caller supplies a
//! factory that builds one [`ConnectionHandler`] per accepted connection. The
//! session loop owns the TLS wrap, the handshake (Basic Auth + subprotocol
//! negotiation), framing and codec, and calls the handler for everything else.
//!
//! The accept loop and session loop are shared with the Brew endpoint
//! ([`crate::brew_server`]), which differs only in handshake and codec.

use std::fmt::Debug;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::client::format_duration;
use crate::protocols::netcom::NETCOM_SUBPROTOCOL;
use crate::protocols::netcom::codec::{ControlCodecBitcode, NetcomMessage};
use crate::shutdown::NetcomShutdown;
use crate::transports::websocket::{EXPECTED_SUBPROTOCOL_HEADER, ReadError, read_error};
use tracing::{debug, error, info, warn};
use tungstenite::Message;
use tungstenite::handshake::server::{ErrorResponse, Request, Response};

use crate::auth::{AuthDb, basic_auth_username, check_basic_auth};

/// How long a blocking read waits before the loop gets a chance to flush
/// handler-generated outbound messages.
const READ_TIMEOUT: Duration = Duration::from_millis(100);

/// Netcom clients ping every 10 s; a peer silent for this long is dead (e.g. a half-open
/// connection after a power loss or a dropped NAT entry, which TCP alone never reports).
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(45);

pub struct ServerCfg {
    pub listen: String,
    pub tls: Option<Arc<rustls::ServerConfig>>,
    pub auth: Option<Arc<AuthDb>>,
    /// Drop a peer that sends nothing, not even a ping, for this long.
    pub idle_timeout: Duration,
}

/// Why a session ended, handed to [`ConnectionHandler::on_disconnected`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEnd {
    /// The peer closed the connection
    ClosedByPeer,
    /// The handler asked to close the session
    ClosedByHandler,
    /// The peer sent nothing, not even a ping, for this long
    IdleTimeout(Duration),
    /// The server is shutting down
    ShuttingDown,
    /// A frame that does not decode, on a connection that agreed on the protocol version
    Undecodable(String),
    /// The connection failed
    Failed(String),
}

impl SessionEnd {
    /// The session ended because something went wrong, rather than on either side's request
    pub fn is_failure(&self) -> bool {
        matches!(
            self,
            SessionEnd::IdleTimeout(_) | SessionEnd::Undecodable(_) | SessionEnd::Failed(_)
        )
    }
}

impl std::fmt::Display for SessionEnd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionEnd::ClosedByPeer => f.write_str("closed by the peer"),
            SessionEnd::ClosedByHandler => f.write_str("closed by this server"),
            SessionEnd::IdleTimeout(t) => write!(f, "no traffic for {}", format_duration(*t)),
            SessionEnd::ShuttingDown => f.write_str("this server is shutting down"),
            SessionEnd::Undecodable(e) => write!(f, "undecodable frame: {e}"),
            SessionEnd::Failed(e) => f.write_str(e),
        }
    }
}

/// Endpoint-specific behaviour for one client connection.
///
/// Outbound messages are pushed into the `out` buffer rather than returned, so
/// a handler can emit zero, one or many without allocating. `M` is the decoded
/// message type of the endpoint protocol; Netcom endpoints use the default.
pub trait ConnectionHandler<M = NetcomMessage>: Send {
    /// The WebSocket session is up, with the username the peer authenticated with, if the
    /// server checks credentials. Called once, after a successful handshake.
    fn on_connected(&mut self, _peer: &str, _identity: Option<&str>) {}

    /// Handle one decoded message from the peer.
    fn on_message(&mut self, msg: M, out: &mut Vec<M>);

    /// Called once per loop iteration, so handlers that generate traffic of
    /// their own (rather than only replying) get a chance to send it.
    fn poll(&mut self, _out: &mut Vec<M>) {}

    /// Checked once per loop iteration, after queued messages are flushed. Returning `true`
    /// closes the session, e.g. when the handler refuses the peer or was superseded.
    fn should_close(&mut self) -> bool {
        false
    }

    /// The session ended, for the given reason; called once after [`Self::on_connected`].
    /// Handlers report sessions themselves, as they know who the peer is; the server only
    /// reports refused handshakes.
    fn on_disconnected(&mut self, _end: &SessionEnd) {}
}

/// Byte stream of an accepted connection, plain TCP or TLS.
pub(crate) trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

/// Listen on `cfg.listen` and serve every accepted connection on its own
/// thread. Blocks forever.
pub fn run<F, H>(cfg: ServerCfg, make_handler: F)
where
    F: Fn(&str) -> H + Send + Sync + 'static,
    H: ConnectionHandler + 'static,
{
    run_with_shutdown(cfg, NetcomShutdown::default(), make_handler);
}

/// As [`run`]; closing `shutdown` closes every session and stops accepting new ones.
pub fn run_with_shutdown<F, H>(cfg: ServerCfg, shutdown: NetcomShutdown, make_handler: F)
where
    F: Fn(&str) -> H + Send + Sync + 'static,
    H: ConnectionHandler + 'static,
{
    let banner = format!(
        "netcom server{}",
        if cfg.auth.is_some() {
            " (Basic Auth)"
        } else {
            " (no authentication)"
        }
    );
    let auth = cfg.auth;
    let idle_timeout = cfg.idle_timeout;
    let sessions = shutdown.clone();
    accept_loop(&cfg.listen, cfg.tls, READ_TIMEOUT, &banner, shutdown, move |stream, peer| {
        let mut handler = make_handler(peer);
        if let Some(end) = serve(stream, peer, auth.as_deref(), idle_timeout, &sessions, &mut handler) {
            handler.on_disconnected(&end);
        }
    });
}

/// Bind `listen` and hand every accepted connection, TLS-wrapped if configured,
/// to `serve` on its own thread. Blocks forever.
pub(crate) fn accept_loop<F>(
    listen: &str,
    tls: Option<Arc<rustls::ServerConfig>>,
    read_timeout: Duration,
    banner: &str,
    shutdown: NetcomShutdown,
    serve: F,
) where
    F: Fn(Box<dyn Stream>, &str) + Send + Sync + 'static,
{
    let listener = TcpListener::bind(listen).unwrap_or_else(|e| {
        error!("Failed to bind to {}: {}", listen, e);
        std::process::exit(1);
    });

    info!("{} listening on {}{}", banner, listen, if tls.is_some() { " (TLS)" } else { "" });

    let serve = Arc::new(serve);

    for stream in listener.incoming() {
        let tcp = match stream {
            Ok(tcp) => tcp,
            Err(e) => {
                error!("Accept failed: {}", e);
                continue;
            }
        };

        if shutdown.is_requested() {
            continue;
        }
        let peer = tcp.peer_addr().map(|a| a.to_string()).unwrap_or_else(|_| "unknown".into());
        let tls_cfg = tls.clone();
        let serve = serve.clone();

        let _ = tcp.set_read_timeout(Some(read_timeout));
        let _ = tcp.set_nodelay(true);

        shutdown.add_worker(std::thread::spawn(move || {
            let stream: Box<dyn Stream> = match tls_cfg {
                Some(tls_cfg) => match rustls::ServerConnection::new(tls_cfg) {
                    Ok(conn) => Box::new(rustls::StreamOwned::new(conn, tcp)),
                    Err(e) => {
                        error!("[{}] TLS session init failed: {}", peer, e);
                        return;
                    }
                },
                None => Box::new(tcp),
            };
            serve(stream, &peer);
        }));
    }
}

fn serve<S: Read + Write>(
    stream: S,
    peer: &str,
    auth_db: Option<&AuthDb>,
    idle_timeout: Duration,
    shutdown: &NetcomShutdown,
    handler: &mut dyn ConnectionHandler,
) -> Option<SessionEnd> {
    let mut identity = None;
    let callback = |req: &Request, mut response: Response| -> Result<Response, ErrorResponse> {
        let authenticated = match auth_db {
            Some(db) => basic_auth_username(req, db).map(Some),
            None => check_basic_auth(req, None).then_some(None),
        };
        let Some(username) = authenticated else {
            warn!("[{}] rejected: invalid, unknown or missing Basic Auth credentials", peer);
            return Err(unauthorized("bluestation-control"));
        };
        negotiate_subprotocol(req, &mut response, NETCOM_SUBPROTOCOL, peer, username.as_deref())?;
        identity = username;
        Ok(response)
    };

    let mut ws = match tungstenite::accept_hdr(stream, callback) {
        Ok(ws) => ws,
        Err(e) => {
            warn!("[{}] WebSocket handshake failed: {}", peer, e);
            return None;
        }
    };

    let codec = ControlCodecBitcode;
    debug!("[{}] WebSocket connected", peer);
    handler.on_connected(peer, identity.as_deref());
    Some(session_loop(
        &mut ws,
        peer,
        handler,
        |msg| codec.encode(msg),
        |data| codec.decode(data).map_err(|e| e.to_string()),
        idle_timeout,
        shutdown,
    ))
}

/// `401 Unauthorized` upgrade response with a Basic Auth challenge for `realm`.
pub(crate) fn unauthorized(realm: &str) -> ErrorResponse {
    let mut err = ErrorResponse::new(Some("401 Unauthorized".to_string()));
    *err.status_mut() = tungstenite::http::StatusCode::UNAUTHORIZED;
    err.headers_mut()
        .insert("WWW-Authenticate", format!("Basic realm=\"{}\"", realm).parse().unwrap());
    err
}

/// Accept the connection only with exactly `subprotocol`. Runs after authentication, so the
/// rejection may tell the peer which subprotocol to use.
pub(crate) fn negotiate_subprotocol(
    req: &Request,
    response: &mut Response,
    subprotocol: &str,
    peer: &str,
    username: Option<&str>,
) -> Result<(), ErrorResponse> {
    let proto = req
        .headers()
        .get("Sec-WebSocket-Protocol")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    if proto.split(',').map(|s| s.trim()).any(|s| s == subprotocol) {
        response
            .headers_mut()
            .insert("Sec-WebSocket-Protocol", subprotocol.parse().unwrap());
        Ok(())
    } else {
        warn!(
            "[{}] rejected {}: speaks subprotocol '{}', expected '{}'",
            peer,
            username.unwrap_or("anonymous peer"),
            proto,
            subprotocol
        );
        let mut err = ErrorResponse::new(Some(format!("unsupported subprotocol; expected {}", subprotocol)));
        *err.status_mut() = tungstenite::http::StatusCode::BAD_REQUEST;
        err.headers_mut().insert(EXPECTED_SUBPROTOCOL_HEADER, subprotocol.parse().unwrap());
        Err(err)
    }
}

/// Run an established WebSocket session until the peer leaves or the link dies, and tell why.
/// A peer that sends nothing (not even a ping) for `idle_timeout` is dropped.
pub(crate) fn session_loop<S, M, E, D>(
    ws: &mut tungstenite::WebSocket<S>,
    peer: &str,
    handler: &mut dyn ConnectionHandler<M>,
    encode: E,
    decode: D,
    idle_timeout: Duration,
    shutdown: &NetcomShutdown,
) -> SessionEnd
where
    S: Read + Write,
    M: Debug,
    E: Fn(&M) -> Vec<u8>,
    D: Fn(&[u8]) -> Result<M, String>,
{
    let mut out = Vec::new();
    let mut last_rx = Instant::now();
    let close = |ws: &mut tungstenite::WebSocket<S>, end: SessionEnd| {
        let _ = ws.close(None);
        let _ = ws.flush();
        end
    };
    loop {
        handler.poll(&mut out);
        if let Err(end) = flush(ws, &encode, &mut out, peer) {
            return end;
        }
        if handler.should_close() {
            return close(ws, SessionEnd::ClosedByHandler);
        }
        if shutdown.is_requested() {
            return close(ws, SessionEnd::ShuttingDown);
        }

        if last_rx.elapsed() >= idle_timeout {
            return close(ws, SessionEnd::IdleTimeout(idle_timeout));
        }

        let read = ws.read();
        if read.is_ok() {
            last_rx = Instant::now();
        }
        match read {
            Ok(Message::Binary(data)) => match decode(&data) {
                Ok(msg) => {
                    handler.on_message(msg, &mut out);
                    if let Err(end) = flush(ws, &encode, &mut out, peer) {
                        return end;
                    }
                }
                // Both ends agreed on the protocol version, so this is a bug: end the session.
                Err(e) => return close(ws, SessionEnd::Undecodable(format!("{} bytes: {e}", data.len()))),
            },
            Ok(Message::Text(text)) => {
                warn!("[{}] ignoring text message ({} bytes), expected binary", peer, text.len());
            }
            Ok(Message::Ping(_)) => {
                if let Err(e) = ws.flush() {
                    return SessionEnd::Failed(format!("pong failed: {e}"));
                }
            }
            Ok(Message::Close(_)) => return SessionEnd::ClosedByPeer,
            Ok(Message::Pong(_)) | Ok(_) => {}
            Err(e) => match read_error(e) {
                ReadError::Idle => {}
                ReadError::Closed => return SessionEnd::ClosedByPeer,
                ReadError::Lost(reason) => return SessionEnd::Failed(reason),
            },
        }
    }
}

/// Send and clear everything the handler queued. Fails if the connection is dead and the
/// session should end.
fn flush<S: Read + Write, M: Debug>(
    ws: &mut tungstenite::WebSocket<S>,
    encode: &impl Fn(&M) -> Vec<u8>,
    out: &mut Vec<M>,
    peer: &str,
) -> Result<(), SessionEnd> {
    for msg in out.drain(..) {
        debug!("[{}] sending {:?}", peer, msg);
        let payload = encode(&msg);
        if let Err(e) = ws.send(Message::Binary(payload.into())) {
            return Err(SessionEnd::Failed(format!("send failed: {e}")));
        }
    }
    Ok(())
}
