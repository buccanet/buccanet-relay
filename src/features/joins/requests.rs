//! Sealed join requests: stored for the room's admins, counted against the room's waiting list
//! and the requester's daily credential, and followed by their requester with a secret.

use axum::http::StatusCode;
use buccanet_protocol::api::{JoinRequested, PendingRequest, RequestJoin, RequestSecret, RequestState, RequestStatus, WatchRequest, codes};
use buccanet_protocol::crypto::sha256;
use buccanet_protocol::framing::is_welcome;
use buccanet_protocol::join_seal::SEALED_FOR_MAX;
use buccanet_protocol::log::LogBody;
use buccanet_protocol::wake::WakeKind;
use mongodb::bson::DateTime;

use crate::error::{AppError, AppResult};
use crate::features::credentials::service::{joining, spend};
use crate::features::joins::invites::{iso, live};
use crate::features::joins::repo::{Approval, RequestDoc};
use crate::features::log::appending::Appender;
use crate::features::rooms::policy::{RequestVia, has_room_for_one_more, pending_cap, post_limit};
use crate::features::rooms::repo::RoomDoc;
use crate::features::wakes::repo::Spot;
use crate::features::wakes::service::{check_request_wake, register_request, wake_later};
use crate::state::AppState;

/// Largest sealed request, every admin's part included.
const SEALED_MAX_BYTES: usize = 64 * 1024;

fn check_request(room: &RoomDoc, input: &RequestJoin) -> AppResult<String> {
    if input.sealed.is_empty() || input.sealed.len() > SEALED_FOR_MAX || input.secret_hash.len() != 32 {
        return Err(AppError::invalid("A request is sealed for 1 to 32 admin keys, with a 32 byte secret hash."));
    }
    let request_keys = room.request_keys();
    if input.sealed.iter().any(|part| !request_keys.contains(&part.request_key)) {
        return Err(AppError::invalid("A request is sealed for the room's admin keys only. Fetch them again."));
    }
    let sealed = serde_json::to_string(&input.sealed).expect("sealed parts serialize");
    if sealed.len() > SEALED_MAX_BYTES {
        return Err(AppError::invalid("This request is too large."));
    }
    Ok(sealed)
}

/// Refuses a new request once the room's waiting list is full. A listed room with no free seat
/// answers room_full.
async fn check_waiting_list(state: &AppState, room: &RoomDoc, via: RequestVia) -> AppResult<()> {
    if via == RequestVia::Listing && !has_room_for_one_more(room.member_count, &room.policy) {
        return Err(AppError::new(StatusCode::CONFLICT, codes::ROOM_FULL, "The room reached its member limit."));
    }
    if state.joins.count_pending(&room.id, via).await? >= pending_cap(via, room.member_count, &room.policy) {
        return Err(AppError::rate_limited("This room has too many requests waiting. Try again later."));
    }
    Ok(())
}

/// Records a sealed request into the room and tells its admins through the room's log.
pub async fn request_into(state: &AppState, room: &RoomDoc, via: RequestVia, input: RequestJoin) -> AppResult<JoinRequested> {
    let sealed = check_request(room, &input)?;
    if let Some(wake) = &input.wake {
        check_request_wake(state, wake)?;
    }
    check_waiting_list(state, room, via).await?;
    spend(state, &input.presentation, &joining(&room.id)).await?;
    let request = RequestDoc {
        id: uuid::Uuid::new_v4().to_string(),
        room_id: room.id.clone(),
        sealed,
        secret_hash: input.secret_hash,
        state: RequestState::Pending,
        via,
        created_at: DateTime::now(),
        welcome: None,
        policy: None,
        start_seq: None,
        post_limit: None,
    };
    state.joins.insert_request(&request).await?;
    if let Some(wake) = &input.wake {
        register_request(state, &request.id, wake).await?;
    }
    let mut log = Appender::lock(state, &room.id).await?;
    log.push(LogBody::RequestArrived { request_id: request.id.clone() }, None).await?;
    log.publish();
    Ok(JoinRequested { request_id: request.id, room_id: room.id.clone() })
}

pub async fn through_invite(state: &AppState, token: &str, input: RequestJoin) -> AppResult<JoinRequested> {
    let (_, room) = live(state, token).await?;
    request_into(state, &room, RequestVia::Invite, input).await
}

fn status(request: &RequestDoc) -> RequestStatus {
    RequestStatus {
        room_id: request.room_id.clone(),
        state: request.state,
        welcome: request.welcome.clone(),
        policy: request.policy,
        start_seq: request.start_seq.map(|seq| seq as u64),
        post_limit: request.post_limit.map(|limit| limit as u32),
    }
}

/// A request as its requester reads it, with the secret it holds.
pub async fn read_status(state: &AppState, request_id: &str, input: &RequestSecret) -> AppResult<RequestStatus> {
    let request = state.joins.request(request_id).await?.ok_or_else(|| AppError::not_found("This request"))?;
    if request.secret_hash != sha256(&input.secret) {
        return Err(AppError::not_found("This request"));
    }
    Ok(status(&request))
}

/// The status of a watched request once decided; nothing while it waits.
pub async fn watched_status(state: &AppState, watch: &WatchRequest) -> AppResult<Option<RequestStatus>> {
    let status = read_status(state, &watch.request_id, &RequestSecret { secret: watch.secret.clone() }).await?;
    Ok((status.state != RequestState::Pending).then_some(status))
}

/// The requests waiting in a room, for its admins to open.
pub async fn pending(state: &AppState, room: &RoomDoc) -> AppResult<Vec<PendingRequest>> {
    let requests = state.joins.pending(&room.id).await?;
    Ok(requests
        .into_iter()
        .map(|request| PendingRequest { sealed: request.sealed(), created_at: iso(request.created_at), request_id: request.id })
        .collect())
}

/// What an approval brings: the request, its Add commit with the next epoch's access hash, and
/// the Welcome.
pub struct Approve {
    pub request_id: String,
    pub commit: Vec<u8>,
    pub welcome: Vec<u8>,
    pub next_access_hash: Vec<u8>,
}

/// Adds the requester: stores the commit, hands the Welcome to the request, and logs the decision.
pub async fn approve(state: &AppState, room_id: &str, input: Approve) -> AppResult<buccanet_protocol::api::Accepted> {
    if !is_welcome(&input.welcome) {
        return Err(AppError::invalid("Expected an MLS Welcome."));
    }
    let mut log = Appender::lock(state, room_id).await?;
    if !has_room_for_one_more(log.room().member_count, &log.room().policy) {
        return Err(AppError::new(StatusCode::CONFLICT, codes::ROOM_FULL, "The room reached its member limit."));
    }
    let request = state.joins.request(&input.request_id).await?.filter(|request| request.room_id == room_id);
    if !request.is_some_and(|request| request.state == RequestState::Pending) {
        return Err(AppError::invalid("This request was already decided."));
    }
    let commit = log.commit(input.commit, input.next_access_hash, 1).await?;
    let room = log.room();
    let post_limit = post_limit(room.listed) as i64;
    let approval = Approval { welcome: input.welcome, policy: room.policy, start_seq: commit.seq as i64 + 1, post_limit };
    state.joins.approve(room_id, &input.request_id, approval).await?;
    log.push(LogBody::RequestDecided { request_id: input.request_id.clone(), approved: true }, None).await?;
    log.publish();
    if let Some(request) = state.joins.request(&input.request_id).await? {
        state.hub.publish_request(&input.request_id, status(&request));
    }
    wake_later(state, Spot::Request(&input.request_id), WakeKind::Decision);
    Ok(buccanet_protocol::api::Accepted { seq: commit.seq, epoch: commit.epoch + 1 })
}

pub async fn reject(state: &AppState, room_id: &str, request_id: &str) -> AppResult<()> {
    let mut log = Appender::lock(state, room_id).await?;
    if !state.joins.reject(room_id, request_id).await? {
        return Err(AppError::invalid("This request was already decided."));
    }
    log.push(LogBody::RequestDecided { request_id: request_id.to_string(), approved: false }, None).await?;
    log.publish();
    if let Some(request) = state.joins.request(request_id).await? {
        state.hub.publish_request(request_id, status(&request));
    }
    wake_later(state, Spot::Request(request_id), WakeKind::Decision);
    Ok(())
}
