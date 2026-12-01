//! Rooms: created and read with no device token. A member proves itself with the epoch's access
//! token, an admin with a signature of its admin key.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use buccanet_protocol::admin_auth::Signed;
use buccanet_protocol::api::{Accepted, Access, CreateRoom, InviteCreated, PostMessage, ReadRoom, RoomCreated, RoomView, Sync, SyncPage};
use buccanet_protocol::log::LogEntry;
use serde_json::Value;

use super::ApiJson;
use crate::client_addr::ClientAddr;
use crate::error::{AppError, AppResult};
use crate::features::admin;
use crate::features::joins::invites;
use crate::features::log::{posting, reading};
use crate::features::rooms::access::authorize;
use crate::features::rooms::service;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/rooms", post(create))
        .route("/rooms/{room_id}/view", post(view))
        .route("/rooms/{room_id}/messages", post(post_message))
        .route("/rooms/{room_id}/log", post(log))
        .route("/rooms/{room_id}/invites", post(create_invite))
        .route("/rooms/{room_id}/admin", post(act))
        .route("/sync", post(sync))
}

fn paced(state: &AppState, client: &str) -> AppResult<()> {
    match state.limits.member.allow(client) {
        true => Ok(()),
        false => Err(AppError::rate_limited("Too many requests from this address. Slow down a little.")),
    }
}

async fn create(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    ApiJson(input): ApiJson<CreateRoom>,
) -> AppResult<(StatusCode, Json<RoomCreated>)> {
    if !state.limits.create.allow(&client) {
        return Err(AppError::rate_limited("Too many new rooms from this address."));
    }
    Ok((StatusCode::CREATED, Json(service::create(&state, input).await?)))
}

async fn view(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    Path(room_id): Path<String>,
    ApiJson(access): ApiJson<Access>,
) -> AppResult<Json<RoomView>> {
    paced(&state, &client)?;
    let (room, _) = authorize(&state, &room_id, &access).await?;
    Ok(Json(service::view(&room)))
}

async fn post_message(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    Path(room_id): Path<String>,
    ApiJson(input): ApiJson<PostMessage>,
) -> AppResult<(StatusCode, Json<Accepted>)> {
    Ok((StatusCode::CREATED, Json(posting::post(&state, &room_id, &client, input).await?)))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReadLog {
    #[serde(flatten)]
    access: Access,
    after: u64,
}

async fn log(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    Path(room_id): Path<String>,
    ApiJson(input): ApiJson<ReadLog>,
) -> AppResult<Json<Vec<LogEntry>>> {
    paced(&state, &client)?;
    Ok(Json(reading::read(&state, &ReadRoom { room_id, access: input.access, after: input.after }).await?))
}

async fn sync(State(state): State<AppState>, ClientAddr(client): ClientAddr, ApiJson(input): ApiJson<Sync>) -> AppResult<Json<SyncPage>> {
    paced(&state, &client)?;
    Ok(Json(reading::sync(&state, input).await?))
}

async fn create_invite(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    Path(room_id): Path<String>,
    ApiJson(access): ApiJson<Access>,
) -> AppResult<(StatusCode, Json<InviteCreated>)> {
    paced(&state, &client)?;
    Ok((StatusCode::CREATED, Json(invites::create(&state, &room_id, &access).await?)))
}

async fn act(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    Path(room_id): Path<String>,
    ApiJson(signed): ApiJson<Signed>,
) -> AppResult<Json<Value>> {
    paced(&state, &client)?;
    Ok(Json(admin::act(&state, &room_id, signed).await?))
}
