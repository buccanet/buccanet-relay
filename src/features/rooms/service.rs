//! Creating rooms and what a member reads of one.

use buccanet_protocol::api::{CreateRoom, RoomCreated, RoomPolicy, RoomView};
use mongodb::bson::DateTime;

use crate::error::{AppError, AppResult};
use crate::features::credentials::service::{creating, spend};
use crate::features::rooms::policy::{KEY_BYTES, post_limit, validate_policy, validate_policy_change};
use crate::features::rooms::repo::{EpochDoc, RoomDoc};
use crate::state::AppState;

pub fn view(room: &RoomDoc) -> RoomView {
    RoomView {
        room_id: room.id.clone(),
        group_id: room.group_id.clone(),
        policy: room.policy,
        epoch: room.epoch as u64,
        last_seq: room.last_seq as u64,
        member_count: room.member_count as u32,
        listed: room.listed,
        post_limit: post_limit(room.listed),
        admins: room.admins.iter().map(Into::into).collect(),
    }
}

fn check_create(input: &CreateRoom) -> AppResult<()> {
    validate_policy(&input.policy).map_err(AppError::invalid)?;
    if input.group_id.is_empty() || input.group_id.len() > 64 {
        return Err(AppError::invalid("groupId must be 1 to 64 bytes."));
    }
    let keys = [&input.admin.key, &input.admin.request_key, &input.access_hash];
    if keys.iter().any(|key| key.len() != KEY_BYTES) {
        return Err(AppError::invalid("The admin keys and the access hash are 32 bytes each."));
    }
    Ok(())
}

/// Creates a room whose only member is its creator, known to the relay by its admin key alone.
pub async fn create(state: &AppState, input: CreateRoom) -> AppResult<RoomCreated> {
    check_create(&input)?;
    spend(state, &input.presentation, &creating()).await?;
    let room = RoomDoc {
        id: uuid::Uuid::new_v4().to_string(),
        group_id: input.group_id,
        policy: input.policy,
        epoch: 0,
        last_seq: 0,
        member_count: 1,
        admins: vec![input.admin.into()],
        created_at: DateTime::now(),
        listed: false,
    };
    let first = EpochDoc { room_id: room.id.clone(), epoch: 0, access_hash: input.access_hash, from_seq: 1 };
    state.rooms.insert(&room, &first).await.map_err(|error| match error.kind.as_ref() {
        mongodb::error::ErrorKind::Write(_) => AppError::invalid("A room already uses this groupId."),
        _ => error.into(),
    })?;
    Ok(RoomCreated { room_id: room.id })
}

/// Takes the policy a room's group now carries, as an admin sends it: the relay keeps it for an
/// invite preview's approval, its member cap and a listing's seats.
pub async fn set_policy(state: &AppState, room: &RoomDoc, policy: RoomPolicy) -> AppResult<()> {
    validate_policy_change(&policy, room.member_count).map_err(AppError::invalid)?;
    state.rooms.set_policy(&room.id, &policy).await.map_err(Into::into)
}
