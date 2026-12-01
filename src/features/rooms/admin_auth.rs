//! Admin requests: signed with one of the room's admin keys, for the room's current epoch, with
//! a nonce the room has not seen.

use buccanet_protocol::admin_auth::{NONCE_BYTES, Signed};
use buccanet_protocol::api::AdminAction;

use crate::error::{AppError, AppResult};
use crate::features::rooms::repo::RoomDoc;
use crate::state::AppState;

/// The room and the action of a signed admin request that checks out.
pub async fn authorize(state: &AppState, room_id: &str, signed: &Signed) -> AppResult<(RoomDoc, AdminAction)> {
    let room = state.rooms.by_id(room_id).await?.ok_or_else(|| AppError::not_found("This room"))?;
    if !room.is_admin_key(&signed.admin.key) || signed.check(room_id).is_err() {
        return Err(AppError::forbidden("Only a room admin can do this."));
    }
    if signed.admin.epoch != room.epoch as u64 {
        return Err(AppError::stale_epoch(room.epoch as u64));
    }
    if signed.admin.nonce.len() != NONCE_BYTES || !state.rooms.use_nonce(room_id, signed.admin.epoch, &signed.admin.nonce).await? {
        return Err(AppError::forbidden("This admin request was already used."));
    }
    let action = serde_json::from_str(&signed.payload).map_err(|error| AppError::invalid(format!("admin request: {error}")))?;
    Ok((room, action))
}
