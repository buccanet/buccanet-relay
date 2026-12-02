//! Signals: sealed typing, read positions and presence for the members of a room whose stream is
//! open (`buccanet_protocol::signal`). The relay checks their size and pace, hands them to the
//! streams of the room's epoch that showed the sender's token, and keeps nothing.

use buccanet_protocol::access::access_hash;
use buccanet_protocol::api::PostSignal;
use buccanet_protocol::signal::SEALED_SIGNAL_MAX;

use crate::error::{AppError, AppResult};
use crate::state::AppState;

/// Forwards a signal. The answer is the same whether anyone heard it, so it never tells who is online.
pub fn post(state: &AppState, client: &str, input: PostSignal) -> AppResult<()> {
    if input.sealed.is_empty() || input.sealed.len() > SEALED_SIGNAL_MAX {
        return Err(AppError::invalid(format!("A signal is 1 to {SEALED_SIGNAL_MAX} sealed bytes.")));
    }
    if !state.limits.signal_room.allow(&input.room_id) {
        return Err(AppError::rate_limited("This room is receiving too many signals. Slow down a little."));
    }
    if !state.limits.signal_address.allow(client) {
        return Err(AppError::rate_limited("Too many signals from this address. Slow down a little."));
    }
    state.hub.publish_signal(&input.room_id, input.access.epoch, &access_hash(&input.access.access), input.sealed);
    Ok(())
}
