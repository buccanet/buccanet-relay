//! Live streams: `POST /stream` opens one for the rooms and requests in its body, and
//! `POST /stream/:id/subscribe` adds more, such as a room's next epoch, without reconnecting.

use std::convert::Infallible;
use std::time::Duration;

use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::routing::post;
use buccanet_protocol::api::Subscribe;
use buccanet_protocol::log::StreamRecord;
use futures::Stream;

use super::ApiJson;
use crate::auth::AuthDevice;
use crate::error::{AppError, AppResult};
use crate::features::delivery::streams::subscribe;
use crate::state::AppState;

const HEARTBEAT: Duration = Duration::from_secs(25);

pub fn routes() -> Router<AppState> {
    Router::new().route("/stream", post(open)).route("/stream/{stream_id}/subscribe", post(add))
}

async fn open(
    State(state): State<AppState>,
    AuthDevice(device): AuthDevice,
    ApiJson(input): ApiJson<Subscribe>,
) -> AppResult<Sse<impl Stream<Item = Result<Event, Infallible>>>> {
    let (slot, mut records) = state.hub.open(&device.id).ok_or_else(AppError::too_many_streams)?;
    state.hub.send(&slot.stream_id, StreamRecord::Opened { stream_id: slot.stream_id.clone() });
    subscribe(&state, &slot.stream_id, input).await?;
    let events = async_stream::stream! {
        let _slot = slot;
        while let Some(record) = records.recv().await {
            let data = serde_json::to_string(&record).expect("stream records serialize");
            yield Ok(Event::default().data(data));
        }
    };
    Ok(Sse::new(events).keep_alive(KeepAlive::new().interval(HEARTBEAT)))
}

async fn add(
    State(state): State<AppState>,
    AuthDevice(device): AuthDevice,
    Path(stream_id): Path<String>,
    ApiJson(input): ApiJson<Subscribe>,
) -> AppResult<StatusCode> {
    if !state.hub.owns(&stream_id, &device.id) {
        return Err(AppError::not_found("This stream"));
    }
    subscribe(&state, &stream_id, input).await?;
    Ok(StatusCode::NO_CONTENT)
}
