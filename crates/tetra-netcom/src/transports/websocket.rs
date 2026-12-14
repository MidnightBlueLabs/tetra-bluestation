//! WebSocket transport with TLS, HTTP Basic or Digest Auth, and heartbeat management.
//!
//! Implements the [`NetworkTransport`] trait over WebSocket (RFC 6455), with optional TLS.
//! The transport authenticates in one of two ways, set in [`WebSocketTransportConfig`]:
//!
//! - Basic Auth: an `Authorization: Basic` header on the WebSocket upgrade to `endpoint_path`.
//!   Used by Netcom, and by Brew unless the base station uses Digest Auth.
//! - Digest Auth: a plain HTTP `GET` of `endpoint_path` first, answering a `401` Digest
//!   challenge; the body of the `200` response is the path to upgrade on. Used by Brew with
//!   TetraPack, see [Brew authentication](crate#brew-authentication).
//!
//! Heartbeat ping/pong and timeout detection are managed internally by the transport,
//! transparent to the caller. Connections use the first resolved IPv4 address.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;

use tetra_core::secret::SecretString;
use tungstenite::{Connector, Message, WebSocket, stream::MaybeTlsStream};

use super::{NetworkError, NetworkTransport};

const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const DEFAULT_READ_TIMEOUT: Duration = Duration::from_secs(10);

// ─── Configuration ────────────────────────────────────────────────

/// Configuration for the WebSocket transport
#[derive(Clone)]
pub struct WebSocketTransportConfig {
    /// Server hostname or IP
    pub host: String,
    /// Server port
    pub port: u16,
    /// Use TLS (wss://)
    pub use_tls: bool,
    /// Optional decoded custom root certificates for TLS server validation.
    /// Can be present only when use_tls is true.
    /// When `Some`, these replace the system certificate store — useful for
    /// self-signed certificates. When `None`, the system store is used.
    pub custom_root_certs: Option<Vec<rustls::pki_types::CertificateDer<'static>>>,
    /// Optional credentials (username, password) for HTTP Basic Auth.
    /// When `Some`, an `Authorization: Basic` header is added to the WebSocket
    /// upgrade request. Used for telemetry authentication.
    pub basic_auth_credentials: Option<(String, SecretString)>,
    /// Optional credentials (username, password) for HTTP Digest Auth.
    /// When `Some`, the transport performs HTTP auth discovery before upgrading
    /// to WebSocket. When `None`, it connects directly to `endpoint_path`.
    pub digest_auth_credentials: Option<(String, SecretString)>,

    /// HTTP path used for initial authentication request (e.g. "/brew/")
    pub endpoint_path: String,
    /// WebSocket subprotocol to negotiate (optional, e.g. "brew")
    pub subprotocol: Option<String>,
    /// User-Agent header value
    pub user_agent: String,
    /// Extra HTTP headers sent on auth-discovery GETs and the WebSocket upgrade
    /// (e.g. Brew's `X-Brew-Version` / `X-Brew-Mode`).
    pub extra_headers: Vec<(String, String)>,
    /// Interval between heartbeat pings
    pub heartbeat_interval: Duration,
    /// Timeout for heartbeat (disconnect if no activity within this duration)
    pub heartbeat_timeout: Duration,
}

// ─── TLS and stream helpers ───────────────────────────────────────

/// A stream that is either plain TCP or TLS-wrapped TCP (used for authentication requests)
enum AuthStream {
    Plain(TcpStream),
    Tls(rustls::StreamOwned<rustls::ClientConnection, TcpStream>),
}

impl Read for AuthStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            AuthStream::Plain(s) => s.read(buf),
            AuthStream::Tls(s) => s.read(buf),
        }
    }
}

impl Write for AuthStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            AuthStream::Plain(s) => s.write(buf),
            AuthStream::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            AuthStream::Plain(s) => s.flush(),
            AuthStream::Tls(s) => s.flush(),
        }
    }
}

/// Response header in which a server that refuses the requested WebSocket subprotocol names the
/// one it expects. Only sent to authenticated clients.
pub const EXPECTED_SUBPROTOCOL_HEADER: &str = "X-Expected-Subprotocol";

/// What a failed read from an established WebSocket means; shared with the servers.
pub(crate) enum ReadError {
    /// Nothing arrived within the read timeout
    Idle,
    /// The close handshake completed
    Closed,
    /// The connection is gone, for this reason
    Lost(String),
}

pub(crate) fn read_error(e: tungstenite::Error) -> ReadError {
    use std::io::ErrorKind::*;
    use tungstenite::error::ProtocolError;
    match e {
        tungstenite::Error::Io(e) if matches!(e.kind(), WouldBlock | TimedOut) => ReadError::Idle,
        tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed => ReadError::Closed,
        // A TCP reset, or a TLS session ended without `close_notify`: e.g. the peer's process
        // was killed.
        tungstenite::Error::Protocol(ProtocolError::ResetWithoutClosingHandshake) => {
            ReadError::Lost("connection dropped without a close".to_string())
        }
        tungstenite::Error::Io(e) if matches!(e.kind(), UnexpectedEof | ConnectionReset | ConnectionAborted | BrokenPipe) => {
            ReadError::Lost("connection dropped without a close".to_string())
        }
        e => ReadError::Lost(format!("read error: {e}")),
    }
}

/// Classify a failed WebSocket handshake, telling a refused subprotocol from other failures.
fn handshake_error(e: tungstenite::Error) -> NetworkError {
    use tungstenite::error::ProtocolError;
    match e {
        tungstenite::Error::Http(response) => match response.headers().get(EXPECTED_SUBPROTOCOL_HEADER) {
            Some(expected) => NetworkError::SubprotocolMismatch {
                remote: Some(String::from_utf8_lossy(expected.as_bytes()).into_owned()),
            },
            None => NetworkError::ConnectionFailed(format!("WebSocket connect failed: HTTP {}", response.status())),
        },
        tungstenite::Error::Protocol(ProtocolError::SecWebSocketSubProtocolError(_)) => NetworkError::SubprotocolMismatch { remote: None },
        e => NetworkError::ConnectionFailed(format!("WebSocket connect failed: {}", e)),
    }
}

/// Build a rustls ClientConfig.
///
/// When `custom_root_certs` is `Some`, the provided decoded certificates are
/// used as root trust anchors (replacing the system store). Otherwise the
/// platform's native certificate store is loaded.
fn build_tls_config(
    custom_root_certs: &Option<Vec<rustls::pki_types::CertificateDer<'static>>>,
) -> Result<Arc<rustls::ClientConfig>, String> {
    let mut root_store = rustls::RootCertStore::empty();
    match custom_root_certs {
        Some(certs) => {
            for cert in certs {
                root_store.add(cert.clone()).map_err(|e| format!("add custom cert: {}", e))?;
            }
        }
        None => {
            let cert_result = rustls_native_certs::load_native_certs();
            for error in &cert_result.errors {
                tracing::warn!("Failed to load a native cert: {}", error);
            }
            for cert in cert_result.certs {
                let _ = root_store.add(cert);
            }
        }
    }
    let config = rustls::ClientConfig::builder()
        .with_root_certificates(root_store)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// Resolve `host:port` to its first IPv4 address and connect to it.
fn connect_tcp(host: &str, port: u16) -> Result<TcpStream, String> {
    let addr = format!("{}:{}", host, port);
    let socket_addr = addr
        .to_socket_addrs()
        .map_err(|e| format!("DNS resolve failed for '{}': {}", addr, e))?
        .find(|addr| addr.is_ipv4())
        .ok_or_else(|| format!("no IPv4 addresses found for '{}'", addr))?;
    TcpStream::connect_timeout(&socket_addr, DEFAULT_CONNECT_TIMEOUT).map_err(|e| format!("TCP connect failed: {}", e))
}

/// Connect a TCP stream, optionally wrapping with TLS (used for HTTP auth requests)
fn connect_auth_stream(
    host: &str,
    port: u16,
    use_tls: bool,
    custom_root_certs: &Option<Vec<rustls::pki_types::CertificateDer<'static>>>,
) -> Result<AuthStream, String> {
    let tcp = connect_tcp(host, port)?;
    tcp.set_read_timeout(Some(DEFAULT_READ_TIMEOUT))
        .map_err(|e| format!("set read timeout: {}", e))?;

    if use_tls {
        let tls_config = build_tls_config(custom_root_certs)?;
        let server_name: rustls::pki_types::ServerName<'static> = host
            .to_string()
            .try_into()
            .map_err(|e| format!("invalid server name '{}': {}", host, e))?;
        let tls_conn = rustls::ClientConnection::new(tls_config, server_name).map_err(|e| format!("TLS init failed: {}", e))?;
        let tls_stream = rustls::StreamOwned::new(tls_conn, tcp);
        Ok(AuthStream::Tls(tls_stream))
    } else {
        Ok(AuthStream::Plain(tcp))
    }
}

/// Read a complete HTTP response from the stream.
fn read_http_response(stream: &mut AuthStream) -> Result<String, NetworkError> {
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];

    loop {
        // A single read() may return a partial reply when TCP/TLS splits the
        // response across packets. Parse what we have: once the headers are
        // complete, read exactly Content-Length body bytes before returning.
        let mut headers = [httparse::EMPTY_HEADER; 32];
        let mut resp = httparse::Response::new(&mut headers);
        match resp.parse(&buf) {
            Ok(httparse::Status::Complete(body_offset)) => {
                let content_length = resp
                    .headers
                    .iter()
                    .find(|h| h.name.eq_ignore_ascii_case("content-length"))
                    .and_then(|h| std::str::from_utf8(h.value).ok())
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                if buf.len() >= body_offset.saturating_add(content_length) {
                    return Ok(String::from_utf8_lossy(&buf).to_string());
                }
            }
            Ok(httparse::Status::Partial) => {}
            Err(e) => return Err(NetworkError::ConnectionFailed(format!("malformed HTTP response: {}", e))),
        }

        let n = stream
            .read(&mut chunk)
            .map_err(|e| NetworkError::ConnectionFailed(format!("HTTP read failed: {}", e)))?;
        if n == 0 {
            return Err(NetworkError::ConnectionFailed(
                "connection closed before full HTTP response".to_string(),
            ));
        }
        buf.extend_from_slice(&chunk[..n]);

        // Bound memory on a misbehaving server.
        if buf.len() > 64 * 1024 {
            return Err(NetworkError::ConnectionFailed("HTTP response too large".to_string()));
        }
    }
}

/// Render extra headers as `Name: Value\r\n` lines (empty string if none).
fn format_extra_headers(headers: &[(String, String)]) -> String {
    headers.iter().map(|(k, v)| format!("{}: {}\r\n", k, v)).collect()
}

// ─── HTTP Digest Auth helpers ─────────────────────────────────────

/// Compute MD5 hex digest of a string
fn md5_hex(input: &str) -> String {
    let digest = md5::compute(input.as_bytes());
    format!("{:x}", digest)
}

/// Parse a "Digest realm=..., nonce=..., ..." challenge into key-value pairs
fn parse_digest_challenge(header: &str) -> HashMap<String, String> {
    let mut params = HashMap::new();
    let s = header.strip_prefix("Digest ").unwrap_or(header);
    for part in s.split(',') {
        let part = part.trim();
        if let Some(eq) = part.find('=') {
            let key = part[..eq].trim().to_lowercase();
            let val = part[eq + 1..].trim().trim_matches('"').to_string();
            params.insert(key, val);
        }
    }
    params
}

/// Build an Authorization header for HTTP Digest Auth
fn build_digest_response(
    username: &str,
    password: &str,
    realm: &str,
    nonce: &str,
    qop: &str,
    uri: &str,
    method: &str,
    opaque: Option<&str>,
) -> String {
    let ha1 = md5_hex(&format!("{}:{}:{}", username, realm, password));
    let ha2 = md5_hex(&format!("{}:{}", method, uri));

    let nc = "00000001";
    let cnonce = format!(
        "{:08x}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .subsec_nanos()
    );

    let response_hash = if qop.contains("auth") {
        md5_hex(&format!("{}:{}:{}:{}:{}:{}", ha1, nonce, nc, cnonce, "auth", ha2))
    } else {
        md5_hex(&format!("{}:{}:{}", ha1, nonce, ha2))
    };

    let mut auth = format!(
        "Digest username=\"{}\", realm=\"{}\", nonce=\"{}\", uri=\"{}\", response=\"{}\"",
        username, realm, nonce, uri, response_hash
    );
    if qop.contains("auth") {
        auth.push_str(&format!(", qop=auth, nc={}, cnonce=\"{}\"", nc, cnonce));
    }
    if let Some(opaque_val) = opaque {
        auth.push_str(&format!(", opaque=\"{}\"", opaque_val));
    }
    auth
}

// ─── WebSocket Transport ──────────────────────────────────────────

pub struct WebSocketTransport {
    config: WebSocketTransportConfig,
    ws: Option<WebSocket<MaybeTlsStream<TcpStream>>>,
    last_activity_at: Instant,
    last_ping_at: Instant,
    /// Why the connection was lost, see [`NetworkTransport::take_disconnect_reason`]
    disconnect_reason: Option<String>,
}

impl WebSocketTransport {
    pub fn new(config: WebSocketTransportConfig) -> Self {
        let now = Instant::now();
        Self {
            config,
            ws: None,
            last_activity_at: now,
            last_ping_at: now,
            disconnect_reason: None,
        }
    }

    /// Drop the connection the transport found broken, keeping the reason for its owner.
    fn lose_connection(&mut self, reason: String) {
        tracing::debug!("WebSocketTransport {}: connection lost: {}", self.get_endpoint_str(), reason);
        self.ws = None;
        self.disconnect_reason = Some(reason);
    }

    /// Perform HTTP GET with optional Digest Auth to discover the WebSocket endpoint path
    fn authenticate(&self) -> Result<String, NetworkError> {
        let host = &self.config.host;
        let port = self.config.port;
        let endpoint_path = &self.config.endpoint_path;

        // ── First request (unauthenticated) ──
        let mut stream =
            connect_auth_stream(host, port, self.config.use_tls, &self.config.custom_root_certs).map_err(NetworkError::ConnectionFailed)?;

        let request = format!(
            "GET {} HTTP/1.1\r\n\
             Host: {}\r\n\
             User-Agent: {}\r\n\
             {}\
             \r\n",
            endpoint_path,
            host,
            self.config.user_agent,
            format_extra_headers(&self.config.extra_headers)
        );
        stream
            .write_all(request.as_bytes())
            .map_err(|e| NetworkError::ConnectionFailed(format!("HTTP write failed: {}", e)))?;

        let response = read_http_response(&mut stream)?;
        tracing::debug!("WebSocketTransport: HTTP response:\n{}", response.trim());

        let lines: Vec<&str> = response.split("\r\n").collect();
        if lines.is_empty() {
            return Err(NetworkError::ConnectionFailed("malformed HTTP response".to_string()));
        }

        let status_line = lines[0];

        // ── Handle 200 OK ──
        if status_line.contains("200") {
            return self.extract_endpoint(&response);
        }

        // ── Handle 401 Unauthorized → Digest Auth ──
        if status_line.contains("401") {
            tracing::debug!("WebSocketTransport: server requires Digest Auth (401)");

            let www_auth = lines
                .iter()
                .find(|l| l.to_lowercase().starts_with("www-authenticate"))
                .ok_or_else(|| NetworkError::ConnectionFailed("401 but no WWW-Authenticate header".to_string()))?;

            let challenge = www_auth
                .split_once(':')
                .map(|(_, value)| value)
                .ok_or_else(|| NetworkError::ConnectionFailed("malformed WWW-Authenticate".to_string()))?
                .trim();

            if !challenge.to_lowercase().starts_with("digest") {
                return Err(NetworkError::ConnectionFailed(format!("unsupported auth scheme: {}", challenge)));
            }

            let (username, password) = match &self.config.digest_auth_credentials {
                Some((u, p)) => (u.as_str(), p.as_ref()),
                None => {
                    return Err(NetworkError::ConnectionFailed(
                        "server requires auth but no credentials configured".to_string(),
                    ));
                }
            };

            let params = parse_digest_challenge(challenge);
            let realm = params.get("realm").map(|s| s.as_str()).unwrap_or("");
            let nonce = params.get("nonce").map(|s| s.as_str()).unwrap_or("");
            let qop = params.get("qop").map(|s| s.as_str()).unwrap_or("");
            let opaque = params.get("opaque").map(|s| s.as_str());

            tracing::debug!("WebSocketTransport: digest realm={} qop={}", realm, qop);

            let auth_header = build_digest_response(username, password, realm, nonce, qop, endpoint_path, "GET", opaque);

            // ── Second request (authenticated) ──
            drop(stream);
            let mut stream2 = connect_auth_stream(host, port, self.config.use_tls, &self.config.custom_root_certs)
                .map_err(NetworkError::ConnectionFailed)?;

            let auth_request = format!(
                "GET {} HTTP/1.1\r\n\
                 Host: {}\r\n\
                 User-Agent: {}\r\n\
                 Authorization: {}\r\n\
                 {}\
                 \r\n",
                endpoint_path,
                host,
                self.config.user_agent,
                auth_header,
                format_extra_headers(&self.config.extra_headers)
            );
            stream2
                .write_all(auth_request.as_bytes())
                .map_err(|e| NetworkError::ConnectionFailed(format!("auth HTTP write failed: {}", e)))?;

            let auth_response = read_http_response(&mut stream2)?;
            tracing::debug!("WebSocketTransport: auth response:\n{}", auth_response.trim());

            let auth_status = auth_response.split("\r\n").next().unwrap_or("");

            if auth_status.contains("200") {
                return self.extract_endpoint(&auth_response);
            }

            return Err(NetworkError::ConnectionFailed(format!("authentication failed: {}", auth_status)));
        }

        Err(NetworkError::ConnectionFailed(format!("unexpected HTTP status: {}", status_line)))
    }

    /// Extract the endpoint path from a 200 OK response body
    fn extract_endpoint(&self, response: &str) -> Result<String, NetworkError> {
        let body_start = response.find("\r\n\r\n");
        if let Some(pos) = body_start {
            let endpoint = response[pos + 4..].trim().to_string();
            if endpoint.starts_with('/') {
                tracing::debug!("WebSocketTransport: got endpoint: {}", endpoint);
                return Ok(endpoint);
            }
            return Err(NetworkError::ConnectionFailed(format!("invalid endpoint path: {}", endpoint)));
        }
        Err(NetworkError::ConnectionFailed("no body in 200 response".to_string()))
    }
}

impl NetworkTransport for WebSocketTransport {
    fn connect(&mut self) -> Result<(), NetworkError> {
        // Drop any existing connection
        self.ws = None;
        self.disconnect_reason = None;

        let scheme = if self.config.use_tls { "wss" } else { "ws" };
        tracing::debug!(
            "WebSocketTransport: connecting to {}://{}:{}",
            scheme,
            self.config.host,
            self.config.port
        );

        // Step 1: Resolve WebSocket endpoint path
        let endpoint = if self.config.digest_auth_credentials.is_some() {
            self.authenticate()?
        } else {
            self.config.endpoint_path.clone()
        };

        // Step 2: Connect WebSocket to the endpoint
        let ws_url = format!("{}://{}:{}{}", scheme, self.config.host, self.config.port, endpoint);
        tracing::debug!("WebSocketTransport: connecting WebSocket to {}", ws_url);

        // Build request with User-Agent and subprotocol headers.
        // The TetraPack server sends a Sec-WebSocket-Protocol in its response,
        // so we must request one to satisfy the RFC 6455 handshake validation.
        let websocket_key = tungstenite::handshake::client::generate_key();
        let mut builder = tungstenite::http::Request::builder()
            .uri(&ws_url)
            .header("Host", format!("{}:{}", self.config.host, self.config.port))
            .header("User-Agent", &self.config.user_agent)
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Key", websocket_key)
            .header("Sec-WebSocket-Version", "13");

        if let Some(ref proto) = self.config.subprotocol {
            builder = builder.header("Sec-WebSocket-Protocol", proto.as_str());
        }
        for (name, value) in &self.config.extra_headers {
            builder = builder.header(name.as_str(), value.as_str());
        }

        if let Some((ref user, ref pass)) = self.config.basic_auth_credentials {
            let encoded = base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", user, pass.as_ref()));
            builder = builder.header("Authorization", format!("Basic {}", encoded));
        }

        let request = builder
            .body(())
            .map_err(|e| NetworkError::ConnectionFailed(format!("failed to build WS request: {}", e)))?;

        // Open TCP stream and perform the WebSocket handshake with an optional
        // custom TLS connector (for self-signed certificate support).
        let tcp = connect_tcp(&self.config.host, self.config.port).map_err(NetworkError::ConnectionFailed)?;

        let connector = if self.config.custom_root_certs.is_some() {
            let tls_config = build_tls_config(&self.config.custom_root_certs).map_err(NetworkError::ConnectionFailed)?;
            Some(Connector::Rustls(tls_config))
        } else {
            None
        };

        let (ws, _response) = tungstenite::client_tls_with_config(request, tcp, None, connector).map_err(|e| match e {
            tungstenite::HandshakeError::Failure(e) => handshake_error(e),
            tungstenite::HandshakeError::Interrupted(_) => NetworkError::ConnectionFailed("WebSocket handshake interrupted".into()),
        })?;

        tracing::debug!("WebSocketTransport: connected to {}", ws_url);

        // Set non-blocking for polling and TCP_NODELAY as recommended
        match ws.get_ref() {
            MaybeTlsStream::Plain(stream) => {
                let _ = stream.set_read_timeout(Some(Duration::from_millis(10)));
                let _ = stream.set_nodelay(true);
            }
            MaybeTlsStream::Rustls(tls_stream) => {
                let tcp = tls_stream.get_ref();
                let _ = tcp.set_read_timeout(Some(Duration::from_millis(10)));
                let _ = tcp.set_nodelay(true);
            }
            _ => {}
        }

        let now = Instant::now();
        self.ws = Some(ws);
        self.last_activity_at = now;
        self.last_ping_at = now;

        Ok(())
    }

    fn send(&mut self, payload: &[u8]) -> Result<(), NetworkError> {
        let ws = self
            .ws
            .as_mut()
            .ok_or_else(|| NetworkError::SendFailed("not connected".to_string()))?;
        ws.send(Message::Binary(payload.to_vec().into()))
            .map_err(|e| NetworkError::SendFailed(e.to_string()))
    }

    fn receive(&mut self) -> Vec<Vec<u8>> {
        let ws = match self.ws.as_mut() {
            Some(ws) => ws,
            None => return vec![],
        };

        let now = Instant::now();

        // Send heartbeat ping if interval elapsed
        if now.duration_since(self.last_ping_at) >= self.config.heartbeat_interval {
            if let Err(e) = ws.send(Message::Ping(Vec::new().into())) {
                self.lose_connection(format!("heartbeat ping failed: {e}"));
                return vec![];
            }
            self.last_ping_at = now;
        }

        // Check heartbeat timeout
        if now.duration_since(self.last_activity_at) >= self.config.heartbeat_timeout {
            self.lose_connection(format!("no answer to heartbeats for {:?}", self.config.heartbeat_timeout));
            return vec![];
        }

        let mut messages = Vec::new();
        let mut lost = None;
        loop {
            let read = ws.read();
            if read.is_ok() {
                self.last_activity_at = Instant::now();
            }
            match read {
                Ok(Message::Binary(data)) => messages.push(data.into()),
                // tungstenite queues the pong; flush it
                Ok(Message::Ping(_)) => {
                    if let Err(e) = ws.flush() {
                        lost = Some(format!("pong failed: {e}"));
                        break;
                    }
                }
                Ok(Message::Close(frame)) => {
                    lost = Some(match frame.filter(|f| !f.reason.is_empty()) {
                        Some(f) => format!("closed by the server: {}", f.reason),
                        None => "closed by the server".to_string(),
                    });
                    break;
                }
                Ok(Message::Pong(_)) => {}
                Ok(_) => tracing::warn!(
                    "WebSocketTransport {}:{}: ignoring non-binary message",
                    self.config.host,
                    self.config.port
                ),
                Err(e) => {
                    match read_error(e) {
                        ReadError::Idle => {}
                        ReadError::Closed => lost = Some("connection closed".to_string()),
                        ReadError::Lost(reason) => lost = Some(reason),
                    }
                    break;
                }
            }
        }
        if let Some(reason) = lost {
            self.lose_connection(reason);
        }

        messages
    }

    /// Close the WebSocket, and the TLS session, so that the server sees a clean close
    /// rather than a dropped connection.
    fn disconnect(&mut self) {
        if let Some(ref mut ws) = self.ws {
            let _ = ws.close(None);
            if let MaybeTlsStream::Rustls(tls) = ws.get_mut() {
                tls.conn.send_close_notify();
                let _ = tls.flush();
            }
        }
        self.ws = None;
    }

    fn is_connected(&self) -> bool {
        self.ws.is_some()
    }

    fn get_endpoint_str(&self) -> String {
        format!("{}:{}", self.config.host, self.config.port)
    }

    fn take_disconnect_reason(&mut self) -> Option<String> {
        self.disconnect_reason.take()
    }
}
