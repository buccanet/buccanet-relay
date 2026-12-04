//! What the friend name routes do: leave a sealed card under an id for ten minutes, and hand it to
//! the first claim. Both spend anonymous credential presentations, so the relay counts each
//! device's pace, and slows anyone who tries names, without knowing which device asks.

use buccanet_protocol::b64;
use buccanet_protocol::handle::{
    ClaimHandle, CreateHandle, HANDLE_ID_BYTES, HANDLE_TTL_SECS, HandleClaimed, HandleCreated, SEALED_HANDLE_MAX,
};
use mongodb::bson::DateTime;

use super::repo::HandleDoc;
use crate::error::{AppError, AppResult};
use crate::features::credentials::service::{claiming_handles, leaving_handles, spend};
use crate::features::joins::invites::iso;
use crate::state::AppState;

fn check_id(id: &[u8]) -> AppResult<String> {
    match id.len() {
        HANDLE_ID_BYTES => Ok(b64::encode(id)),
        _ => Err(AppError::invalid(format!("A friend name's id is {HANDLE_ID_BYTES} bytes."))),
    }
}

/// Stores the card after spending the presentation, so a name held live already costs the same
/// as a free one and the answer is no free test of which names live.
pub async fn create(state: &AppState, client: &str, input: CreateHandle) -> AppResult<HandleCreated> {
    let id = check_id(&input.id)?;
    if input.sealed.is_empty() || input.sealed.len() > SEALED_HANDLE_MAX {
        return Err(AppError::invalid(format!("A friend name's card is 1 to {SEALED_HANDLE_MAX} sealed bytes.")));
    }
    if !state.limits.handle_address.allow(client) {
        return Err(AppError::rate_limited("Too many friend names from this address. Try again later."));
    }
    spend(state, &input.presentation, &leaving_handles()).await?;
    let expires_at = DateTime::from_millis(DateTime::now().timestamp_millis() + (HANDLE_TTL_SECS * 1000) as i64);
    if !state.handles.insert(&HandleDoc { id, sealed: input.sealed, expires_at }).await? {
        return Err(AppError::handle_taken());
    }
    Ok(HandleCreated { expires_at: iso(expires_at) })
}

/// Hands the card to the first claim and deletes it.
pub async fn claim(state: &AppState, client: &str, input: ClaimHandle) -> AppResult<HandleClaimed> {
    let id = check_id(&input.id)?;
    if !state.limits.handle_claim_address.allow(client) {
        return Err(AppError::rate_limited("Too many friend names claimed from this address. Try again later."));
    }
    spend(state, &input.presentation, &claiming_handles()).await?;
    let handle = state.handles.take(&id).await?.ok_or_else(AppError::handle_unknown)?;
    Ok(HandleClaimed { sealed: handle.sealed })
}
