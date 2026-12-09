//! The client of the push gateway: `POST {url}` with the relay's bearer token and a batch of
//! sealed handles, answered with the handles whose push token is gone. The batch carries no room,
//! mailbox or request.

use std::time::Duration;

use buccanet_protocol::wake::{WakeBatch, WakeOutcome};

use crate::config::WakeGatewaySettings;

const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, thiserror::Error)]
pub enum GatewayError {
    #[error("the push gateway could not be reached: {0}")]
    Network(#[from] reqwest::Error),
    #[error("the push gateway answered {0}")]
    Refused(u16),
}

pub struct WakeGateway {
    http: reqwest::Client,
    settings: WakeGatewaySettings,
}

impl WakeGateway {
    pub fn new(settings: WakeGatewaySettings) -> Self {
        let http = reqwest::Client::builder().timeout(TIMEOUT).build().expect("the HTTP client always builds");
        Self { http, settings }
    }

    /// The key devices seal their handles to.
    pub fn public_key(&self) -> &[u8] {
        &self.settings.public_key
    }

    pub async fn wake(&self, batch: &WakeBatch) -> Result<WakeOutcome, GatewayError> {
        let response = self.http.post(&self.settings.url).bearer_auth(&self.settings.token).json(batch).send().await?;
        let status = response.status();
        if !status.is_success() {
            return Err(GatewayError::Refused(status.as_u16()));
        }
        Ok(response.json().await?)
    }
}
