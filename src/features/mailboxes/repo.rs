//! Mailboxes and their letters. A mailbox is a random id and the hash of its owner's secret; a
//! letter is opaque bytes under the mailbox id. Nothing names a device or a person.

use std::time::Duration;

use buccanet_protocol::mailbox::LETTER_DAYS;
use futures::TryStreamExt;
use mongodb::bson::{DateTime, doc};
use mongodb::options::IndexOptions;
use mongodb::{Collection, Database, IndexModel};
use serde::{Deserialize, Serialize};

use crate::ttl::ensure_ttl;

/// A mailbox nobody followed for this long is deleted with its letters.
const UNFOLLOWED_KEPT: Duration = Duration::from_secs(90 * 86_400);
/// MongoDB's code for a duplicate key.
const DUPLICATE_KEY: i32 = 11000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MailboxDoc {
    #[serde(rename = "_id")]
    pub id: String,
    #[serde(with = "serde_bytes")]
    pub secret_hash: Vec<u8>,
    /// The day its owner last followed it, at midnight UTC: no finer time is kept.
    pub followed_on: DateTime,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LetterDoc {
    #[serde(rename = "_id")]
    pub id: String,
    pub mailbox_id: String,
    #[serde(with = "serde_bytes")]
    pub sealed: Vec<u8>,
    pub created_at: DateTime,
}

#[derive(Clone)]
pub struct MailboxesRepo {
    mailboxes: Collection<MailboxDoc>,
    letters: Collection<LetterDoc>,
}

impl MailboxesRepo {
    pub fn new(db: &Database) -> Self {
        Self { mailboxes: db.collection("mailboxes"), letters: db.collection("letters") }
    }

    pub async fn ensure_indexes(&self) -> mongodb::error::Result<()> {
        ensure_ttl(&self.mailboxes, "followed_on", UNFOLLOWED_KEPT).await?;
        ensure_ttl(&self.letters, "created_at", Duration::from_secs(LETTER_DAYS * 86_400)).await?;
        let by_mailbox = IndexModel::builder().keys(doc! { "mailbox_id": 1, "created_at": 1 }).options(IndexOptions::default()).build();
        self.letters.create_index(by_mailbox).await.map(|_| ())
    }

    /// False when a mailbox with this id exists already.
    pub async fn insert_mailbox(&self, mailbox: &MailboxDoc) -> mongodb::error::Result<bool> {
        match self.mailboxes.insert_one(mailbox).await {
            Ok(_) => Ok(true),
            Err(error) if matches!(error.kind.as_ref(), mongodb::error::ErrorKind::Write(mongodb::error::WriteFailure::WriteError(write)) if write.code == DUPLICATE_KEY) => {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    pub async fn mailbox(&self, id: &str) -> mongodb::error::Result<Option<MailboxDoc>> {
        self.mailboxes.find_one(doc! { "_id": id }).await
    }

    pub async fn mark_followed(&self, id: &str, day: DateTime) -> mongodb::error::Result<()> {
        self.mailboxes
            .update_one(doc! { "_id": id, "followed_on": { "$lt": day } }, doc! { "$set": { "followed_on": day } })
            .await
            .map(|_| ())
    }

    pub async fn count_letters(&self, mailbox_id: &str) -> mongodb::error::Result<u64> {
        self.letters.count_documents(doc! { "mailbox_id": mailbox_id }).await
    }

    pub async fn insert_letter(&self, letter: &LetterDoc) -> mongodb::error::Result<()> {
        self.letters.insert_one(letter).await.map(|_| ())
    }

    pub async fn letters(&self, mailbox_id: &str) -> mongodb::error::Result<Vec<LetterDoc>> {
        self.letters.find(doc! { "mailbox_id": mailbox_id }).sort(doc! { "created_at": 1 }).await?.try_collect().await
    }

    pub async fn delete_letters(&self, mailbox_id: &str, ids: &[String]) -> mongodb::error::Result<()> {
        self.letters.delete_many(doc! { "mailbox_id": mailbox_id, "_id": { "$in": ids } }).await.map(|_| ())
    }

    pub async fn delete_mailbox(&self, id: &str) -> mongodb::error::Result<()> {
        self.letters.delete_many(doc! { "mailbox_id": id }).await?;
        self.mailboxes.delete_one(doc! { "_id": id }).await.map(|_| ())
    }
}
