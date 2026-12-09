//! The sealed mailbox routes. Ids travel in the body, so no access log names a mailbox, and no
//! device token goes with them.

use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use buccanet_protocol::mailbox::{CreateMailbox, DeleteLetters, PostLetter, WaitingLetters, WatchMailbox};

use super::ApiJson;
use crate::client_addr::ClientAddr;
use crate::error::AppResult;
use crate::features::mailboxes::service;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/mailboxes", post(create))
        .route("/mailboxes/delete", post(delete_mailbox))
        .route("/mailboxes/letters", post(waiting))
        .route("/letters", post(post_letter))
        .route("/letters/delete", post(delete_letters))
}

async fn create(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    ApiJson(input): ApiJson<CreateMailbox>,
) -> AppResult<StatusCode> {
    service::create(&state, &client, input).await?;
    Ok(StatusCode::CREATED)
}

async fn post_letter(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    ApiJson(input): ApiJson<PostLetter>,
) -> AppResult<StatusCode> {
    service::post_letter(&state, &client, input).await?;
    Ok(StatusCode::ACCEPTED)
}

async fn delete_letters(State(state): State<AppState>, ApiJson(input): ApiJson<DeleteLetters>) -> AppResult<StatusCode> {
    service::delete_letters(&state, input).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_mailbox(State(state): State<AppState>, ApiJson(input): ApiJson<WatchMailbox>) -> AppResult<StatusCode> {
    service::delete_mailbox(&state, input).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn waiting(State(state): State<AppState>, ApiJson(input): ApiJson<WatchMailbox>) -> AppResult<Json<WaitingLetters>> {
    Ok(Json(service::waiting(&state, &input).await?))
}
