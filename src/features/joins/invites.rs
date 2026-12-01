//! Invite links: any member creates one with the room's access token, admins revoke them, and
//! they expire after seven days.

use axum::http::StatusCode;
use buccanet_protocol::api::{Access, InviteCreated, InvitePreview, codes};
use mongodb::bson::DateTime;

use crate::error::{AppError, AppResult};
use crate::features::joins::repo::InviteDoc;
use crate::features::rooms::access::authorize_current;
use crate::features::rooms::repo::RoomDoc;
use crate::state::AppState;
use crate::tokens::{hash_token, new_token};

const INVITE_TTL_MS: i64 = 7 * 24 * 3600 * 1000;

pub async fn create(state: &AppState, room_id: &str, access: &Access) -> AppResult<InviteCreated> {
    authorize_current(state, room_id, access).await?;
    let token = new_token();
    let expires_at = DateTime::from_millis(DateTime::now().timestamp_millis() + INVITE_TTL_MS);
    let invite = InviteDoc {
        id: uuid::Uuid::new_v4().to_string(),
        room_id: room_id.to_string(),
        token_hash: hash_token(&token),
        expires_at,
        revoked: false,
    };
    state.joins.insert_invite(&invite).await?;
    let url = format!("{}/join/{token}", state.public_origin);
    Ok(InviteCreated { invite_id: invite.id, token, url, expires_at: iso(expires_at) })
}

pub async fn revoke(state: &AppState, room: &RoomDoc, invite_id: &str) -> AppResult<()> {
    if !state.joins.revoke_invite(&room.id, invite_id).await? {
        return Err(AppError::not_found("This invite"));
    }
    Ok(())
}

/// A live invite and its room: not revoked and not expired.
pub async fn live(state: &AppState, token: &str) -> AppResult<(InviteDoc, RoomDoc)> {
    let invite = state.joins.invite_by_token_hash(&hash_token(token)).await?.ok_or_else(|| AppError::not_found("This invite"))?;
    let room = state.rooms.by_id(&invite.room_id).await?.ok_or_else(|| AppError::not_found("This room"))?;
    if invite.revoked || invite.expires_at < DateTime::now() {
        return Err(AppError::new(StatusCode::GONE, codes::INVITE_EXPIRED, "This invite link expired or was revoked."));
    }
    Ok((invite, room))
}

pub async fn preview(state: &AppState, token: &str) -> AppResult<InvitePreview> {
    let (invite, room) = live(state, token).await?;
    Ok(InvitePreview {
        room_id: room.id.clone(),
        member_count: room.member_count as u32,
        approval: room.policy.approval,
        expires_at: iso(invite.expires_at),
        request_keys: room.request_keys(),
    })
}

pub fn iso(date: DateTime) -> String {
    date.try_to_rfc3339_string().expect("relay dates are always in range")
}
