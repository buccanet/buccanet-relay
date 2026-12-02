//! What a stream follows. Each room is checked with its token, then followed and caught up under
//! the room's lock, so no entry slips between the catch up and the live entries.

use buccanet_protocol::access::access_hash;
use buccanet_protocol::api::{ReadRoom, Subscribe, WatchRequest};
use buccanet_protocol::log::StreamRecord;

use crate::error::{AppError, AppResult};
use buccanet_protocol::mailbox::WatchMailbox;

use crate::features::joins::requests::watched_status;
use crate::features::log::reading::read;
use crate::features::mailboxes;
use crate::state::AppState;

/// Rooms and requests one subscription adds at most.
const SUBSCRIBE_MAX: usize = 200;

pub async fn subscribe(state: &AppState, stream_id: &str, input: Subscribe) -> AppResult<()> {
    if input.rooms.len() + input.requests.len() + input.mailboxes.len() > SUBSCRIBE_MAX {
        return Err(AppError::invalid("Follow at most 200 rooms and requests at once."));
    }
    for room in &input.rooms {
        follow_room(state, stream_id, room).await?;
    }
    for request in &input.requests {
        follow_request(state, stream_id, request).await?;
    }
    for mailbox in &input.mailboxes {
        follow_mailbox(state, stream_id, mailbox).await?;
    }
    Ok(())
}

async fn follow_room(state: &AppState, stream_id: &str, room: &ReadRoom) -> AppResult<()> {
    let _guard = state.lock_room(&room.room_id).await;
    let mut after = room.after;
    loop {
        let entries = read(state, &ReadRoom { after, ..room.clone() }).await?;
        let Some(last) = entries.last().map(|entry| entry.seq) else { break };
        for entry in entries {
            state.hub.send(stream_id, StreamRecord::Entry { room_id: room.room_id.clone(), entry });
        }
        after = last;
    }
    state.hub.follow_room(stream_id, &room.room_id, room.access.epoch, access_hash(&room.access.access));
    Ok(())
}

/// Follows a join request once its secret checks out, so only its requester hears the decision.
async fn follow_request(state: &AppState, stream_id: &str, request: &WatchRequest) -> AppResult<()> {
    watched_status(state, request).await?;
    state.hub.follow_request(stream_id, &request.request_id);
    if let Some(status) = watched_status(state, request).await? {
        state.hub.send(stream_id, StreamRecord::Request { request_id: request.request_id.clone(), status });
    }
    Ok(())
}

/// Follows a mailbox once its secret checks out: the letters waiting go first, under the
/// mailbox's lock, so none slips between them and the live ones.
async fn follow_mailbox(state: &AppState, stream_id: &str, watch: &WatchMailbox) -> AppResult<()> {
    let mailbox_id = buccanet_protocol::b64::encode(&watch.mailbox_id);
    let _guard = state.lock_room(&mailboxes::service::lock_key(&mailbox_id)).await;
    for record in mailboxes::service::follow(state, watch).await? {
        state.hub.send(stream_id, record);
    }
    state.hub.follow_mailbox(stream_id, &mailbox_id);
    Ok(())
}
