use axum::extract::FromRequestParts;
use axum::http::header::AUTHORIZATION;
use axum::http::request::Parts;

use crate::error::AppError;
use crate::features::devices::repo::DeviceDoc;
use crate::state::AppState;
use crate::tokens::{hash_token, well_formed};

/// The hash of a well formed bearer token, whatever device it names. A missing or malformed
/// token is `unauthorized`.
pub struct BearerToken(pub String);

impl FromRequestParts<AppState> for BearerToken {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, _state: &AppState) -> Result<Self, Self::Rejection> {
        let token = parts
            .headers
            .get(AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .filter(|token| well_formed(token))
            .ok_or_else(AppError::unauthorized)?;
        Ok(BearerToken(hash_token(token)))
    }
}

/// The device behind the bearer token of a request, rate limited per device. A well formed token
/// that names no device is `device_unknown`.
pub struct AuthDevice(pub DeviceDoc);

impl FromRequestParts<AppState> for AuthDevice {
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let BearerToken(token_hash) = BearerToken::from_request_parts(parts, state).await?;
        let device = state.devices.by_token_hash(&token_hash).await?.ok_or_else(AppError::device_unknown)?;
        if !state.limits.device.allow(&device.id) {
            return Err(AppError::rate_limited("Slow down a little."));
        }
        Ok(AuthDevice(device))
    }
}
