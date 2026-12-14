//! Static files of the dashboard, embedded in the binary, and the two HTML pages, rendered once
//! at startup with the selected theme.

use axum::body::Bytes;
use axum::http::header;
use axum::response::{IntoResponse, Response};

use super::theme::Theme;

pub struct Asset {
    pub path: &'static str,
    pub content_type: &'static str,
    pub body: &'static [u8],
    /// Served without a session: only what the login page needs.
    pub public: bool,
}

impl Asset {
    pub fn response(&self) -> Response {
        ([(header::CONTENT_TYPE, self.content_type)], self.body).into_response()
    }
}

pub const HTML: &str = "text/html; charset=utf-8";
const JS: &str = "text/javascript; charset=utf-8";
const CSS: &str = "text/css; charset=utf-8";

macro_rules! asset {
    ($path:literal, $file:literal, $type:expr, $public:expr) => {
        Asset {
            path: $path,
            content_type: $type,
            body: include_bytes!(concat!("static/", $file)),
            public: $public,
        }
    };
}

pub const ASSETS: &[Asset] = &[
    asset!("/assets/login.js", "login.js", JS, true),
    asset!("/assets/base.css", "base.css", CSS, true),
    asset!("/assets/app.js", "app.js", JS, false),
    asset!("/assets/api.js", "api.js", JS, false),
    asset!("/assets/router.js", "router.js", JS, false),
    asset!("/assets/store.js", "store.js", JS, false),
    asset!("/assets/components/dom.js", "components/dom.js", JS, false),
    asset!("/assets/components/freshness.js", "components/freshness.js", JS, false),
    asset!("/assets/components/format.js", "components/format.js", JS, false),
    asset!("/assets/components/health.js", "components/health.js", JS, false),
    asset!("/assets/components/network_status.js", "components/network_status.js", JS, false),
    asset!("/assets/components/table.js", "components/table.js", JS, false),
    asset!("/assets/components/node_header.js", "components/node_header.js", JS, false),
    asset!("/assets/components/connectivity.js", "components/connectivity.js", JS, false),
    asset!("/assets/components/graph.js", "components/graph.js", JS, false),
    asset!("/assets/components/event_summary.js", "components/event_summary.js", JS, false),
    asset!("/assets/components/provisioning.js", "components/provisioning.js", JS, false),
    asset!("/assets/views/registry.js", "views/registry.js", JS, false),
    asset!("/assets/views/overview.js", "views/overview.js", JS, false),
    asset!("/assets/views/node.js", "views/node.js", JS, false),
    asset!("/assets/views/base_station.js", "views/base_station.js", JS, false),
    asset!("/assets/views/subscriber_service.js", "views/subscriber_service.js", JS, false),
    asset!("/assets/views/network_core.js", "views/network_core.js", JS, false),
    asset!("/assets/views/generic.js", "views/generic.js", JS, false),
    asset!("/assets/views/history.js", "views/history.js", JS, false),
    asset!("/assets/views/calls.js", "views/calls.js", JS, false),
    asset!("/assets/views/provisioning.js", "views/provisioning.js", JS, false),
];

pub const LOGIN_PAGE: &str = include_str!("static/login.html");
pub const APP_PAGE: &str = include_str!("static/index.html");

/// Fill a page template's theme placeholders. The inserted markup is built only from validated
/// theme paths (see `theme::check_path`).
pub fn render_page(template: &str, theme: &Theme) -> Bytes {
    Bytes::from(
        template
            .replace("<!--theme:head-->", &theme.head_html())
            .replace("<!--theme:logo-->", &theme.logo_html()),
    )
}
