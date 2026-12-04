//! The cards left under friend names: an id, sealed bytes and an expiry, nothing else. A TTL index
//! deletes a card once it expires; until MongoDB's monitor passes, every read checks the expiry.

use std::time::Duration;

use mongodb::bson::{DateTime, doc};
use mongodb::error::{ErrorKind, WriteFailure};
use mongodb::{Collection, Database};
use serde::{Deserialize, Serialize};

use crate::ttl::ensure_ttl;

/// MongoDB's code for a duplicate key.
const DUPLICATE_KEY: i32 = 11000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HandleDoc {
    /// The id the name derives, in base64.
    #[serde(rename = "_id")]
    pub id: String,
    #[serde(with = "serde_bytes")]
    pub sealed: Vec<u8>,
    pub expires_at: DateTime,
}

#[derive(Clone)]
pub struct HandlesRepo {
    handles: Collection<HandleDoc>,
}

impl HandlesRepo {
    pub fn new(db: &Database) -> Self {
        Self { handles: db.collection("handles") }
    }

    pub async fn ensure_indexes(&self) -> mongodb::error::Result<()> {
        ensure_ttl(&self.handles, "expires_at", Duration::ZERO).await
    }

    /// Stores a card; false while a card that has not expired holds the id.
    pub async fn insert(&self, handle: &HandleDoc) -> mongodb::error::Result<bool> {
        self.handles.delete_one(doc! { "_id": &handle.id, "expires_at": { "$lte": DateTime::now() } }).await?;
        match self.handles.insert_one(handle).await {
            Ok(_) => Ok(true),
            Err(error) if matches!(error.kind.as_ref(), ErrorKind::Write(WriteFailure::WriteError(write)) if write.code == DUPLICATE_KEY) => {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    /// Takes the card under an id and deletes it in the same operation, so only one claim gets it.
    pub async fn take(&self, id: &str) -> mongodb::error::Result<Option<HandleDoc>> {
        self.handles.find_one_and_delete(doc! { "_id": id, "expires_at": { "$gt": DateTime::now() } }).await
    }
}
