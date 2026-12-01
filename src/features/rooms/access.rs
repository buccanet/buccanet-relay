//! A member's access to a room: the token of an epoch, checked against the hash the relay
//! holds for it. The relay learns that a member acts, never which one.

use buccanet_protocol::access::access_hash;
use buccanet_protocol::api::Access;

use crate::error::{AppError, AppResult};
use crate::features::rooms::repo::{EpochDoc, RoomDoc};
use crate::state::AppState;

/// The room and the epoch the token opens. A token that opens no epoch of the room gets the
/// answer a missing room gets.
pub async fn authorize(state: &AppState, room_id: &str, access: &Access) -> AppResult<(RoomDoc, EpochDoc)> {
    let room = state.rooms.by_id(room_id).await?.ok_or_else(|| AppError::not_found("This room"))?;
    let epoch = state.rooms.epoch(room_id, access.epoch).await?.ok_or_else(|| AppError::not_found("This room"))?;
    if epoch.access_hash != access_hash(&access.access) {
        return Err(AppError::not_found("This room"));
    }
    Ok((room, epoch))
}

/// The room, for a token of its current epoch: what posting and inviting require.
pub async fn authorize_current(state: &AppState, room_id: &str, access: &Access) -> AppResult<RoomDoc> {
    let (room, epoch) = authorize(state, room_id, access).await?;
    if epoch.epoch != room.epoch {
        return Err(AppError::stale_epoch(room.epoch as u64));
    }
    Ok(room)
}
