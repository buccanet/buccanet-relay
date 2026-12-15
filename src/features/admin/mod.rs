//! A room admin's signed requests, checked once and dispatched to the feature they concern.

use buccanet_protocol::admin_auth::Signed;
use buccanet_protocol::api::{Accepted, AdminAction};
use serde_json::{Value, json};

use crate::error::{AppError, AppResult};
use crate::features::joins::{invites, requests};
use crate::features::listings::service as listings;
use crate::features::log::appending::Appender;
use crate::features::rooms::admin_auth::authorize;
use crate::features::rooms::policy::{ADMIN_KEYS_MAX, KEY_BYTES};
use crate::features::rooms::repo::AdminKeyDoc;
use crate::features::rooms::service as rooms;
use crate::state::AppState;

fn to_json<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).expect("relay answers serialize")
}

pub async fn act(state: &AppState, room_id: &str, signed: Signed) -> AppResult<Value> {
    let (room, action) = authorize(state, room_id, &signed).await?;
    match action {
        AdminAction::Approve { request_id, commit, welcome, next_access_hash } => {
            let approve = requests::Approve { request_id, commit, welcome, next_access_hash };
            Ok(to_json(&requests::approve(state, room_id, approve).await?))
        }
        AdminAction::Reject { request_id } => requests::reject(state, room_id, &request_id).await.map(|_| json!({})),
        AdminAction::Remove { commit, next_access_hash, removed, drop_keys } => {
            let delta = -(removed.max(1) as i64);
            Ok(to_json(&commit_change(state, room_id, Change { commit, next_access_hash, delta, drop_keys }).await?))
        }
        AdminAction::SetAdmins { commit, next_access_hash, drop_keys } => {
            Ok(to_json(&commit_change(state, room_id, Change { commit, next_access_hash, delta: 0, drop_keys }).await?))
        }
        AdminAction::AddAdminKey { admin } => add_admin_key(state, &room, admin.into()).await.map(|_| json!({})),
        AdminAction::Requests => Ok(to_json(&requests::pending(state, &room).await?)),
        AdminAction::RevokeInvite { invite_id } => invites::revoke(state, &room, &invite_id).await.map(|_| json!({})),
        AdminAction::SetListing(input) => Ok(to_json(&listings::set(state, &room, input).await?)),
        AdminAction::Unlist => listings::unlist(state, &room).await.map(|_| json!({})),
        AdminAction::SetPolicy { policy } => rooms::set_policy(state, &room, policy).await.map(|_| json!({})),
    }
}

/// A commit that removes members or changes the admins, and the admin keys it retires.
struct Change {
    commit: Vec<u8>,
    next_access_hash: Vec<u8>,
    delta: i64,
    drop_keys: Vec<Vec<u8>>,
}

async fn commit_change(state: &AppState, room_id: &str, change: Change) -> AppResult<Accepted> {
    let mut log = Appender::lock(state, room_id).await?;
    let room = log.room();
    let remaining = room.admins.iter().filter(|admin| !change.drop_keys.contains(&admin.key)).count();
    if remaining == 0 {
        return Err(AppError::invalid("A room keeps at least one admin key."));
    }
    if room.member_count + change.delta < 1 {
        return Err(AppError::invalid("A room keeps at least one member."));
    }
    let entry = log.commit(change.commit, change.next_access_hash, change.delta).await?;
    state.rooms.drop_admin_keys(room_id, &change.drop_keys).await?;
    log.publish();
    Ok(Accepted { seq: entry.seq, epoch: entry.epoch + 1 })
}

async fn add_admin_key(state: &AppState, room: &crate::features::rooms::repo::RoomDoc, admin: AdminKeyDoc) -> AppResult<()> {
    if admin.key.len() != KEY_BYTES || admin.request_key.len() != KEY_BYTES {
        return Err(AppError::invalid("Admin keys are 32 bytes each."));
    }
    if room.admins.len() >= ADMIN_KEYS_MAX && !room.admins.contains(&admin) {
        return Err(AppError::invalid("This room holds as many admin keys as a room may."));
    }
    state.rooms.add_admin_key(&room.id, &admin).await.map_err(Into::into)
}
