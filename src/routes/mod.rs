//! Transport only: routing, extraction, security headers and CORS.

mod devices;
mod handles;
mod joins;
mod mailboxes;
mod reports;
mod rooms;
mod signals;
mod stream;
mod wakes;

use axum::Router;
use axum::extract::rejection::JsonRejection;
use axum::extract::{DefaultBodyLimit, FromRequest};
use axum::http::Method;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, HeaderName, HeaderValue};
use axum::routing::{any, get};
use tower_http::cors::CorsLayer;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::SetResponseHeaderLayer;

use crate::config::Config;
use crate::error::AppError;
use crate::state::AppState;

const BODY_LIMIT_BYTES: usize = 256 * 1024;

/// The web app served from this origin loads its scripts, styles, fonts and WebAssembly from
/// the origin only. Images, videos and voice messages also come from `blob:` URLs: they arrive
/// sealed and the app shows or plays each decrypted one through an object URL. Cloudflare Web
/// Analytics, which the edge injects in front of the public relay, loads its beacon from
/// static.cloudflareinsights.com and reports to cloudflareinsights.com; the owner allows it for now.
/// The AI Connect client of the web app (@tensorpass/aiconnect 0.1.25) sends its site key's beacons
/// to plan.tensorpass.app, and reaches the TensorPass app for Android on the loopback ports 47760
/// to 47769, which its landing on the home page needs.
const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; \
    script-src 'self' 'wasm-unsafe-eval' https://static.cloudflareinsights.com; style-src 'self'; \
    font-src 'self'; img-src 'self' data: blob:; media-src 'self' blob:; \
    connect-src 'self' https://cloudflareinsights.com https://plan.tensorpass.app \
    ws://127.0.0.1:47760 ws://127.0.0.1:47761 ws://127.0.0.1:47762 ws://127.0.0.1:47763 ws://127.0.0.1:47764 \
    ws://127.0.0.1:47765 ws://127.0.0.1:47766 ws://127.0.0.1:47767 ws://127.0.0.1:47768 ws://127.0.0.1:47769; \
    object-src 'none'; base-uri 'none'; frame-ancestors 'none'; form-action 'self'";

/// JSON body whose rejection is a regular `{error, message}` answer.
#[derive(FromRequest)]
#[from_request(via(axum::Json), rejection(AppError))]
pub struct ApiJson<T>(pub T);

impl From<JsonRejection> for AppError {
    fn from(rejection: JsonRejection) -> Self {
        AppError::invalid(rejection.body_text())
    }
}

pub fn router(state: AppState, config: &Config) -> Router {
    let api = Router::new()
        .merge(devices::routes())
        .merge(rooms::routes())
        .merge(joins::routes())
        .merge(stream::routes())
        .merge(signals::routes())
        .merge(mailboxes::routes())
        .merge(handles::routes())
        .merge(reports::routes())
        .merge(wakes::routes())
        .fallback(|| async { AppError::not_found("This route") })
        .layer(axum::middleware::from_fn(crate::revision::require_revision))
        .layer(DefaultBodyLimit::max(BODY_LIMIT_BYTES))
        .layer(cors(config));
    let app = Router::new()
        .nest(buccanet_protocol::API_PREFIX, api)
        .route("/api/v1/{*rest}", any(upgrade_required))
        .route("/healthz", get(|| async { "ok" }))
        .with_state(state);
    let app = match &config.static_dir {
        Some(dir) => app.fallback_service(ServeDir::new(dir).fallback(ServeFile::new(dir.join("index.html")))),
        None => app,
    };
    security_headers(app)
}

/// A client of protocol v1, which this relay no longer speaks: it is told to update.
async fn upgrade_required() -> AppError {
    AppError::new(
        axum::http::StatusCode::GONE,
        buccanet_protocol::api::codes::UPGRADE_REQUIRED,
        "This relay runs Buccanet protocol v2. Update Buccanet: npm install -g buccanet@latest, then join your rooms again from new invites.",
    )
}

fn cors(config: &Config) -> CorsLayer {
    let origin = HeaderValue::from_str(&config.public_origin).expect("PUBLIC_ORIGIN is a valid header value");
    CorsLayer::new().allow_origin(origin).allow_methods([Method::GET, Method::POST]).allow_headers([
        AUTHORIZATION,
        CONTENT_TYPE,
        HeaderName::from_static(buccanet_protocol::REVISION_HEADER),
    ])
}

fn security_headers(app: Router) -> Router {
    let headers = [
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "strict-origin-when-cross-origin"),
        ("x-frame-options", "DENY"),
        ("cross-origin-opener-policy", "same-origin"),
        ("content-security-policy", CONTENT_SECURITY_POLICY),
        ("strict-transport-security", "max-age=63072000; includeSubDomains"),
    ];
    headers.into_iter().fold(app, |app, (name, value)| {
        app.layer(SetResponseHeaderLayer::if_not_present(HeaderName::from_static(name), HeaderValue::from_static(value)))
    })
}
