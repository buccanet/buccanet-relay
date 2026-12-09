//! What the mailbox routes do: open a mailbox, post a letter to it, and let its owner follow,
//! read and empty it. Openings and letters spend anonymous credential presentations, so the relay
//! counts each device's pace without knowing which device posts.

use buccanet_protocol::b64;
use buccanet_protocol::crypto::sha256;
use buccanet_protocol::log::StreamRecord;
use buccanet_protocol::mailbox::{
    CreateMailbox, DeleteLetters, LETTERS_PER_MAILBOX, MAILBOX_ID_BYTES, PostLetter, SEALED_LETTER_MAX, WaitingLetter, WaitingLetters,
    WatchMailbox,
};
use buccanet_protocol::wake::WakeKind;
use mongodb::bson::DateTime;

use super::repo::{LetterDoc, MailboxDoc};
use crate::error::{AppError, AppResult};
use crate::features::credentials::service::{lettering, mailboxing, spend, today};
use crate::features::wakes::repo::Spot;
use crate::features::wakes::service::wake_later;
use crate::state::AppState;

fn today_midnight() -> DateTime {
    DateTime::from_millis((today() * 86_400_000) as i64)
}

/// The lock that orders a mailbox's letters with its followers.
pub fn lock_key(mailbox_id: &str) -> String {
    format!("mailbox:{mailbox_id}")
}

pub async fn create(state: &AppState, client: &str, input: CreateMailbox) -> AppResult<()> {
    if input.mailbox_id.len() != MAILBOX_ID_BYTES || input.secret_hash.len() != 32 {
        return Err(AppError::invalid("A mailbox id is 32 bytes and its secret hash 32 bytes."));
    }
    if !state.limits.mailbox_address.allow(client) {
        return Err(AppError::rate_limited("Too many mailboxes from this address. Try again later."));
    }
    spend(state, &input.presentation, &mailboxing()).await?;
    let mailbox = MailboxDoc { id: b64::encode(&input.mailbox_id), secret_hash: input.secret_hash, followed_on: today_midnight() };
    if !state.mailboxes.insert_mailbox(&mailbox).await? {
        return Err(AppError::invalid("This mailbox id is taken. Draw another one."));
    }
    Ok(())
}

pub async fn post_letter(state: &AppState, client: &str, input: PostLetter) -> AppResult<()> {
    if input.sealed.is_empty() || input.sealed.len() > SEALED_LETTER_MAX {
        return Err(AppError::invalid(format!("A letter is 1 to {SEALED_LETTER_MAX} sealed bytes.")));
    }
    if !state.limits.letter_address.allow(client) {
        return Err(AppError::rate_limited("Too many letters from this address. Try again later."));
    }
    let mailbox_id = b64::encode(&input.mailbox_id);
    state.mailboxes.mailbox(&mailbox_id).await?.ok_or_else(|| AppError::not_found("This mailbox"))?;
    spend(state, &input.presentation, &lettering(&mailbox_id)).await?;
    let _guard = state.lock_room(&lock_key(&mailbox_id)).await;
    if state.mailboxes.count_letters(&mailbox_id).await? >= LETTERS_PER_MAILBOX {
        return Err(AppError::rate_limited("This mailbox is full until its owner reads it."));
    }
    let letter = LetterDoc {
        id: uuid::Uuid::new_v4().to_string(),
        mailbox_id: mailbox_id.clone(),
        sealed: input.sealed,
        created_at: DateTime::now(),
    };
    state.mailboxes.insert_letter(&letter).await?;
    state.hub.publish_letter(&mailbox_id, record(&input.mailbox_id, letter));
    wake_later(state, Spot::Mailbox(&mailbox_id), WakeKind::Invitation);
    Ok(())
}

pub fn record(mailbox_id: &[u8], letter: LetterDoc) -> StreamRecord {
    StreamRecord::Letter { mailbox_id: mailbox_id.to_vec(), letter_id: letter.id, sealed: letter.sealed }
}

/// The mailbox, when the secret is its owner's. A wrong secret reads as an unknown mailbox.
pub async fn owned(state: &AppState, watch: &WatchMailbox) -> AppResult<MailboxDoc> {
    let mailbox = state.mailboxes.mailbox(&b64::encode(&watch.mailbox_id)).await?;
    mailbox.filter(|mailbox| mailbox.secret_hash == sha256(&watch.secret)).ok_or_else(|| AppError::not_found("This mailbox"))
}

/// The letters waiting in a mailbox, read by its owner without a stream, as a device woken by a
/// push does. Reading counts as following.
pub async fn waiting(state: &AppState, watch: &WatchMailbox) -> AppResult<WaitingLetters> {
    let mailbox = owned(state, watch).await?;
    state.mailboxes.mark_followed(&mailbox.id, today_midnight()).await?;
    let letters = state.mailboxes.letters(&mailbox.id).await?;
    Ok(WaitingLetters {
        letters: letters.into_iter().map(|letter| WaitingLetter { letter_id: letter.id, sealed: letter.sealed }).collect(),
    })
}

/// The letters waiting in a mailbox its owner follows, and the day it was followed.
pub async fn follow(state: &AppState, watch: &WatchMailbox) -> AppResult<Vec<StreamRecord>> {
    let mailbox = owned(state, watch).await?;
    state.mailboxes.mark_followed(&mailbox.id, today_midnight()).await?;
    let letters = state.mailboxes.letters(&mailbox.id).await?;
    Ok(letters.into_iter().map(|letter| record(&watch.mailbox_id, letter)).collect())
}

pub async fn delete_letters(state: &AppState, input: DeleteLetters) -> AppResult<()> {
    let mailbox = owned(state, &input.mailbox).await?;
    state.mailboxes.delete_letters(&mailbox.id, &input.letter_ids).await?;
    Ok(())
}

pub async fn delete_mailbox(state: &AppState, watch: WatchMailbox) -> AppResult<()> {
    let mailbox = owned(state, &watch).await?;
    state.mailboxes.delete_mailbox(&mailbox.id).await?;
    Ok(())
}
