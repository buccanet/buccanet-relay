//! The wake handle routes. Ids travel in the body, so no access log names a room or a mailbox,
//! and no device token goes with them.

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use buccanet_protocol::wake::{DeleteWake, RegisterMailboxWake, RegisterRoomWake};

use super::ApiJson;
use crate::client_addr::ClientAddr;
use crate::error::AppResult;
use crate::features::wakes::service;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new().route("/wakes/room", post(room)).route("/wakes/mailbox", post(mailbox)).route("/wakes/delete", post(delete))
}

async fn room(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    ApiJson(input): ApiJson<RegisterRoomWake>,
) -> AppResult<StatusCode> {
    service::register_room(&state, &client, input).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn mailbox(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    ApiJson(input): ApiJson<RegisterMailboxWake>,
) -> AppResult<StatusCode> {
    service::register_mailbox(&state, &client, input).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    ApiJson(input): ApiJson<DeleteWake>,
) -> AppResult<StatusCode> {
    service::delete(&state, &client, input).await?;
    Ok(StatusCode::NO_CONTENT)
}
