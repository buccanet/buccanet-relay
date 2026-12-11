use std::time::Duration;

use buccanet_protocol::log::{LogBody, LogEntry, MessageKind};
use futures::TryStreamExt;
use mongodb::bson::{DateTime, doc};
use mongodb::options::IndexOptions;
use mongodb::{Collection, Database, IndexModel};
use serde::{Deserialize, Serialize};

use crate::mongo::is_duplicate_key;
use crate::ttl::ensure_ttl;

/// Entries one read returns at most.
pub const PAGE: i64 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum EntryKind {
    Application,
    Commit,
    RequestArrived,
    RequestDecided,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EntryDoc {
    room_id: String,
    seq: i64,
    epoch: i64,
    kind: EntryKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_message_id: Option<String>,
    #[serde(default, with = "serde_bytes")]
    payload: Option<Vec<u8>>,
    #[serde(default, with = "serde_bytes")]
    next_access_hash: Option<Vec<u8>>,
    #[serde(default)]
    request_id: Option<String>,
    #[serde(default)]
    approved: Option<bool>,
    created_at: DateTime,
}

impl EntryDoc {
    /// The stored form of an entry; `client_message_id` keys a retried post.
    pub fn new(room_id: &str, entry: &LogEntry, client_message_id: Option<String>) -> Self {
        let mut doc = EntryDoc {
            room_id: room_id.into(),
            seq: entry.seq as i64,
            epoch: entry.epoch as i64,
            kind: EntryKind::Application,
            client_message_id,
            payload: None,
            next_access_hash: None,
            request_id: None,
            approved: None,
            created_at: DateTime::now(),
        };
        match &entry.body {
            LogBody::Message { kind, mls_message, next_access_hash } => {
                doc.kind = if *kind == MessageKind::Commit { EntryKind::Commit } else { EntryKind::Application };
                doc.payload = Some(mls_message.clone());
                doc.next_access_hash = next_access_hash.clone();
            }
            LogBody::RequestArrived { request_id } => {
                doc.kind = EntryKind::RequestArrived;
                doc.request_id = Some(request_id.clone());
            }
            LogBody::RequestDecided { request_id, approved } => {
                doc.kind = EntryKind::RequestDecided;
                doc.request_id = Some(request_id.clone());
                doc.approved = Some(*approved);
            }
            LogBody::Unknown => {}
        }
        doc
    }

    pub fn entry(self) -> LogEntry {
        let body = match self.kind {
            EntryKind::Application | EntryKind::Commit => LogBody::Message {
                kind: if self.kind == EntryKind::Commit { MessageKind::Commit } else { MessageKind::Application },
                mls_message: self.payload.unwrap_or_default(),
                next_access_hash: self.next_access_hash,
            },
            EntryKind::RequestArrived => LogBody::RequestArrived { request_id: self.request_id.unwrap_or_default() },
            EntryKind::RequestDecided => {
                LogBody::RequestDecided { request_id: self.request_id.unwrap_or_default(), approved: self.approved.unwrap_or(false) }
            }
        };
        LogEntry { seq: self.seq as u64, epoch: self.epoch as u64, body }
    }

    pub fn seq(&self) -> i64 {
        self.seq
    }
}

#[derive(Serialize, Deserialize)]
struct StaleTagDoc {
    room_id: String,
    epoch: i64,
    #[serde(with = "serde_bytes")]
    tag: Vec<u8>,
}

#[derive(Clone)]
pub struct LogRepo {
    entries: Collection<EntryDoc>,
    stale_tags: Collection<StaleTagDoc>,
    ttl: Duration,
}

impl LogRepo {
    pub fn new(db: &Database, ttl: Duration) -> Self {
        Self { entries: db.collection("log"), stale_tags: db.collection("stale_tags"), ttl }
    }

    /// Stores an entry; false when the room already holds an entry at its seq.
    pub async fn insert(&self, entry: &EntryDoc) -> mongodb::error::Result<bool> {
        match self.entries.insert_one(entry).await {
            Ok(_) => Ok(true),
            Err(error) if is_duplicate_key(&error) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// The highest seq the room's log holds, 0 for an empty log.
    pub async fn last_seq(&self, room_id: &str) -> mongodb::error::Result<i64> {
        let last = self.entries.find_one(doc! { "room_id": room_id }).sort(doc! { "seq": -1 }).await?;
        Ok(last.map_or(0, |entry| entry.seq()))
    }

    pub async fn by_client_id(&self, room_id: &str, client_message_id: &str) -> mongodb::error::Result<Option<LogEntry>> {
        let found = self.entries.find_one(doc! { "room_id": room_id, "client_message_id": client_message_id }).await?;
        Ok(found.map(EntryDoc::entry))
    }

    /// Entries of one epoch after a seq, in seq order.
    pub async fn epoch_after(&self, room_id: &str, epoch: u64, after: u64) -> mongodb::error::Result<Vec<LogEntry>> {
        let filter = doc! { "room_id": room_id, "epoch": epoch as i64, "seq": { "$gt": after as i64 } };
        let found: Vec<EntryDoc> = self.entries.find(filter).sort(doc! { "seq": 1 }).limit(PAGE).await?.try_collect().await?;
        Ok(found.into_iter().map(EntryDoc::entry).collect())
    }

    /// Whether the commit that ended an epoch is still kept.
    pub async fn has_commit(&self, room_id: &str, epoch: u64) -> mongodb::error::Result<bool> {
        let filter = doc! { "room_id": room_id, "epoch": epoch as i64, "kind": "commit" };
        Ok(self.entries.count_documents(filter).await? > 0)
    }

    /// Records the stale tag of a post; false when the room already holds it for the epoch.
    pub async fn use_stale_tag(&self, room_id: &str, epoch: i64, tag: &[u8]) -> mongodb::error::Result<bool> {
        let entry = StaleTagDoc { room_id: room_id.into(), epoch, tag: tag.to_vec() };
        match self.stale_tags.insert_one(&entry).await {
            Ok(_) => Ok(true),
            Err(error) if matches!(error.kind.as_ref(), mongodb::error::ErrorKind::Write(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Forgets the stale tags of epochs a room left: posts framed for them are stale anyway.
    pub async fn forget_stale_tags(&self, room_id: &str, before_epoch: i64) -> mongodb::error::Result<()> {
        self.stale_tags.delete_many(doc! { "room_id": room_id, "epoch": { "$lt": before_epoch } }).await.map(|_| ())
    }

    pub async fn ensure_indexes(&self) -> mongodb::error::Result<()> {
        let unique = || IndexOptions::builder().unique(true).build();
        self.entries.create_index(IndexModel::builder().keys(doc! { "room_id": 1, "seq": 1 }).options(unique()).build()).await?;
        self.entries.create_index(IndexModel::builder().keys(doc! { "room_id": 1, "epoch": 1, "seq": 1 }).build()).await?;
        let retry_key =
            IndexOptions::builder().unique(true).partial_filter_expression(doc! { "client_message_id": { "$exists": true } }).build();
        let retry = doc! { "room_id": 1, "client_message_id": 1 };
        self.entries.create_index(IndexModel::builder().keys(retry).options(retry_key).build()).await?;
        ensure_ttl(&self.entries, "created_at", self.ttl).await?;
        let tag_key = doc! { "room_id": 1, "epoch": 1, "tag": 1 };
        self.stale_tags.create_index(IndexModel::builder().keys(tag_key).options(unique()).build()).await?;
        Ok(())
    }
}
