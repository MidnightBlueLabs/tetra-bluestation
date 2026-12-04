//! Dashboard authentication: users from the config, login with Argon2 verification, server-side
//! sessions referenced by an opaque cookie, a login throttle, and the deny-by-default
//! middleware that guards every route not explicitly marked public.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Json;
use axum::extract::{ConnectInfo, FromRequestParts, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tetra_netcom::auth::{hash_password, verify_password};

use crate::config::WebUsers;
use crate::core::event::AuthEventKind;
use crate::frontends::web::AppState;

pub const SESSION_COOKIE: &str = "bsc_session";
/// Most concurrent dashboard sessions; the least recently used is evicted beyond this.
pub const MAX_SESSIONS: usize = 1024;
/// Most concurrent Argon2 verifications, so a login flood cannot exhaust the CPU.
const MAX_CONCURRENT_VERIFICATIONS: usize = 2;
const MAX_USERNAME_LEN: usize = 128;
const MAX_PASSWORD_LEN: usize = 1024;

/// SHA-256 of a session token. Sessions are looked up by this, never by the token itself.
type TokenHash = [u8; 32];

fn hash_token(token: &str) -> TokenHash {
    Sha256::digest(token.as_bytes()).into()
}

fn new_token() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("OS random number generator unavailable");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The user a request was authenticated as. Only [`require_auth`] creates it, so a handler
/// that takes it as an argument cannot run for an unauthenticated request.
#[derive(Clone, Debug)]
pub struct AuthenticatedUser {
    username: String,
    token: TokenHash,
}

impl AuthenticatedUser {
    pub fn username(&self) -> &str {
        &self.username
    }
}

impl<S: Send + Sync> FromRequestParts<S> for AuthenticatedUser {
    type Rejection = StatusCode;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        parts.extensions.get::<AuthenticatedUser>().cloned().ok_or_else(|| {
            tracing::error!("handler requires authentication but the route is not behind require_auth");
            StatusCode::UNAUTHORIZED
        })
    }
}

struct WebSession {
    username: String,
    created: Instant,
    last_seen: Instant,
}

/// Server-side sessions, bounded by expiry and [`MAX_SESSIONS`].
pub struct SessionStore {
    sessions: Mutex<HashMap<TokenHash, WebSession>>,
    idle_timeout: Duration,
    max_lifetime: Duration,
}

pub enum SessionCheck {
    Valid(AuthenticatedUser),
    Expired(String),
    Invalid,
}

impl SessionStore {
    pub fn new(idle_timeout: Duration, max_lifetime: Duration) -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            idle_timeout,
            max_lifetime,
        }
    }

    fn expired(&self, s: &WebSession, now: Instant) -> bool {
        now.duration_since(s.last_seen) >= self.idle_timeout || now.duration_since(s.created) >= self.max_lifetime
    }

    /// Start a session and return its token. Always a fresh token, so a session cannot be fixated.
    pub fn create(&self, username: &str) -> String {
        let now = Instant::now();
        let token = new_token();
        let mut sessions = self.sessions.lock().unwrap();
        sessions.retain(|_, s| !self.expired(s, now));
        if sessions.len() >= MAX_SESSIONS
            && let Some(lru) = sessions.iter().min_by_key(|(_, s)| s.last_seen).map(|(k, _)| *k)
        {
            sessions.remove(&lru);
        }
        sessions.insert(
            hash_token(&token),
            WebSession {
                username: username.to_string(),
                created: now,
                last_seen: now,
            },
        );
        token
    }

    pub fn check(&self, token: &str) -> SessionCheck {
        let now = Instant::now();
        let key = hash_token(token);
        let mut sessions = self.sessions.lock().unwrap();
        let Some(session) = sessions.get_mut(&key) else {
            return SessionCheck::Invalid;
        };
        if self.expired(session, now) {
            let username = session.username.clone();
            sessions.remove(&key);
            return SessionCheck::Expired(username);
        }
        session.last_seen = now;
        SessionCheck::Valid(AuthenticatedUser {
            username: session.username.clone(),
            token: key,
        })
    }

    /// Whether the user's session still exists and has not expired. Unlike [`SessionStore::check`]
    /// this does not count as activity, so an open event stream alone keeps no session alive.
    pub fn is_valid(&self, user: &AuthenticatedUser) -> bool {
        let now = Instant::now();
        self.sessions
            .lock()
            .unwrap()
            .get(&user.token)
            .is_some_and(|s| !self.expired(s, now))
    }

    pub fn revoke(&self, user: &AuthenticatedUser) {
        self.sessions.lock().unwrap().remove(&user.token);
    }

    pub fn purge(&self) {
        let now = Instant::now();
        self.sessions.lock().unwrap().retain(|_, s| !self.expired(s, now));
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.sessions.lock().unwrap().len()
    }
}

/// Failed logins tolerated per key before delays start.
const FREE_FAILURES: u32 = 3;
const BASE_DELAY: Duration = Duration::from_secs(1);
const MAX_DELAY: Duration = Duration::from_secs(300);
/// A key's failures are forgotten this long after its last failure.
const FAILURE_TTL: Duration = Duration::from_secs(3600);
/// Most keys tracked; the stalest is evicted beyond this.
pub const MAX_THROTTLE_ENTRIES: usize = 10_000;
/// Global ceiling on login attempts, regardless of source.
const GLOBAL_WINDOW: Duration = Duration::from_secs(10);
const GLOBAL_MAX_ATTEMPTS: u32 = 50;

struct Failures {
    count: u32,
    last: Instant,
    blocked_until: Instant,
    /// The current block was already reported, so a flood of refused attempts is logged once
    block_reported: bool,
}

/// A refused login attempt.
#[derive(Debug, PartialEq)]
pub struct Throttled {
    pub retry_after: Duration,
    /// First refusal of this block; later ones are not worth an audit record each
    pub report: bool,
}

/// Exponential back-off on failed logins, per source address and per username.
pub struct Throttle {
    entries: HashMap<String, Failures>,
    window_start: Instant,
    window_attempts: u32,
    window_reported: bool,
}

impl Default for Throttle {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            window_start: Instant::now(),
            window_attempts: 0,
            window_reported: false,
        }
    }
}

impl Throttle {
    /// Admit an attempt, or refuse it while a key is blocked. An admitted attempt is charged
    /// as a failure up front, and only [`Throttle::succeeded`] takes that back, so concurrent
    /// attempts cannot all slip in before the first failure is recorded.
    pub fn admit(&mut self, keys: &[String], now: Instant) -> Result<(), Throttled> {
        if now.duration_since(self.window_start) >= GLOBAL_WINDOW {
            self.window_start = now;
            self.window_attempts = 0;
            self.window_reported = false;
        }
        if self.window_attempts >= GLOBAL_MAX_ATTEMPTS {
            let report = !std::mem::replace(&mut self.window_reported, true);
            return Err(Throttled {
                retry_after: GLOBAL_WINDOW.saturating_sub(now.duration_since(self.window_start)),
                report,
            });
        }
        let mut refusal: Option<Throttled> = None;
        for key in keys {
            let Some(f) = self.entries.get_mut(key) else {
                continue;
            };
            let wait = f.blocked_until.saturating_duration_since(now);
            if !wait.is_zero() {
                let report = !std::mem::replace(&mut f.block_reported, true);
                let r = refusal.get_or_insert(Throttled {
                    retry_after: wait,
                    report: false,
                });
                r.retry_after = r.retry_after.max(wait);
                r.report |= report;
            }
        }
        if let Some(refusal) = refusal {
            return Err(refusal);
        }
        self.window_attempts += 1;
        self.charge(keys, now);
        Ok(())
    }

    fn charge(&mut self, keys: &[String], now: Instant) {
        self.entries.retain(|_, f| now.duration_since(f.last) < FAILURE_TTL);
        for key in keys {
            if !self.entries.contains_key(key)
                && self.entries.len() >= MAX_THROTTLE_ENTRIES
                && let Some(stalest) = self.entries.iter().min_by_key(|(_, f)| f.last).map(|(k, _)| k.clone())
            {
                self.entries.remove(&stalest);
            }
            let f = self.entries.entry(key.clone()).or_insert(Failures {
                count: 0,
                last: now,
                blocked_until: now,
                block_reported: false,
            });
            f.count += 1;
            f.last = now;
            if f.count > FREE_FAILURES {
                let exp = (f.count - FREE_FAILURES - 1).min(16);
                f.blocked_until = now + (BASE_DELAY * 2u32.pow(exp)).min(MAX_DELAY);
                f.block_reported = false;
            }
        }
    }

    pub fn succeeded(&mut self, keys: &[String]) {
        for key in keys {
            self.entries.remove(key);
        }
    }

    pub fn purge(&mut self, now: Instant) {
        self.entries.retain(|_, f| now.duration_since(f.last) < FAILURE_TTL);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

/// Most event streams open at once, in total and per session.
pub const MAX_STREAMS: usize = 64;
pub const MAX_STREAMS_PER_SESSION: usize = 4;

#[derive(Default)]
struct StreamCounts {
    total: usize,
    per_session: HashMap<TokenHash, usize>,
}

/// Admission of event streams, bounded by [`MAX_STREAMS`] and [`MAX_STREAMS_PER_SESSION`].
#[derive(Default)]
pub struct StreamSlots {
    counts: Arc<Mutex<StreamCounts>>,
}

/// An admitted event stream; releases its slot when dropped.
pub struct StreamSlot {
    counts: Arc<Mutex<StreamCounts>>,
    token: TokenHash,
}

impl StreamSlots {
    pub fn acquire(&self, user: &AuthenticatedUser) -> Option<StreamSlot> {
        let mut counts = self.counts.lock().unwrap();
        let mine = counts.per_session.get(&user.token).copied().unwrap_or(0);
        if counts.total >= MAX_STREAMS || mine >= MAX_STREAMS_PER_SESSION {
            return None;
        }
        counts.total += 1;
        counts.per_session.insert(user.token, mine + 1);
        Some(StreamSlot {
            counts: self.counts.clone(),
            token: user.token,
        })
    }
}

impl Drop for StreamSlot {
    fn drop(&mut self) {
        let mut counts = self.counts.lock().unwrap();
        counts.total -= 1;
        if let Some(n) = counts.per_session.get_mut(&self.token) {
            *n -= 1;
            if *n == 0 {
                counts.per_session.remove(&self.token);
            }
        }
    }
}

pub struct Auth {
    users: WebUsers,
    /// Verified against when the username is unknown, so timing does not reveal valid names
    dummy_hash: String,
    pub sessions: SessionStore,
    pub throttle: Mutex<Throttle>,
    pub streams: StreamSlots,
    verifications: tokio::sync::Semaphore,
    /// Served over HTTPS: the session cookie is marked `Secure`.
    secure_cookie: bool,
}

impl Auth {
    pub fn new(users: WebUsers, idle_timeout: Duration, max_lifetime: Duration, secure_cookie: bool) -> Self {
        Self {
            users,
            dummy_hash: hash_password(&new_token()),
            sessions: SessionStore::new(idle_timeout, max_lifetime),
            throttle: Mutex::new(Throttle::default()),
            streams: StreamSlots::default(),
            verifications: tokio::sync::Semaphore::new(MAX_CONCURRENT_VERIFICATIONS),
            secure_cookie,
        }
    }

    fn session_cookie(&self, value: &str, attributes: &str) -> HeaderValue {
        let secure = if self.secure_cookie { "; Secure" } else { "" };
        HeaderValue::from_str(&format!(
            "{SESSION_COOKIE}={value}; HttpOnly; SameSite=Strict; Path=/{secure}{attributes}"
        ))
        .expect("hex token")
    }

    async fn verify(&self, username: &str, password: String) -> bool {
        let Ok(_permit) = self.verifications.acquire().await else {
            return false;
        };
        let known = self.users.0.get(username).cloned();
        let hash = known.clone().unwrap_or_else(|| self.dummy_hash.clone());
        let matches = tokio::task::spawn_blocking(move || verify_password(&password, &hash))
            .await
            .unwrap_or(false);
        matches && known.is_some()
    }
}

/// Address of the client, or "unknown" when the server runs without connection info (tests).
pub fn remote_addr(extensions: &axum::http::Extensions) -> String {
    extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map_or_else(|| "unknown".to_string(), |c| c.0.ip().to_string())
}

fn session_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == SESSION_COOKIE)
        .map(|(_, value)| value)
}

fn json_error(status: StatusCode, message: &str) -> Response {
    (status, Json(serde_json::json!({ "error": message }))).into_response()
}

fn unauthenticated(path: &str) -> Response {
    if path.starts_with("/api/") {
        json_error(StatusCode::UNAUTHORIZED, "authentication required")
    } else {
        Redirect::to("/login").into_response()
    }
}

/// Deny by default: every request needs a valid session unless its exact method and path are
/// in the public set built from the route table.
pub async fn require_auth(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    if state.public.contains(&(method, path.clone())) {
        return next.run(req).await;
    }
    let check = match session_token(req.headers()) {
        Some(token) => state.auth.sessions.check(token),
        None => SessionCheck::Invalid,
    };
    match check {
        SessionCheck::Valid(user) => {
            req.extensions_mut().insert(user);
            next.run(req).await
        }
        SessionCheck::Expired(username) => {
            let remote = remote_addr(req.extensions());
            state.core.record_auth(AuthEventKind::SessionExpired, Some(&username), &remote);
            unauthenticated(&path)
        }
        SessionCheck::Invalid => unauthenticated(&path),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LoginRequest {
    username: String,
    password: String,
}

pub async fn login(State(state): State<AppState>, req_parts: axum::http::Extensions, Json(body): Json<LoginRequest>) -> Response {
    if body.username.is_empty() || body.username.len() > MAX_USERNAME_LEN || body.password.len() > MAX_PASSWORD_LEN {
        return json_error(StatusCode::BAD_REQUEST, "invalid username or password");
    }
    let remote = remote_addr(&req_parts);
    let keys = [format!("ip:{remote}"), format!("user:{}", body.username)];
    let admitted = state.auth.throttle.lock().unwrap().admit(&keys, Instant::now());
    if let Err(throttled) = admitted {
        if throttled.report {
            state.core.record_auth(AuthEventKind::LoginThrottled, Some(&body.username), &remote);
        }
        let mut resp = json_error(StatusCode::TOO_MANY_REQUESTS, "too many login attempts, try again later");
        resp.headers_mut()
            .insert(header::RETRY_AFTER, HeaderValue::from(throttled.retry_after.as_secs().max(1)));
        return resp;
    }

    // The attempt was charged as a failure when admitted.
    if !state.auth.verify(&body.username, body.password).await {
        state.core.record_auth(AuthEventKind::LoginFailed, Some(&body.username), &remote);
        return json_error(StatusCode::UNAUTHORIZED, "invalid username or password");
    }

    state.auth.throttle.lock().unwrap().succeeded(&keys);
    let token = state.auth.sessions.create(&body.username);
    state.core.record_auth(AuthEventKind::LoginOk, Some(&body.username), &remote);
    let mut resp = StatusCode::NO_CONTENT.into_response();
    resp.headers_mut().insert(header::SET_COOKIE, state.auth.session_cookie(&token, ""));
    resp
}

pub async fn logout(State(state): State<AppState>, user: AuthenticatedUser, extensions: axum::http::Extensions) -> Response {
    state.auth.sessions.revoke(&user);
    state
        .core
        .record_auth(AuthEventKind::Logout, Some(user.username()), &remote_addr(&extensions));
    let mut resp = StatusCode::NO_CONTENT.into_response();
    resp.headers_mut()
        .insert(header::SET_COOKIE, state.auth.session_cookie("", "; Max-Age=0"));
    resp
}

pub async fn me(user: AuthenticatedUser) -> Response {
    Json(serde_json::json!({ "username": user.username() })).into_response()
}

/// Exact (method, path) pairs reachable without a session.
pub type PublicRoutes = Arc<HashSet<(Method, String)>>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sessions_expire_and_are_bounded() {
        let store = SessionStore::new(Duration::from_secs(60), Duration::from_secs(3600));
        let token = store.create("alice");
        assert!(matches!(store.check(&token), SessionCheck::Valid(u) if u.username() == "alice"));
        assert!(matches!(store.check("forged"), SessionCheck::Invalid));

        let expired = SessionStore::new(Duration::ZERO, Duration::from_secs(3600));
        let token = expired.create("alice");
        assert!(matches!(expired.check(&token), SessionCheck::Expired(_)));
        assert!(matches!(expired.check(&token), SessionCheck::Invalid), "removed once expired");

        for _ in 0..MAX_SESSIONS + 10 {
            store.create("bob");
        }
        assert_eq!(store.len(), MAX_SESSIONS);
    }

    #[test]
    fn event_streams_are_bounded_per_session_and_in_total() {
        let store = SessionStore::new(Duration::from_secs(60), Duration::from_secs(3600));
        let user = |name: &str| match store.check(&store.create(name)) {
            SessionCheck::Valid(u) => u,
            _ => unreachable!(),
        };
        let slots = StreamSlots::default();
        let alice = user("alice");
        let held: Vec<_> = (0..MAX_STREAMS_PER_SESSION).map(|_| slots.acquire(&alice).unwrap()).collect();
        assert!(slots.acquire(&alice).is_none());
        drop(held);
        assert!(slots.acquire(&alice).is_some(), "slots are released on drop");

        let mut held = Vec::new();
        while let Some(slot) = slots.acquire(&user("bob")) {
            held.push(slot);
        }
        assert_eq!(held.len(), MAX_STREAMS);
    }

    #[test]
    fn tokens_are_unique_and_long() {
        let a = new_token();
        assert_eq!(a.len(), 64);
        assert_ne!(a, new_token());
    }

    #[test]
    fn throttle_backs_off_and_resets() {
        let mut t = Throttle::default();
        let now = Instant::now();
        let keys = ["ip:1".to_string(), "user:alice".to_string()];
        // Attempts are charged when admitted, so these may all be in flight at once.
        for _ in 0..=FREE_FAILURES {
            assert!(t.admit(&keys, now).is_ok());
        }
        assert_eq!(
            t.admit(&keys, now),
            Err(Throttled {
                retry_after: BASE_DELAY,
                report: true
            })
        );
        assert_eq!(t.admit(&keys, now).map_err(|e| e.report), Err(false), "a block is reported once");
        // The same user from another address is held back too.
        assert!(t.admit(&["ip:2".into(), "user:alice".into()], now).is_err());
        assert!(t.admit(&keys, now + BASE_DELAY).is_ok());
        t.succeeded(&keys);
        assert!(t.admit(&keys, now + BASE_DELAY).is_ok());
    }

    #[test]
    fn throttle_has_a_global_ceiling_and_bounded_memory() {
        let mut t = Throttle::default();
        let now = Instant::now();
        for i in 0..GLOBAL_MAX_ATTEMPTS {
            assert!(t.admit(&[format!("ip:{i}")], now).is_ok());
        }
        assert_eq!(t.admit(&["ip:new".into()], now).map_err(|e| e.report), Err(true));
        assert_eq!(t.admit(&["ip:new".into()], now).map_err(|e| e.report), Err(false));
        assert!(t.admit(&["ip:new".into()], now + GLOBAL_WINDOW).is_ok());

        for i in 0..MAX_THROTTLE_ENTRIES + 100 {
            t.charge(&[format!("user:{i}")], now);
        }
        assert_eq!(t.len(), MAX_THROTTLE_ENTRIES);
        t.purge(now + GLOBAL_WINDOW + FAILURE_TTL);
        assert_eq!(t.len(), 0);
    }

    #[test]
    fn session_cookie_is_found_among_others() {
        let mut headers = HeaderMap::new();
        headers.insert(header::COOKIE, HeaderValue::from_static("a=b; bsc_session=abc; c=d"));
        assert_eq!(session_token(&headers), Some("abc"));
        headers.insert(header::COOKIE, HeaderValue::from_static("xbsc_session=abc"));
        assert_eq!(session_token(&headers), None);
    }
}
