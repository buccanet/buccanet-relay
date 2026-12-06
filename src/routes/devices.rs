//! Devices, their deletion, the relay's keys, and day credentials.

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use buccanet_protocol::api::{CredentialIssued, DeviceRegistered, IssueCredential, RegisterDevice, RelayInfo, features};
use buccanet_protocol::certificate::DeviceCertificate;
use mongodb::bson::DateTime;

use super::ApiJson;
use crate::auth::{AuthDevice, BearerToken};
use crate::client_addr::ClientAddr;
use crate::error::{AppError, AppResult};
use crate::features::credentials::service::{LIMITS, issue};
use crate::features::devices::repo::DeviceDoc;
use crate::features::devices::service;
use crate::state::AppState;
use crate::tokens::{hash_token, new_token};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/relay", get(relay))
        .route("/devices", post(register))
        .route("/devices/me/certificate", get(certificate))
        .route("/devices/me/delete", post(delete))
        .route("/credentials", post(credential))
}

async fn relay(State(state): State<AppState>) -> Json<RelayInfo> {
    Json(RelayInfo {
        certificate_key: state.keys.certificate_public.clone(),
        credential_key: state.keys.issuer_public.to_bytes(),
        limits: LIMITS,
        features: [features::SIGNALS, features::MAILBOXES, features::HANDLES, features::DELETION, features::REPORTS]
            .map(str::to_string)
            .to_vec(),
    })
}

fn certify(state: &AppState, device: &DeviceDoc) -> AppResult<DeviceCertificate> {
    DeviceCertificate::issue(&state.keys.certificate_private, &device.id, &device.public_key)
        .map_err(|_| AppError::invalid("The device key cannot be certified."))
}

async fn register(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    ApiJson(input): ApiJson<RegisterDevice>,
) -> AppResult<(StatusCode, Json<DeviceRegistered>)> {
    if !state.limits.register.allow(&client) {
        return Err(AppError::rate_limited("Too many new devices from this address."));
    }
    if input.public_key.len() != 32 {
        return Err(AppError::invalid("publicKey must be an Ed25519 public key."));
    }
    let token = new_token();
    let device = DeviceDoc {
        id: uuid::Uuid::new_v4().to_string(),
        public_key: input.public_key,
        token_hash: hash_token(&token),
        created_at: DateTime::now(),
    };
    state.devices.insert(&device).await?;
    let certificate = certify(&state, &device)?;
    Ok((StatusCode::CREATED, Json(DeviceRegistered { device_id: device.id, token, certificate })))
}

async fn certificate(State(state): State<AppState>, AuthDevice(device): AuthDevice) -> AppResult<Json<DeviceCertificate>> {
    Ok(Json(certify(&state, &device)?))
}

/// Deletes the device the token names; the token names nothing afterwards, and asking again succeeds.
async fn delete(State(state): State<AppState>, BearerToken(token_hash): BearerToken) -> AppResult<StatusCode> {
    service::delete(&state, &token_hash).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn credential(
    State(state): State<AppState>,
    AuthDevice(device): AuthDevice,
    ApiJson(input): ApiJson<IssueCredential>,
) -> AppResult<Json<CredentialIssued>> {
    Ok(Json(issue(&state, &device, input).await?))
}
