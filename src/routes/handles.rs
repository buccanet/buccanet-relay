//! The friend name routes. The id travels in the body, so no access log holds it, and no device
//! token goes with them.

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use buccanet_protocol::handle::{ClaimHandle, CreateHandle, HandleClaimed, HandleCreated};

use super::ApiJson;
use crate::client_addr::ClientAddr;
use crate::error::AppResult;
use crate::features::handles::service;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new().route("/handles", post(create)).route("/handles/claim", post(claim))
}

async fn create(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    ApiJson(input): ApiJson<CreateHandle>,
) -> AppResult<(StatusCode, Json<HandleCreated>)> {
    Ok((StatusCode::CREATED, Json(service::create(&state, &client, input).await?)))
}

async fn claim(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    ApiJson(input): ApiJson<ClaimHandle>,
) -> AppResult<Json<HandleClaimed>> {
    Ok(Json(service::claim(&state, &client, input).await?))
}
