//! `POST /reports`: a device reports a person to the relay's operator.

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use buccanet_protocol::report::{FileReport, ReportFiled};

use super::ApiJson;
use crate::auth::AuthDevice;
use crate::error::AppResult;
use crate::features::reports::service;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new().route("/reports", post(file))
}

async fn file(
    State(state): State<AppState>,
    AuthDevice(device): AuthDevice,
    ApiJson(input): ApiJson<FileReport>,
) -> AppResult<(StatusCode, Json<ReportFiled>)> {
    Ok((StatusCode::CREATED, Json(service::file(&state, &device, input).await?)))
}
