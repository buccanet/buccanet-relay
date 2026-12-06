use std::net::SocketAddr;
use std::path::PathBuf;

use axum::http::HeaderName;

use crate::features::keys::KeysSecret;

#[derive(Debug, Clone)]
pub struct Config {
    pub bind: SocketAddr,
    pub mongodb_uri: String,
    pub mongodb_db: String,
    /// Origin of the web app; invite links and CORS use it.
    pub public_origin: String,
    pub message_ttl_days: u64,
    /// Built web app served at `/` when set, so one origin hosts relay and web client.
    pub static_dir: Option<PathBuf>,
    /// Header holding the client address, set by the reverse proxy in front of the relay.
    pub client_ip_header: Option<HeaderName>,
    /// Seals the relay's private keys in the database (`features/keys`).
    pub keys_secret: KeysSecret,
    /// Where each report goes to the operator; without it reports are stored only.
    pub reports_email: Option<ReportsEmail>,
}

/// The Brevo compatible email API that sends each report to the operator (`features/reports`).
#[derive(Clone)]
pub struct ReportsEmail {
    /// The `POST /v3/smtp/email` endpoint, such as https://api.grantbridge.fr/v3/smtp/email.
    pub api_url: String,
    /// Sent in the `api-key` header.
    pub api_key: String,
    pub to: String,
    pub from: String,
}

impl std::fmt::Debug for ReportsEmail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReportsEmail")
            .field("api_url", &self.api_url)
            .field("to", &self.to)
            .field("from", &self.from)
            .finish_non_exhaustive()
    }
}

const REPORTS_EMAIL_VARS: [&str; 4] = ["REPORTS_EMAIL_API_URL", "REPORTS_EMAIL_API_KEY", "REPORTS_EMAIL_TO", "REPORTS_EMAIL_FROM"];

/// The reports email settings: all four variables, or none of them.
fn reports_email() -> Result<Option<ReportsEmail>, ConfigError> {
    if REPORTS_EMAIL_VARS.iter().all(|name| std::env::var(name).is_err()) {
        return Ok(None);
    }
    Ok(Some(ReportsEmail {
        api_url: required("REPORTS_EMAIL_API_URL")?,
        api_key: required("REPORTS_EMAIL_API_KEY")?,
        to: required("REPORTS_EMAIL_TO")?,
        from: required("REPORTS_EMAIL_FROM")?,
    }))
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("missing required env var {0}")]
    Missing(&'static str),
    #[error("env var {0} is not valid: {1}")]
    Invalid(&'static str, String),
}

fn required(name: &'static str) -> Result<String, ConfigError> {
    std::env::var(name).map_err(|_| ConfigError::Missing(name))
}

fn parsed<T: std::str::FromStr>(name: &'static str) -> Result<T, ConfigError> {
    let raw = required(name)?;
    raw.parse().map_err(|_| ConfigError::Invalid(name, raw))
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        let port: u16 = parsed("PORT")?;
        let host = std::env::var("BIND_HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
        let bind = format!("{host}:{port}").parse().map_err(|_| ConfigError::Invalid("BIND_HOST", host))?;
        Ok(Self {
            bind,
            mongodb_uri: required("MONGODB_URI")?,
            mongodb_db: required("MONGODB_DB")?,
            public_origin: required("PUBLIC_ORIGIN")?,
            message_ttl_days: parsed("MESSAGE_TTL_DAYS")?,
            static_dir: std::env::var("STATIC_DIR").ok().map(PathBuf::from),
            client_ip_header: match std::env::var("CLIENT_IP_HEADER") {
                Ok(name) => Some(HeaderName::try_from(name.as_str()).map_err(|_| ConfigError::Invalid("CLIENT_IP_HEADER", name))?),
                Err(_) => None,
            },
            keys_secret: KeysSecret::from_base64(&required("RELAY_KEYS_SECRET")?)
                .ok_or_else(|| ConfigError::Invalid("RELAY_KEYS_SECRET", "32 bytes in unpadded URL safe base64 expected".into()))?,
            reports_email: reports_email()?,
        })
    }
}
