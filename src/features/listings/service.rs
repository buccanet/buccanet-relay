use buccanet_protocol::api::{JoinRequested, ListingView, RequestJoin, SetListing};
use buccanet_protocol::crypto;
use buccanet_protocol::listing::{check_text, owner_bytes, valid_slug};
use mongodb::bson::DateTime;

use crate::error::{AppError, AppResult};
use crate::features::joins::requests::request_into;
use crate::features::listings::repo::ListingDoc;
use crate::features::rooms::policy::{KEY_BYTES, RequestVia};
use crate::features::rooms::repo::RoomDoc;
use crate::state::AppState;

fn check(room: &RoomDoc, input: &SetListing) -> AppResult<()> {
    if !valid_slug(&input.slug) {
        return Err(AppError::invalid("A slug has 1 to 40 lowercase letters, digits and inner hyphens."));
    }
    check_text(&input.title, &input.description).map_err(AppError::invalid)?;
    if input.owner_key.len() != KEY_BYTES
        || crypto::verify(&input.owner_key, &owner_bytes(&input.slug, &room.id), &input.owner_signature).is_err()
    {
        return Err(AppError::forbidden("The slug's owner key must sign the listing."));
    }
    Ok(())
}

fn view(listing: &ListingDoc, room: &RoomDoc) -> ListingView {
    ListingView {
        slug: listing.slug.clone(),
        room_id: room.id.clone(),
        title: listing.title.clone(),
        description: listing.description.clone(),
        member_count: room.member_count as u32,
        max_members: room.policy.max_members,
        request_keys: room.request_keys(),
    }
}

fn slug_taken() -> AppError {
    AppError::forbidden("Another key holds this slug.")
}

/// Lists a room under a slug, or moves the slug its owner key holds to this room; a room holds
/// one slug, and the room the slug leaves stops being listed.
pub async fn set(state: &AppState, room: &RoomDoc, input: SetListing) -> AppResult<ListingView> {
    check(room, &input)?;
    let listing = ListingDoc {
        slug: input.slug.clone(),
        room_id: room.id.clone(),
        title: input.title.trim().to_string(),
        description: input.description.trim().to_string(),
        owner_key: input.owner_key,
        updated_at: DateTime::now(),
    };
    if state.listings.of_room(&room.id).await?.iter().any(|held| held.slug != listing.slug) {
        return Err(AppError::forbidden("This room is listed under another slug. Unlist it first."));
    }
    match state.listings.by_slug(&listing.slug).await? {
        Some(held) if held.owner_key != listing.owner_key => return Err(slug_taken()),
        Some(held) => {
            if !state.listings.replace(&listing).await? {
                return Err(slug_taken());
            }
            if held.room_id != room.id {
                state.rooms.set_listed(&held.room_id, false).await?;
            }
        }
        None => state.listings.insert(&listing).await.map_err(|error| match error.kind.as_ref() {
            mongodb::error::ErrorKind::Write(_) => slug_taken(),
            _ => error.into(),
        })?,
    }
    state.rooms.set_listed(&room.id, true).await?;
    Ok(view(&listing, room))
}

pub async fn unlist(state: &AppState, room: &RoomDoc) -> AppResult<()> {
    state.listings.delete_room(&room.id).await?;
    state.rooms.set_listed(&room.id, false).await?;
    Ok(())
}

async fn listed_room(state: &AppState, slug: &str) -> AppResult<(ListingDoc, RoomDoc)> {
    let listing = state.listings.by_slug(slug).await?.ok_or_else(|| AppError::not_found("This listing"))?;
    let room = state.rooms.by_id(&listing.room_id).await?.ok_or_else(|| AppError::not_found("This listing"))?;
    Ok((listing, room))
}

pub async fn show(state: &AppState, slug: &str) -> AppResult<ListingView> {
    let (listing, room) = listed_room(state, slug).await?;
    Ok(view(&listing, &room))
}

pub async fn request(state: &AppState, slug: &str, input: RequestJoin) -> AppResult<JoinRequested> {
    let (_, room) = listed_room(state, slug).await?;
    request_into(state, &room, RequestVia::Listing, input).await
}

/// Deletes the listings whose room no longer exists, for the relay's periodic sweep.
pub async fn sweep(state: &AppState) -> AppResult<()> {
    for listing in state.listings.all().await? {
        if state.rooms.by_id(&listing.room_id).await?.is_none() {
            state.listings.delete(&listing.slug).await?;
        }
    }
    Ok(())
}
