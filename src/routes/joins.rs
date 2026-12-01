//! Invite previews, sealed join requests and their status. None takes a device token, so the
//! relay cannot tell which device asks to join which room.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use buccanet_protocol::api::{InvitePreview, JoinRequested, ListingView, RequestJoin, RequestSecret, RequestStatus};

use super::ApiJson;
use crate::client_addr::ClientAddr;
use crate::error::{AppError, AppResult};
use crate::features::joins::{invites, requests};
use crate::features::listings::service as listings;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/invites/{token}", get(preview))
        .route("/invites/{token}/requests", post(request_through_invite))
        .route("/listings/{slug}", get(listing))
        .route("/listings/{slug}/requests", post(request_through_listing))
        .route("/requests/{request_id}", post(status))
}

fn looked_up(state: &AppState, client: &str) -> AppResult<()> {
    match state.limits.preview.allow(client) {
        true => Ok(()),
        false => Err(AppError::rate_limited("Too many lookups from this address.")),
    }
}

fn asked(state: &AppState, client: &str) -> AppResult<()> {
    match state.limits.join.allow(client) {
        true => Ok(()),
        false => Err(AppError::rate_limited("Too many join requests from this address.")),
    }
}

async fn preview(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    Path(token): Path<String>,
) -> AppResult<Json<InvitePreview>> {
    looked_up(&state, &client)?;
    Ok(Json(invites::preview(&state, &token).await?))
}

async fn listing(State(state): State<AppState>, ClientAddr(client): ClientAddr, Path(slug): Path<String>) -> AppResult<Json<ListingView>> {
    looked_up(&state, &client)?;
    Ok(Json(listings::show(&state, &slug).await?))
}

async fn request_through_invite(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    Path(token): Path<String>,
    ApiJson(input): ApiJson<RequestJoin>,
) -> AppResult<(StatusCode, Json<JoinRequested>)> {
    asked(&state, &client)?;
    Ok((StatusCode::CREATED, Json(requests::through_invite(&state, &token, input).await?)))
}

async fn request_through_listing(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    Path(slug): Path<String>,
    ApiJson(input): ApiJson<RequestJoin>,
) -> AppResult<(StatusCode, Json<JoinRequested>)> {
    asked(&state, &client)?;
    Ok((StatusCode::CREATED, Json(listings::request(&state, &slug, input).await?)))
}

async fn status(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    Path(request_id): Path<String>,
    ApiJson(input): ApiJson<RequestSecret>,
) -> AppResult<Json<RequestStatus>> {
    looked_up(&state, &client)?;
    Ok(Json(requests::read_status(&state, &request_id, &input).await?))
}
