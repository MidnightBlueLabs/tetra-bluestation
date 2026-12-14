//! Web dashboard: an axum server on its own tokio runtime, serving the embedded single-page
//! app and its JSON API.
//!
//! Every route is registered through [`RouteTable`] with an explicit [`Access`]; the
//! authentication middleware wraps the whole router (fallback included) and lets through only
//! the exact method and path pairs registered as [`Access::Public`].

mod api;
mod assets;
pub mod auth;
mod events;
mod security;
pub mod theme;
mod tls;

use std::borrow::Cow;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::DefaultBodyLimit;
use axum::handler::Handler;
use axum::http::{Method, StatusCode, Uri, header};
use axum::middleware::{from_fn, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{MethodRouter, get, post};
use axum::serve::{Listener, ListenerExt};
use tetra_netcom::auth::load_server_tls;
use tracing::{info, warn};

use crate::config::{WebConfig, WebUsers};
use crate::core::ControlCore;
use crate::frontends::{Frontend, Shutdown};
use auth::{Auth, PublicRoutes};
use theme::Theme;

const PURGE_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct AppState {
    pub core: ControlCore,
    pub auth: Arc<Auth>,
    pub public: PublicRoutes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Reachable without a session: only the login page with its assets (the theme's files
    /// included), and the login call.
    Public,
    Protected,
}

#[derive(Debug, Clone)]
pub struct RouteEntry {
    pub method: Method,
    pub path: Cow<'static, str>,
    pub access: Access,
}

/// Builds the router and records every route with its access level.
pub struct RouteTable {
    router: Router<AppState>,
    pub entries: Vec<RouteEntry>,
}

impl RouteTable {
    fn new() -> Self {
        Self {
            router: Router::new(),
            entries: Vec::new(),
        }
    }

    fn add(mut self, method: Method, path: Cow<'static, str>, access: Access, route: MethodRouter<AppState>) -> Self {
        assert!(
            access == Access::Protected || !path.contains('{'),
            "public routes must be static paths: {path}"
        );
        self.router = self.router.route(&path, route);
        self.entries.push(RouteEntry { method, path, access });
        self
    }

    fn get<H: Handler<T, AppState>, T: 'static>(self, path: impl Into<Cow<'static, str>>, access: Access, handler: H) -> Self {
        self.add(Method::GET, path.into(), access, get(handler))
    }

    fn post<H: Handler<T, AppState>, T: 'static>(self, path: impl Into<Cow<'static, str>>, access: Access, handler: H) -> Self {
        self.add(Method::POST, path.into(), access, post(handler))
    }

    /// A file held in memory, such as a rendered page or a theme file.
    fn file(self, path: impl Into<Cow<'static, str>>, access: Access, content_type: &'static str, body: Bytes) -> Self {
        self.get(path, access, move || async move {
            ([(header::CONTENT_TYPE, content_type)], body).into_response()
        })
    }
}

pub fn routes(theme: &Theme) -> RouteTable {
    let mut table = RouteTable::new()
        .post("/api/v1/auth/login", Access::Public, auth::login)
        .post("/api/v1/auth/logout", Access::Protected, auth::logout)
        .get("/api/v1/auth/me", Access::Protected, auth::me)
        .get("/api/v1/overview", Access::Protected, api::get_overview)
        .get("/api/v1/nodes/{key}", Access::Protected, api::get_node)
        .get("/api/v1/calls", Access::Protected, api::get_calls)
        .get("/api/v1/events", Access::Protected, events::events)
        .get("/api/v1/history", Access::Protected, api::get_history)
        .get("/api/v1/history/facets", Access::Protected, api::get_history_facets)
        .post("/api/v1/nodes/{key}/actions", Access::Protected, api::post_action)
        .get("/api/v1/provisioning", Access::Protected, api::get_provisioning)
        .post("/api/v1/provisioning/actions", Access::Protected, api::post_provisioning_action);
    for asset in assets::ASSETS {
        let access = if asset.public { Access::Public } else { Access::Protected };
        table = table.get(asset.path, access, move || async move { asset.response() });
    }
    table = table
        .file(
            "/login",
            Access::Public,
            assets::HTML,
            assets::render_page(assets::LOGIN_PAGE, theme),
        )
        .file("/", Access::Protected, assets::HTML, assets::render_page(assets::APP_PAGE, theme));
    // The sign-in page is themed too, so the theme's files are public. They are stylesheets,
    // fonts and images only; never scripts or data.
    for file in &theme.files {
        table = table.file(file.url.clone(), Access::Public, file.content_type, file.body.clone());
    }
    table
}

async fn not_found(uri: Uri) -> Response {
    if uri.path().starts_with("/api/") {
        (StatusCode::NOT_FOUND, axum::Json(serde_json::json!({ "error": "not found" }))).into_response()
    } else {
        (StatusCode::NOT_FOUND, [(header::CONTENT_TYPE, "text/plain")], "not found").into_response()
    }
}

/// The complete application, with all middleware.
pub fn app(core: ControlCore, auth: Arc<Auth>, theme: &Theme) -> Router {
    let table = routes(theme);
    let public: PublicRoutes = Arc::new(
        table
            .entries
            .iter()
            .filter(|e| e.access == Access::Public)
            .map(|e| (e.method.clone(), e.path.to_string()))
            .collect(),
    );
    let state = AppState { core, auth, public };
    // Layers run outside-in from the last one added.
    table
        .router
        .fallback(not_found)
        .layer(from_fn_with_state(state.clone(), auth::require_auth))
        .layer(from_fn(security::same_origin))
        .layer(DefaultBodyLimit::max(security::MAX_BODY_BYTES))
        .layer(from_fn(security::timeout))
        .layer(from_fn(security::security_headers))
        .with_state(state)
}

pub struct WebFrontend {
    listener: std::net::TcpListener,
    tls: Option<Arc<rustls::ServerConfig>>,
    users: WebUsers,
    idle_timeout: Duration,
    max_lifetime: Duration,
    theme: Theme,
}

impl WebFrontend {
    /// Loads the theme and binds the listener right away, so a bad theme or a busy port fails
    /// startup.
    pub fn new(cfg: &WebConfig) -> Result<Self, String> {
        let theme = theme::load(&cfg.theme, cfg.themes_dir.as_deref().map(Path::new)).map_err(|e| format!("web: {e}"))?;
        let overrides = if theme.overrides_builtin {
            ", overrides the built-in theme"
        } else {
            ""
        };
        info!("web theme '{}' ({}{overrides})", theme.manifest.name, theme.source);
        let tls = load_server_tls(cfg.cert.as_deref(), cfg.key.as_deref()).map(|config| tls::server_config(&config));
        let listener = std::net::TcpListener::bind(&cfg.listen).map_err(|e| format!("web: cannot bind {}: {e}", cfg.listen))?;
        listener.set_nonblocking(true).map_err(|e| e.to_string())?;
        let addr = listener.local_addr().map_err(|e| e.to_string())?;
        if tls.is_none() && !addr.ip().is_loopback() {
            warn!(
                "web dashboard listens on {addr} over plain HTTP: passwords and session cookies are sent unencrypted; \
                 set [web] cert and key, use a TLS-terminating reverse proxy, or use a loopback address"
            );
        }
        Ok(Self {
            listener,
            tls,
            users: cfg.users.clone(),
            idle_timeout: cfg.session_idle_timeout(),
            max_lifetime: cfg.session_max_lifetime(),
            theme,
        })
    }
}

/// Serves `app` until `shutdown`, recording each client's address as `ConnectInfo<SocketAddr>`.
async fn serve<L>(listener: L, app: Router, shutdown: impl Future<Output = ()> + Send + 'static) -> std::io::Result<()>
where
    L: Listener<Addr = SocketAddr>,
{
    // axum derives `ConnectInfo` for any tapped listener, which covers the TLS listener too.
    let listener = listener.tap_io(|_| {});
    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown)
        .await
}

impl Frontend for WebFrontend {
    fn name(&self) -> &'static str {
        "web"
    }

    fn run(self: Box<Self>, core: ControlCore, shutdown: Shutdown) -> std::io::Result<()> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("web")
            .enable_all()
            .build()?;
        let result = runtime.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(self.listener)?;
            let scheme = if self.tls.is_some() { "https" } else { "http" };
            info!("web dashboard on {scheme}://{}", listener.local_addr()?);
            let auth = Arc::new(Auth::new(self.users, self.idle_timeout, self.max_lifetime, self.tls.is_some()));

            let purge_auth = auth.clone();
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(PURGE_INTERVAL);
                loop {
                    interval.tick().await;
                    purge_auth.sessions.purge();
                    purge_auth.throttle.lock().unwrap().purge(Instant::now());
                }
            });

            let app = app(core, auth, &self.theme);
            let shutdown = async move {
                let _ = tokio::task::spawn_blocking(move || shutdown.wait()).await;
            };
            match self.tls {
                Some(config) => serve(tls::TlsListener::new(listener, config), app, shutdown).await,
                None => serve(listener, app, shutdown).await,
            }
        });
        runtime.shutdown_timeout(Duration::from_secs(2));
        result
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashSet};

    use axum::body::Body;
    use axum::http::{HeaderValue, Request};
    use tetra_netcom::auth::hash_password;
    use tetra_netcom::protocols::netcom::node::NodeType;
    use tower::ServiceExt;

    use super::*;
    use crate::core::store::WriteOp;
    use crate::core::store::testing::RecordingStore;
    use crate::core::testing::{core_with, declared};

    const HOST: &str = "dash.local:8443";
    const ORIGIN: &str = "http://dash.local:8443";

    struct Harness {
        app: Router,
        store: Arc<RecordingStore>,
        core: ControlCore,
    }

    fn default_theme() -> Theme {
        theme::load(crate::config::DEFAULT_THEME, None).unwrap()
    }

    fn harness(idle_timeout: Duration) -> Harness {
        let store = Arc::new(RecordingStore::default());
        let core = core_with(
            store.clone(),
            &[
                declared("bs1", NodeType::BaseStation),
                declared("sub1", NodeType::SubscriberService),
            ],
        );
        let users = WebUsers(BTreeMap::from([("alice".to_string(), hash_password("correct horse"))]));
        let auth = Arc::new(Auth::new(users, idle_timeout, Duration::from_secs(3600), false));
        Harness {
            app: app(core.clone(), auth, &default_theme()),
            store,
            core,
        }
    }

    fn request(method: Method, path: &str) -> axum::http::request::Builder {
        Request::builder().method(method).uri(path).header(header::HOST, HOST)
    }

    fn post_json(path: &str, body: &str, cookie: Option<&str>) -> Request<Body> {
        let mut req = request(Method::POST, path)
            .header(header::ORIGIN, ORIGIN)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(cookie) = cookie {
            req = req.header(header::COOKIE, cookie);
        }
        req.body(Body::from(body.to_string())).unwrap()
    }

    fn get(path: &str, cookie: Option<&str>) -> Request<Body> {
        let mut req = request(Method::GET, path);
        if let Some(cookie) = cookie {
            req = req.header(header::COOKIE, cookie);
        }
        req.body(Body::empty()).unwrap()
    }

    async fn send(app: &Router, req: Request<Body>) -> Response {
        app.clone().oneshot(req).await.unwrap()
    }

    async fn body_text(resp: Response) -> String {
        String::from_utf8(axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap().to_vec()).unwrap()
    }

    /// Log in as alice and return the `name=value` cookie pair.
    async fn login(app: &Router) -> String {
        let resp = send(
            app,
            post_json("/api/v1/auth/login", r#"{"username":"alice","password":"correct horse"}"#, None),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
        let cookie = resp.headers()[header::SET_COOKIE].to_str().unwrap().to_string();
        assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict") && cookie.contains("Path=/"));
        cookie.split(';').next().unwrap().to_string()
    }

    fn assert_denied(resp: &Response, path: &str) {
        if path.starts_with("/api/") {
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "{path}");
        } else {
            assert_eq!(resp.status(), StatusCode::SEE_OTHER, "{path}");
            assert_eq!(resp.headers()[header::LOCATION], "/login", "{path}");
        }
    }

    fn concrete(path: &str) -> String {
        path.replace("{key}", "bs1")
    }

    #[test]
    fn only_the_login_page_its_theme_and_the_call_are_public() {
        let theme = default_theme();
        let public: HashSet<(Method, String)> = routes(&theme)
            .entries
            .into_iter()
            .filter(|e| e.access == Access::Public)
            .map(|e| (e.method, e.path.into_owned()))
            .collect();
        let mut expected: HashSet<(Method, String)> = [
            (Method::GET, "/login"),
            (Method::GET, "/assets/login.js"),
            (Method::GET, "/assets/base.css"),
            (Method::POST, "/api/v1/auth/login"),
        ]
        .into_iter()
        .map(|(m, p)| (m, p.to_string()))
        .collect();
        assert!(!theme.files.is_empty());
        for file in &theme.files {
            assert!(file.url.starts_with(theme::URL_PREFIX) && !file.content_type.contains("javascript"));
            expected.insert((Method::GET, file.url.clone()));
        }
        assert_eq!(public, expected);
    }

    #[tokio::test]
    async fn every_protected_route_requires_a_session() {
        let h = harness(Duration::from_secs(60));
        let protected: Vec<RouteEntry> = routes(&default_theme())
            .entries
            .into_iter()
            .filter(|e| e.access == Access::Protected)
            .collect();
        assert!(protected.len() > 10);
        for entry in protected {
            let path = concrete(&entry.path);
            for cookie in [None, Some("bsc_session=forged"), Some("bsc_session=")] {
                let req = if entry.method == Method::POST {
                    post_json(&path, "{}", cookie)
                } else {
                    get(&path, cookie)
                };
                assert_denied(&send(&h.app, req).await, &path);
            }
        }
    }

    #[tokio::test]
    async fn unregistered_paths_and_methods_require_a_session() {
        let h = harness(Duration::from_secs(60));
        for path in [
            "/nope",
            "/login/",
            "/%6Cogin",
            "//login",
            "/assets/../login",
            "/assets/secret.js",
            "/api/v1/nope",
        ] {
            assert_denied(&send(&h.app, get(path, None)).await, path);
        }
        assert_denied(&send(&h.app, post_json("/login", "{}", None)).await, "/login");
        assert_denied(&send(&h.app, post_json("/api/v1/auth/me", "{}", None)).await, "/api/v1/auth/me");

        // Once signed in, unknown paths are plain 404s.
        let cookie = login(&h.app).await;
        assert_eq!(
            send(&h.app, get("/api/v1/nope", Some(&cookie))).await.status(),
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn public_assets_are_served_without_a_session() {
        let h = harness(Duration::from_secs(60));
        let resp = send(&h.app, get("/login", None)).await;
        assert_eq!(resp.status(), StatusCode::OK);
        let page = body_text(resp).await;
        assert!(page.contains("login-form"));
        assert!(!page.contains("<!--theme:"), "theme placeholders are filled in");
        assert!(page.contains(r#"<link rel="stylesheet" href="/theme/theme.css">"#), "{page}");
        assert_eq!(send(&h.app, get("/assets/base.css", None)).await.status(), StatusCode::OK);

        let css = send(&h.app, get("/theme/theme.css", None)).await;
        assert_eq!(css.status(), StatusCode::OK);
        assert_eq!(css.headers()[header::CONTENT_TYPE], "text/css; charset=utf-8");
        assert!(css.headers().contains_key(header::CONTENT_SECURITY_POLICY));
        // Only the files of the theme: anything else under /theme/ still needs a session.
        for path in ["/theme/theme.toml", "/theme/fonts/OFL.txt", "/theme/nope.css", "/theme/"] {
            assert_denied(&send(&h.app, get(path, None)).await, path);
        }
    }

    #[tokio::test]
    async fn login_session_and_logout() {
        let h = harness(Duration::from_secs(60));
        let wrong = send(
            &h.app,
            post_json("/api/v1/auth/login", r#"{"username":"alice","password":"nope"}"#, None),
        )
        .await;
        assert_eq!(wrong.status(), StatusCode::UNAUTHORIZED);
        assert!(wrong.headers().get(header::SET_COOKIE).is_none());
        let unknown = send(
            &h.app,
            post_json("/api/v1/auth/login", r#"{"username":"mallory","password":"correct horse"}"#, None),
        )
        .await;
        assert_eq!(unknown.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(body_text(unknown).await, body_text(wrong).await, "same answer for unknown users");

        let cookie = login(&h.app).await;
        let me = send(&h.app, get("/api/v1/auth/me", Some(&cookie))).await;
        assert_eq!(me.status(), StatusCode::OK);
        assert!(body_text(me).await.contains("\"alice\""));
        assert_eq!(send(&h.app, get("/", Some(&cookie))).await.status(), StatusCode::OK);
        assert_eq!(send(&h.app, get("/assets/app.js", Some(&cookie))).await.status(), StatusCode::OK);

        let logout = send(&h.app, post_json("/api/v1/auth/logout", "{}", Some(&cookie))).await;
        assert_eq!(logout.status(), StatusCode::NO_CONTENT);
        assert!(logout.headers()[header::SET_COOKIE].to_str().unwrap().contains("Max-Age=0"));
        assert_denied(&send(&h.app, get("/api/v1/auth/me", Some(&cookie))).await, "/api/v1/auth/me");

        let auth_events: Vec<&str> = h
            .store
            .ops
            .lock()
            .unwrap()
            .iter()
            .filter_map(|op| match op {
                WriteOp::Event {
                    category: "auth", kind, ..
                } => Some(*kind),
                _ => None,
            })
            .collect();
        assert_eq!(auth_events, vec!["login_failed", "login_failed", "login_ok", "logout"]);
    }

    #[tokio::test]
    async fn expired_sessions_are_refused() {
        let h = harness(Duration::ZERO);
        let cookie = login(&h.app).await;
        assert_denied(&send(&h.app, get("/api/v1/auth/me", Some(&cookie))).await, "/api/v1/auth/me");
    }

    #[tokio::test]
    async fn state_changing_requests_must_be_same_origin_json() {
        let h = harness(Duration::from_secs(60));
        let body = r#"{"username":"alice","password":"correct horse"}"#;
        let with = |origin: Option<&str>, content_type: &str| {
            let mut req = request(Method::POST, "/api/v1/auth/login").header(header::CONTENT_TYPE, content_type);
            if let Some(origin) = origin {
                req = req.header(header::ORIGIN, origin);
            }
            req.body(Body::from(body)).unwrap()
        };
        assert_eq!(send(&h.app, with(None, "application/json")).await.status(), StatusCode::FORBIDDEN);
        assert_eq!(
            send(&h.app, with(Some("http://evil.example"), "application/json")).await.status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            send(&h.app, with(Some("null"), "application/json")).await.status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            send(&h.app, with(Some(ORIGIN), "text/plain")).await.status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        assert_eq!(
            send(&h.app, with(Some(ORIGIN), "application/x-www-form-urlencoded")).await.status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );

        let cookie = login(&h.app).await;
        let mut cross_site_logout = post_json("/api/v1/auth/logout", "{}", Some(&cookie));
        cross_site_logout
            .headers_mut()
            .insert(header::ORIGIN, HeaderValue::from_static("http://evil.example"));
        assert_eq!(send(&h.app, cross_site_logout).await.status(), StatusCode::FORBIDDEN);
        assert_eq!(send(&h.app, get("/api/v1/auth/me", Some(&cookie))).await.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn repeated_failed_logins_are_throttled() {
        let h = harness(Duration::from_secs(60));
        let attempt = || post_json("/api/v1/auth/login", r#"{"username":"alice","password":"nope"}"#, None);
        for _ in 0..4 {
            assert_eq!(send(&h.app, attempt()).await.status(), StatusCode::UNAUTHORIZED);
        }
        let throttled = send(&h.app, attempt()).await;
        assert_eq!(throttled.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(throttled.headers().contains_key(header::RETRY_AFTER));
        // Even the right password is refused while throttled.
        let right = send(
            &h.app,
            post_json("/api/v1/auth/login", r#"{"username":"alice","password":"correct horse"}"#, None),
        )
        .await;
        assert_eq!(right.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn responses_carry_security_headers() {
        let h = harness(Duration::from_secs(60));
        for resp in [
            send(&h.app, get("/login", None)).await,
            send(&h.app, get("/api/v1/auth/me", None)).await,
        ] {
            let headers = resp.headers();
            assert!(
                headers[header::CONTENT_SECURITY_POLICY]
                    .to_str()
                    .unwrap()
                    .contains("frame-ancestors 'none'")
            );
            assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
            assert_eq!(headers[header::X_FRAME_OPTIONS], "DENY");
            assert_eq!(headers[header::CACHE_CONTROL], "no-store");
        }
    }

    #[tokio::test]
    async fn oversized_bodies_are_refused() {
        let h = harness(Duration::from_secs(60));
        let password = "x".repeat(security::MAX_BODY_BYTES);
        let body = format!(r#"{{"username":"alice","password":"{password}"}}"#);
        let resp = send(&h.app, post_json("/api/v1/auth/login", &body, None)).await;
        assert_eq!(resp.status(), StatusCode::PAYLOAD_TOO_LARGE);
    }

    #[tokio::test]
    async fn actions_accept_only_dashboard_actions() {
        let h = harness(Duration::from_secs(60));
        let cookie = login(&h.app).await;
        let action = |path: &str, body: &str| post_json(path, body, Some(&cookie));

        let unknown = send(
            &h.app,
            action("/api/v1/nodes/nope/actions", r#"{"action":"control_lst","enter_lst":true}"#),
        )
        .await;
        assert_eq!(unknown.status(), StatusCode::NOT_FOUND);

        let netcom = send(&h.app, action("/api/v1/nodes/bs1/actions", r#"{"GetCcks":{"handle":1}}"#)).await;
        assert_eq!(netcom.status(), StatusCode::BAD_REQUEST);
        let extra = send(
            &h.app,
            action(
                "/api/v1/nodes/bs1/actions",
                r#"{"action":"control_lst","enter_lst":true,"handle":5}"#,
            ),
        )
        .await;
        assert_eq!(extra.status(), StatusCode::BAD_REQUEST);

        let offline = send(
            &h.app,
            action("/api/v1/nodes/bs1/actions", r#"{"action":"control_lst","enter_lst":true}"#),
        )
        .await;
        assert_eq!(offline.status(), StatusCode::CONFLICT);

        let ops = h.store.ops.lock().unwrap();
        let refused: Vec<_> = ops
            .iter()
            .filter_map(|op| match op {
                WriteOp::Command(r) => Some((r.operator.clone(), r.origin)),
                _ => None,
            })
            .collect();
        assert_eq!(refused.len(), 3, "malformed and refused actions are logged");
        assert!(
            refused
                .iter()
                .all(|(op, origin)| op.as_deref() == Some("alice") && *origin == "web")
        );
    }

    #[tokio::test]
    async fn provisioning_actions_are_validated_and_logged_without_keys() {
        let h = harness(Duration::from_secs(60));
        let cookie = login(&h.app).await;
        let post = |body: &str| post_json("/api/v1/provisioning/actions", body, Some(&cookie));
        let key = "00112233445566778899aabbccddeeff";

        let view: serde_json::Value =
            serde_json::from_str(&body_text(send(&h.app, get("/api/v1/provisioning", Some(&cookie))).await).await).unwrap();
        assert!(view["error"].is_string() && view["edit_error"].is_string());
        let base_station = view["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["type"] == "base_station")
            .unwrap();
        assert_eq!(base_station["sync"]["state"], "unknown");

        let set_key = format!(r#"{{"action":"set_ms_key","issi":1001,"key":"{key}"}}"#);
        let no_authority = send(&h.app, post(&set_key)).await;
        assert_eq!(no_authority.status(), StatusCode::CONFLICT);
        assert!(body_text(no_authority).await.contains("no connected subscriber service"));
        let short_key = send(&h.app, post(r#"{"action":"set_ms_key","issi":1001,"key":"0011"}"#)).await;
        assert_eq!(short_key.status(), StatusCode::BAD_REQUEST);
        let key_as_issi = format!(r#"{{"action":"set_ms_key","issi":"{key}","key":"{key}"}}"#);
        assert_eq!(send(&h.app, post(&key_as_issi)).await.status(), StatusCode::BAD_REQUEST);
        let node_action = send(&h.app, post(r#"{"action":"control_lst","enter_lst":true}"#)).await;
        assert_eq!(node_action.status(), StatusCode::BAD_REQUEST);
        // Provisioning actions sent to a node are refused unless it is the authority.
        let at_node = send(
            &h.app,
            post_json("/api/v1/nodes/sub1/actions", r#"{"action":"generate_cck"}"#, Some(&cookie)),
        )
        .await;
        assert_eq!(at_node.status(), StatusCode::CONFLICT);

        let ops = h.store.ops.lock().unwrap();
        let logged: Vec<_> = ops
            .iter()
            .filter_map(|op| match op {
                WriteOp::Command(r) => Some(r),
                _ => None,
            })
            .collect();
        assert_eq!(logged.len(), 5, "every refusal is logged at the subscriber service");
        assert!(
            logged
                .iter()
                .all(|r| r.node_key == "sub1" && r.operator.as_deref() == Some("alice"))
        );
        assert!(logged[0].action.contains(r#""key_set":true"#));
        for r in logged {
            let text = format!("{} {:?}", r.action, r.error);
            assert!(!text.contains(key) && !text.contains("0011\""), "{text}");
        }
    }

    #[tokio::test]
    async fn views_are_served_to_signed_in_users() {
        let h = harness(Duration::from_secs(60));
        let cookie = login(&h.app).await;

        let overview = body_text(send(&h.app, get("/api/v1/overview", Some(&cookie))).await).await;
        let overview: serde_json::Value = serde_json::from_str(&overview).unwrap();
        assert_eq!(overview["nodes"][0]["key"], "bs1");
        assert_eq!(overview["nodes"][0]["status"]["state"], "unknown");
        assert_eq!(overview["nodes"][0]["node_type"], "BaseStation");

        let node = send(&h.app, get("/api/v1/nodes/bs1", Some(&cookie))).await;
        assert_eq!(node.status(), StatusCode::OK);
        let node: serde_json::Value = serde_json::from_str(&body_text(node).await).unwrap();
        assert_eq!(node["summary"]["label"], "label-bs1");
        assert_eq!(node["capabilities"]["freshness"], "unknown");

        let calls = body_text(send(&h.app, get("/api/v1/calls", Some(&cookie))).await).await;
        let calls: serde_json::Value = serde_json::from_str(&calls).unwrap();
        assert_eq!(calls["calls"], serde_json::json!([]));

        assert_eq!(
            send(&h.app, get("/api/v1/nodes/nope", Some(&cookie))).await.status(),
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn history_is_read_with_validated_filters() {
        let h = harness(Duration::from_secs(60));
        let cookie = login(&h.app).await;
        let resp = send(
            &h.app,
            get(
                "/api/v1/history?nodes=list&node=bs1&no_node=1&types=list&type=command:ok&limit=5&offset=10&upto=9.2",
                Some(&cookie),
            ),
        )
        .await;
        assert_eq!(resp.status(), StatusCode::OK);
        let page: serde_json::Value = serde_json::from_str(&body_text(resp).await).unwrap();
        assert!(page["rows"].is_array() && page["head"]["event_seq"].is_number());
        {
            let queries = h.store.history_queries.lock().unwrap();
            let q = queries.last().unwrap();
            assert_eq!(q.nodes.as_ref().unwrap().keys, ["bs1"]);
            assert!(q.nodes.as_ref().unwrap().without_node);
            assert_eq!(q.types, Some(vec![("command".to_string(), "ok".to_string())]));
            assert_eq!((q.limit, q.offset, q.upto.unwrap().event_seq), (5, 10, 9));
        }

        for bad in ["/api/v1/history?limit=5000", "/api/v1/history?node=bs1", "/api/v1/history?select=1"] {
            assert_eq!(
                send(&h.app, get(bad, Some(&cookie))).await.status(),
                StatusCode::BAD_REQUEST,
                "{bad}"
            );
        }
        assert_eq!(
            h.store.history_queries.lock().unwrap().len(),
            1,
            "refused queries never reach the store"
        );
        assert_eq!(
            send(&h.app, get("/api/v1/history/facets", Some(&cookie))).await.status(),
            StatusCode::OK
        );
    }

    mod stream {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as WsMessage;
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;

        use super::*;

        type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

        async fn serve(h: &Harness) -> SocketAddr {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let app = h.app.clone().into_make_service_with_connect_info::<SocketAddr>();
            tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
            addr
        }

        async fn connect(addr: SocketAddr, cookie: Option<&str>, origin: &str) -> Result<Socket, tokio_tungstenite::tungstenite::Error> {
            let mut req = format!("ws://{addr}/api/v1/events").into_client_request().unwrap();
            req.headers_mut().insert(header::ORIGIN, origin.parse().unwrap());
            if let Some(cookie) = cookie {
                req.headers_mut().insert(header::COOKIE, cookie.parse().unwrap());
            }
            tokio_tungstenite::connect_async(req).await.map(|(socket, _)| socket)
        }

        async fn next_json(socket: &mut Socket) -> serde_json::Value {
            loop {
                let msg = tokio::time::timeout(Duration::from_secs(5), socket.next())
                    .await
                    .unwrap()
                    .unwrap()
                    .unwrap();
                match msg {
                    WsMessage::Text(t) => return serde_json::from_str(t.as_str()).unwrap(),
                    WsMessage::Close(frame) => return serde_json::json!({ "closed": frame.map(|f| f.reason.to_string()) }),
                    _ => {}
                }
            }
        }

        async fn subscribe(socket: &mut Socket, topics: &str) -> serde_json::Value {
            socket
                .send(WsMessage::Text(format!(r#"{{"subscribe":{topics}}}"#).into()))
                .await
                .unwrap();
            next_json(socket).await
        }

        #[tokio::test]
        async fn subscribed_events_are_streamed_until_logout() {
            let h = harness(Duration::from_secs(60));
            let addr = serve(&h).await;
            let origin = format!("http://{addr}");
            let cookie = login(&h.app).await;

            assert!(connect(addr, None, &origin).await.is_err(), "no session");
            assert!(connect(addr, Some(&cookie), "http://evil.example").await.is_err(), "cross-origin");

            let mut socket = connect(addr, Some(&cookie), &origin).await.unwrap();
            assert_eq!(subscribe(&mut socket, r#"["node:bs1"]"#).await["type"], "subscribed");
            h.core.open_session(Some("bs1"), "10.0.0.1:5000").unwrap();
            let msg = next_json(&mut socket).await;
            assert_eq!(msg["type"], "event");
            assert_eq!(msg["event"]["node"], "bs1");
            assert_eq!(msg["event"]["kind"], "node_connected");

            let logout = send(&h.app, post_json("/api/v1/auth/logout", "{}", Some(&cookie))).await;
            assert_eq!(logout.status(), StatusCode::NO_CONTENT);
            assert_eq!(subscribe(&mut socket, r#"["overview"]"#).await["closed"], "session ended");
        }

        #[tokio::test]
        async fn malformed_subscriptions_close_the_stream() {
            let h = harness(Duration::from_secs(60));
            let addr = serve(&h).await;
            let cookie = login(&h.app).await;
            let mut socket = connect(addr, Some(&cookie), &format!("http://{addr}")).await.unwrap();
            assert_eq!(
                subscribe(&mut socket, r#"["everything"]"#).await["closed"],
                "unknown topic 'everything'"
            );
        }
    }

    mod https {
        use std::path::Path;
        use std::process::Command;

        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        use super::*;

        fn openssl(dir: &Path, args: &[&str]) {
            let out = Command::new("openssl").current_dir(dir).args(args).output().unwrap();
            assert!(out.status.success(), "openssl {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        }

        /// A private CA and a `localhost` server certificate it signed, like infra_helper issues.
        fn issue_certificates(dir: &Path) {
            let ec = ["-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-384", "-nodes", "-sha384"];
            openssl(
                dir,
                &[
                    &["req", "-x509"],
                    &ec[..],
                    &["-keyout", "ca-key.pem", "-out", "ca-cert.pem", "-days", "1", "-subj", "/CN=test CA"],
                ]
                .concat(),
            );
            openssl(
                dir,
                &[
                    &["req", "-new"],
                    &ec[..],
                    &["-keyout", "webserver-key.pem", "-out", "web.csr", "-subj", "/CN=web"],
                ]
                .concat(),
            );
            std::fs::write(
                dir.join("web.ext"),
                "basicConstraints=critical,CA:FALSE\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:localhost\n",
            )
            .unwrap();
            openssl(
                dir,
                &[
                    "x509",
                    "-req",
                    "-in",
                    "web.csr",
                    "-CA",
                    "ca-cert.pem",
                    "-CAkey",
                    "ca-key.pem",
                    "-CAcreateserial",
                    "-days",
                    "1",
                    "-sha384",
                    "-extfile",
                    "web.ext",
                    "-out",
                    "webserver-cert.pem",
                ],
            );
        }

        async fn exchange<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(stream: &mut S, request: &str) -> String {
            stream.write_all(request.as_bytes()).await.unwrap();
            let mut response = Vec::new();
            let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut response))
                .await
                .unwrap();
            String::from_utf8_lossy(&response).into_owned()
        }

        #[tokio::test]
        async fn dashboard_is_served_over_tls_with_a_secure_cookie() {
            let dir = std::env::temp_dir().join(format!("control-https-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir(&dir).unwrap();
            issue_certificates(&dir);
            let path = |name: &str| dir.join(name).to_str().unwrap().to_string();

            let store = Arc::new(RecordingStore::default());
            let core = core_with(store, &[declared("bs1", NodeType::BaseStation)]);
            let users = WebUsers(BTreeMap::from([("alice".to_string(), hash_password("correct horse"))]));
            let auth = Arc::new(Auth::new(users, Duration::from_secs(60), Duration::from_secs(3600), true));
            let tls = tls::server_config(&load_server_tls(Some(&path("webserver-cert.pem")), Some(&path("webserver-key.pem"))).unwrap());
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            tokio::spawn(serve(
                tls::TlsListener::new(listener, tls),
                app(core, auth, &default_theme()),
                std::future::pending(),
            ));

            // Plain HTTP is refused, and does not hold up the TLS clients that follow.
            let mut plain = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let refused = exchange(&mut plain, "GET /login HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
            assert!(!refused.starts_with("HTTP/"), "{refused}");

            let mut roots = rustls::RootCertStore::empty();
            for cert in tetra_netcom::auth::load_ca_certificates(&path("ca-cert.pem")).unwrap() {
                roots.add(cert).unwrap();
            }
            let client = rustls::ClientConfig::builder().with_root_certificates(roots).with_no_client_auth();
            let connector = tokio_rustls::TlsConnector::from(Arc::new(client));
            let tcp = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let mut stream = connector.connect("localhost".try_into().unwrap(), tcp).await.unwrap();
            let body = r#"{"username":"alice","password":"correct horse"}"#;
            let response = exchange(
                &mut stream,
                &format!(
                    "POST /api/v1/auth/login HTTP/1.1\r\nHost: localhost:{port}\r\nOrigin: https://localhost:{port}\r\n\
                     Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                ),
            )
            .await;
            assert!(response.starts_with("HTTP/1.1 204"), "{response}");
            let cookie = response
                .lines()
                .find(|l| l.to_ascii_lowercase().starts_with("set-cookie:"))
                .unwrap();
            assert!(cookie.contains("; Secure"), "{cookie}");
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}
