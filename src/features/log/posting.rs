//! Application messages: sealed by a member holding the epoch's access token, counted against
//! the room's pace and each device's pace through anonymous credential presentations.

use axum::http::StatusCode;
use buccanet_protocol::api::{Accepted, PostMessage, codes};
use buccanet_protocol::framing::read_framing;
use buccanet_protocol::log::{LogBody, MessageKind};

use crate::error::{AppError, AppResult};
use crate::features::credentials::service::{posting, presentations_for, spend};
use crate::features::log::appending::Appender;
use crate::features::rooms::access::authorize_current;
use crate::features::rooms::policy::{epoch_matches, post_limit};
use crate::features::rooms::repo::RoomDoc;
use crate::state::AppState;

const MAX_CLIENT_ID_LEN: usize = 100;
/// Largest sealed message: a history share of 64 KB with its MLS framing fits.
const MAX_MESSAGE_BYTES: usize = 100 * 1024;

/// Checks the request alone, before the room is read.
fn check_input(input: &PostMessage) -> AppResult<()> {
    if input.client_message_id.is_empty() || input.client_message_id.len() > MAX_CLIENT_ID_LEN {
        return Err(AppError::invalid("clientMessageId must be 1 to 100 characters."));
    }
    if input.mls_message.len() > MAX_MESSAGE_BYTES {
        return Err(AppError::invalid("This message is too large."));
    }
    if input.stale_tag.len() != 32 {
        return Err(AppError::invalid("staleTag is 32 bytes."));
    }
    if input.presentations.len() != presentations_for(input.mls_message.len()) {
        return Err(AppError::invalid("A message spends one presentation per started 16 KB."));
    }
    Ok(())
}

/// Checks the sealed message against the room: an application message of its current epoch.
fn check_framing(room: &RoomDoc, mls_message: &[u8]) -> AppResult<()> {
    let framing = read_framing(mls_message).map_err(|error| AppError::invalid(error.to_string()))?;
    if framing.group_id != room.group_id {
        return Err(AppError::invalid("This message belongs to another group."));
    }
    if framing.kind == MessageKind::Commit {
        return Err(AppError::invalid("Commits go through the room's admin route."));
    }
    if !epoch_matches(room.epoch as u64, framing.epoch) {
        return Err(AppError::stale_epoch(room.epoch as u64));
    }
    Ok(())
}

pub async fn post(state: &AppState, room_id: &str, client: &str, input: PostMessage) -> AppResult<Accepted> {
    check_input(&input)?;
    if !state.limits.room.allow(room_id) {
        return Err(AppError::rate_limited("This room is receiving too many messages. Slow down a little."));
    }
    if !state.limits.post_address.allow(client) {
        return Err(AppError::rate_limited("Too many messages from this address. Slow down a little."));
    }
    let room = authorize_current(state, room_id, &input.access).await?;
    check_framing(&room, &input.mls_message)?;
    let spending = posting(room_id, input.minute, post_limit(room.listed), input.media && !room.listed)?;
    for presentation in &input.presentations {
        spend(state, presentation, &spending).await?;
    }
    let mut log = Appender::lock(state, room_id).await?;
    if let Some(existing) = state.log.by_client_id(room_id, &input.client_message_id).await? {
        return Ok(Accepted { seq: existing.seq, epoch: existing.epoch });
    }
    check_framing(log.room(), &input.mls_message)?;
    if !state.log.use_stale_tag(room_id, log.room().epoch, &input.stale_tag).await? {
        return Err(AppError::new(
            StatusCode::CONFLICT,
            codes::STALE_STATE,
            "This copy of the device is out of date: another copy already sent from it. Use the device's current state.",
        ));
    }
    let body = LogBody::Message { kind: MessageKind::Application, mls_message: input.mls_message, next_access_hash: None };
    let entry = log.push_post(body, input.client_message_id, input.quiet).await?;
    log.publish();
    Ok(Accepted { seq: entry.seq, epoch: entry.epoch })
}
