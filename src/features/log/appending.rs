//! Appends to a room's log under the room lock, then hands the new entries to the open streams
//! that follow the room.

use axum::http::StatusCode;
use buccanet_protocol::api::codes;
use buccanet_protocol::framing::read_framing;
use buccanet_protocol::log::{LogBody, LogEntry, MessageKind};

use crate::error::{AppError, AppResult};
use crate::features::log::repo::EntryDoc;
use crate::features::rooms::policy::epoch_matches;
use crate::features::rooms::repo::{EpochChange, RoomDoc};
use crate::features::wakes::repo::Spot;
use crate::features::wakes::service::{kind_of, wake_later};
use crate::locks::KeyedGuard;
use crate::state::AppState;

/// Entries appended to one room while its lock is held.
pub struct Appender<'a> {
    state: &'a AppState,
    room: RoomDoc,
    appended: Vec<LogEntry>,
    /// Seqs of the posts their sender marked quiet, which wake nobody.
    quiet: Vec<u64>,
    _guard: KeyedGuard,
}

impl<'a> Appender<'a> {
    /// Locks the room and reads it again under the lock.
    pub async fn lock(state: &'a AppState, room_id: &str) -> AppResult<Appender<'a>> {
        let guard = state.lock_room(room_id).await;
        let room = state.rooms.by_id(room_id).await?.ok_or_else(|| AppError::not_found("This room"))?;
        Ok(Self { state, room, appended: Vec::new(), quiet: Vec::new(), _guard: guard })
    }

    pub fn room(&self) -> &RoomDoc {
        &self.room
    }

    /// Appends an entry of the current epoch. A room whose count of entries fell behind its log,
    /// as when a request ended between storing an entry and counting it, is counted again from
    /// the log first, so its next entry takes the next free seq.
    pub async fn push(&mut self, body: LogBody, client_message_id: Option<String>) -> AppResult<LogEntry> {
        let mut entry = LogEntry { seq: (self.room.last_seq + 1) as u64, epoch: self.room.epoch as u64, body };
        if !self.state.log.insert(&EntryDoc::new(&self.room.id, &entry, client_message_id.clone())).await? {
            self.room.last_seq = self.state.log.last_seq(&self.room.id).await?;
            entry.seq = (self.room.last_seq + 1) as u64;
            if !self.state.log.insert(&EntryDoc::new(&self.room.id, &entry, client_message_id)).await? {
                let message = "The room's log is busy. Try again in a moment.";
                return Err(AppError::new(StatusCode::SERVICE_UNAVAILABLE, codes::INTERNAL, message));
            }
        }
        self.state.rooms.set_last_seq(&self.room.id, entry.seq as i64).await?;
        self.room.last_seq = entry.seq as i64;
        self.appended.push(entry.clone());
        Ok(entry)
    }

    /// Appends a member's post; a quiet one wakes nobody.
    pub async fn push_post(&mut self, body: LogBody, client_message_id: String, quiet: bool) -> AppResult<LogEntry> {
        let entry = self.push(body, Some(client_message_id)).await?;
        if quiet {
            self.quiet.push(entry.seq);
        }
        Ok(entry)
    }

    /// Appends a commit of the current epoch and moves the room to the next one, whose access
    /// hash the committer sent; the member count moves by `member_delta`.
    pub async fn commit(&mut self, commit: Vec<u8>, next_access_hash: Vec<u8>, member_delta: i64) -> AppResult<LogEntry> {
        check_commit(&self.room, &commit)?;
        if next_access_hash.len() != 32 {
            return Err(AppError::invalid("nextAccessHash is 32 bytes."));
        }
        let body = LogBody::Message { kind: MessageKind::Commit, mls_message: commit, next_access_hash: Some(next_access_hash.clone()) };
        let entry = self.push(body, None).await?;
        let change = EpochChange { last_seq: entry.seq as i64, next_epoch: self.room.epoch + 1, member_delta };
        self.state.rooms.advance(&self.room.id, change, &next_access_hash).await?;
        self.state.log.forget_stale_tags(&self.room.id, self.room.epoch + 1).await?;
        self.state.rooms.forget_nonces(&self.room.id, self.room.epoch + 1).await?;
        self.room.epoch += 1;
        self.room.member_count += member_delta;
        Ok(entry)
    }

    /// Hands the appended entries to the streams following the room, and wakes the devices a
    /// message or a join request concerns; the lock is released after.
    pub fn publish(self) -> RoomDoc {
        let waking: Vec<LogEntry> = self.appended.iter().filter(|entry| !self.quiet.contains(&entry.seq)).cloned().collect();
        if let Some(kind) = kind_of(&waking) {
            wake_later(self.state, Spot::Room(&self.room.id), kind);
        }
        for entry in self.appended {
            self.state.hub.publish_entry(&self.room.id, entry);
        }
        self.room
    }
}

/// Checks that `commit` is a commit of this room at its current epoch.
fn check_commit(room: &RoomDoc, commit: &[u8]) -> AppResult<()> {
    let framing = read_framing(commit).map_err(|error| AppError::invalid(error.to_string()))?;
    if framing.group_id != room.group_id || framing.kind != MessageKind::Commit {
        return Err(AppError::invalid("Expected a commit of this room."));
    }
    if !epoch_matches(room.epoch as u64, framing.epoch) {
        return Err(AppError::stale_epoch(room.epoch as u64));
    }
    Ok(())
}
