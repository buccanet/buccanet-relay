//! Reading a room's log: one epoch at a time, with that epoch's token, from one room or many.

use axum::http::StatusCode;
use buccanet_protocol::api::{ReadRoom, RoomPage, Sync, SyncPage, codes};
use buccanet_protocol::log::LogEntry;

use crate::error::{AppError, AppResult};
use crate::features::rooms::access::authorize;
use crate::state::AppState;

/// Rooms one sync reads at most.
const SYNC_ROOMS_MAX: usize = 100;

/// The entries of the epoch the token opens, after `after`. An epoch that ended and lost its
/// closing commit to the retention period is gone: the member asks to join again.
pub async fn read(state: &AppState, read: &ReadRoom) -> AppResult<Vec<LogEntry>> {
    let (room, epoch) = authorize(state, &read.room_id, &read.access).await?;
    let entries = state.log.epoch_after(&room.id, read.access.epoch, read.after).await?;
    let ended = epoch.epoch < room.epoch;
    if entries.is_empty() && ended && !state.log.has_commit(&room.id, read.access.epoch).await? {
        return Err(AppError::new(StatusCode::GONE, codes::GONE_EPOCH, "This part of the room expired. Ask to join the room again."));
    }
    Ok(entries)
}

pub async fn sync(state: &AppState, input: Sync) -> AppResult<SyncPage> {
    if input.rooms.len() > SYNC_ROOMS_MAX {
        return Err(AppError::invalid("Sync at most 100 rooms at once."));
    }
    let mut rooms = Vec::with_capacity(input.rooms.len());
    for room in &input.rooms {
        let page = match read(state, room).await {
            Ok(entries) => RoomPage { room_id: room.room_id.clone(), entries, gone: false },
            Err(error) if error.code == codes::GONE_EPOCH => RoomPage { room_id: room.room_id.clone(), entries: Vec::new(), gone: true },
            Err(error) if error.code == codes::NOT_FOUND => continue,
            Err(error) => return Err(error),
        };
        rooms.push(page);
    }
    Ok(SyncPage { rooms })
}
