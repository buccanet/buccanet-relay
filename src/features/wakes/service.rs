//! What the wake routes do, and the wakes that follow what the relay receives: a message or a
//! join request in a room's log, a letter in a mailbox, an answer to a join request. A wake hands
//! the gateway the handles due, without their spot, and deletes the handles whose token is gone.

use buccanet_protocol::b64;
use buccanet_protocol::crypto::sha256;
use buccanet_protocol::log::{LogBody, LogEntry, MessageKind};
use buccanet_protocol::wake::{
    DeleteWake, HANDLE_ID_BYTES, MIN_INTERVAL_SECS, RegisterMailboxWake, RegisterRoomWake, SEALED_WAKE_MAX, WAKE_DAYS, WAKES_OVER_MEMBERS,
    WAKES_PER_BATCH, Wake, WakeBatch, WakeHandle, WakeKind,
};
use mongodb::bson::DateTime;

use super::gateway::GatewayError;
use super::repo::{Registered, Spot, WakeDoc};
use crate::error::{AppError, AppResult};
use crate::features::mailboxes::service::owned;
use crate::features::rooms::access::authorize_current;
use crate::state::AppState;

/// Handles one mailbox holds: one per device of its person.
const WAKES_PER_MAILBOX: u64 = 32;
/// A join request's handle lasts as long as the request.
const REQUEST_WAKE_DAYS: u64 = 2;

#[derive(Debug, thiserror::Error)]
enum WakeError {
    #[error("database: {0}")]
    Database(#[from] mongodb::error::Error),
    #[error(transparent)]
    Gateway(#[from] GatewayError),
}

fn check_address(state: &AppState, client: &str) -> AppResult<()> {
    if state.wake_gateway.is_none() {
        return Err(AppError::not_found("This route"));
    }
    if !state.limits.wake_address.allow(client) {
        return Err(AppError::rate_limited("Too many wake handles from this address. Try again later."));
    }
    Ok(())
}

fn check_handle(handle: &WakeHandle) -> AppResult<()> {
    if handle.handle_id.len() != HANDLE_ID_BYTES || handle.secret_hash.len() != 32 {
        return Err(AppError::invalid("A handle id is 16 bytes and its secret hash 32 bytes."));
    }
    if handle.sealed.is_empty() || handle.sealed.len() > SEALED_WAKE_MAX {
        return Err(AppError::invalid(format!("A sealed push target is 1 to {SEALED_WAKE_MAX} bytes.")));
    }
    if handle.interval < MIN_INTERVAL_SECS {
        return Err(AppError::invalid(format!("A handle waits {MIN_INTERVAL_SECS} seconds at least between two wakes.")));
    }
    Ok(())
}

fn days_from_now(days: u64) -> DateTime {
    DateTime::from_millis(DateTime::now().timestamp_millis() + (days * 86_400_000) as i64)
}

/// Stores a handle under its spot, which holds `cap` handles at most.
async fn store(state: &AppState, spot: Spot<'_>, handle: &WakeHandle, cap: u64, days: u64) -> AppResult<()> {
    check_handle(handle)?;
    let (id, spot) = (b64::encode(&handle.handle_id), spot.key());
    if state.wakes.by_id(&id).await?.is_none() && state.wakes.count(&spot).await? >= cap {
        return Err(AppError::rate_limited("This place holds as many wake handles as it allows."));
    }
    let wake = WakeDoc {
        id,
        spot,
        sealed: handle.sealed.clone(),
        secret_hash: handle.secret_hash.clone(),
        interval: i64::from(handle.interval),
        woken_at: DateTime::from_millis(0),
        claim: None,
        expires_at: days_from_now(days),
    };
    match state.wakes.register(&wake).await? {
        Registered::Stored => Ok(()),
        Registered::Taken => Err(AppError::invalid("This handle id is taken. Draw another one.")),
    }
}

pub async fn register_room(state: &AppState, client: &str, input: RegisterRoomWake) -> AppResult<()> {
    check_address(state, client)?;
    let room = authorize_current(state, &input.room_id, &input.access).await?;
    let cap = u64::from(room.policy.max_members) + u64::from(WAKES_OVER_MEMBERS);
    store(state, Spot::Room(&room.id), &input.handle, cap, WAKE_DAYS).await
}

pub async fn register_mailbox(state: &AppState, client: &str, input: RegisterMailboxWake) -> AppResult<()> {
    check_address(state, client)?;
    let mailbox = owned(state, &input.mailbox).await?;
    store(state, Spot::Mailbox(&mailbox.id), &input.handle, WAKES_PER_MAILBOX, WAKE_DAYS).await
}

/// Checks the handle a join request comes with, before the request spends its credential; a
/// relay without a gateway takes any, since it ignores it.
pub fn check_request_wake(state: &AppState, handle: &WakeHandle) -> AppResult<()> {
    if state.wake_gateway.is_none() {
        return Ok(());
    }
    check_handle(handle)
}

/// Keeps the handle a join request came with; a relay without a gateway ignores it.
pub async fn register_request(state: &AppState, request_id: &str, handle: &WakeHandle) -> AppResult<()> {
    if state.wake_gateway.is_none() {
        return Ok(());
    }
    store(state, Spot::Request(request_id), handle, 1, REQUEST_WAKE_DAYS).await
}

/// Takes a handle back. The answer is the same whether the relay held it or not.
pub async fn delete(state: &AppState, client: &str, input: DeleteWake) -> AppResult<()> {
    check_address(state, client)?;
    state.wakes.delete(&b64::encode(&input.handle_id), &sha256(&input.secret)).await?;
    Ok(())
}

/// What entries just appended to a room wake: a message, or else a join request; a commit or a
/// decision wakes nobody.
pub fn kind_of(entries: &[LogEntry]) -> Option<WakeKind> {
    let message = entries.iter().any(|entry| matches!(entry.body, LogBody::Message { kind: MessageKind::Application, .. }));
    let request = entries.iter().any(|entry| matches!(entry.body, LogBody::RequestArrived { .. }));
    match (message, request) {
        (true, _) => Some(WakeKind::Message),
        (false, true) => Some(WakeKind::JoinRequest),
        (false, false) => None,
    }
}

/// Wakes the devices of a spot in the background, so the request that caused it answers at once.
pub fn wake_later(state: &AppState, spot: Spot<'_>, kind: WakeKind) {
    if state.wake_gateway.is_none() {
        return;
    }
    let (state, spot, once) = (state.clone(), spot.key(), matches!(spot, Spot::Request(_)));
    tokio::spawn(async move {
        if let Err(error) = wake(&state, &spot, kind, once).await {
            tracing::warn!("wake: {error}");
        }
    });
}

/// Hands the handles due to the gateway in batches, deletes those whose token is gone, and the
/// handle of a join request once it woke its device.
async fn wake(state: &AppState, spot: &str, kind: WakeKind, once: bool) -> Result<(), WakeError> {
    let Some(gateway) = state.wake_gateway.clone() else { return Ok(()) };
    let due = state.wakes.claim_due(spot, DateTime::now()).await?;
    for chunk in due.chunks(WAKES_PER_BATCH) {
        let wakes = chunk.iter().filter_map(|doc| Some(Wake { handle_id: b64::decode(&doc.id).ok()?, sealed: doc.sealed.clone(), kind }));
        let outcome = gateway.wake(&WakeBatch { wakes: wakes.collect() }).await?;
        let gone: Vec<String> = outcome.gone.iter().map(|id| b64::encode(id)).collect();
        state.wakes.delete_ids(&gone).await?;
    }
    if once {
        state.wakes.delete_spot(spot).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(body: LogBody) -> LogEntry {
        LogEntry { seq: 1, epoch: 0, body }
    }

    fn message(kind: MessageKind) -> LogEntry {
        entry(LogBody::Message { kind, mls_message: vec![1], next_access_hash: None })
    }

    #[test]
    fn a_message_or_a_join_request_wakes_and_a_commit_or_a_decision_does_not() {
        let arrived = entry(LogBody::RequestArrived { request_id: "r".into() });
        let decided = entry(LogBody::RequestDecided { request_id: "r".into(), approved: true });
        assert_eq!(kind_of(&[message(MessageKind::Application)]), Some(WakeKind::Message));
        assert_eq!(kind_of(std::slice::from_ref(&arrived)), Some(WakeKind::JoinRequest));
        assert_eq!(kind_of(&[arrived, message(MessageKind::Application)]), Some(WakeKind::Message));
        assert_eq!(kind_of(&[message(MessageKind::Commit), decided]), None);
    }
}
