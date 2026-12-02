//! `POST /signals`: every id travels in the body, so no access log names the room, and no
//! device token goes with it.

use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use buccanet_protocol::api::PostSignal;

use super::ApiJson;
use crate::client_addr::ClientAddr;
use crate::error::AppResult;
use crate::features::signals;
use crate::state::AppState;

pub fn routes() -> Router<AppState> {
    Router::new().route("/signals", post(post_signal))
}

async fn post_signal(
    State(state): State<AppState>,
    ClientAddr(client): ClientAddr,
    ApiJson(input): ApiJson<PostSignal>,
) -> AppResult<StatusCode> {
    signals::post(&state, &client, input)?;
    Ok(StatusCode::ACCEPTED)
}
