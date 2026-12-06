use std::time::Duration;

use mongodb::bson::{DateTime, doc};
use mongodb::options::IndexOptions;
use mongodb::{Collection, Database, IndexModel};
use serde::{Deserialize, Serialize};

use crate::ttl::ensure_ttl;

/// Issuance records outlive their day by this much, then are deleted.
const ISSUANCE_KEPT: Duration = Duration::from_secs(3 * 86_400);

#[derive(Serialize, Deserialize)]
struct IssuanceDoc {
    device_id: String,
    day: i64,
    count: i64,
    created_at: DateTime,
}

/// A tag a presentation spent: unique per context, deleted once the context is over.
#[derive(Serialize, Deserialize)]
struct TagDoc {
    #[serde(with = "serde_bytes")]
    context: Vec<u8>,
    #[serde(with = "serde_bytes")]
    tag: Vec<u8>,
    expires_at: DateTime,
}

#[derive(Clone)]
pub struct CredentialsRepo {
    issuances: Collection<IssuanceDoc>,
    tags: Collection<TagDoc>,
}

impl CredentialsRepo {
    pub fn new(db: &Database) -> Self {
        Self { issuances: db.collection("credential_issuances"), tags: db.collection("credential_tags") }
    }

    /// Counts an issuance to a device for a day and returns how many it now took that day.
    pub async fn count_issuance(&self, device_id: &str, day: u64) -> mongodb::error::Result<i64> {
        let filter = doc! { "device_id": device_id, "day": day as i64 };
        let update = doc! { "$inc": { "count": 1 }, "$setOnInsert": { "created_at": DateTime::now() } };
        let doc = self
            .issuances
            .find_one_and_update(filter, update)
            .upsert(true)
            .return_document(mongodb::options::ReturnDocument::After)
            .await?;
        Ok(doc.map_or(1, |doc| doc.count))
    }

    /// Deletes the issuance records of a device.
    pub async fn delete_device(&self, device_id: &str) -> mongodb::error::Result<()> {
        self.issuances.delete_many(doc! { "device_id": device_id }).await.map(|_| ())
    }

    /// Stores a spent tag; false when the context already holds it.
    pub async fn spend(&self, context: &[u8], tag: &[u8], expires_at: DateTime) -> mongodb::error::Result<bool> {
        let entry = TagDoc { context: context.to_vec(), tag: tag.to_vec(), expires_at };
        match self.tags.insert_one(&entry).await {
            Ok(_) => Ok(true),
            Err(error) if matches!(error.kind.as_ref(), mongodb::error::ErrorKind::Write(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub async fn ensure_indexes(&self) -> mongodb::error::Result<()> {
        let unique = || IndexOptions::builder().unique(true).build();
        let issuance_key = doc! { "device_id": 1, "day": 1 };
        self.issuances.create_index(IndexModel::builder().keys(issuance_key).options(unique()).build()).await?;
        ensure_ttl(&self.issuances, "created_at", ISSUANCE_KEPT).await?;
        self.tags.create_index(IndexModel::builder().keys(doc! { "context": 1, "tag": 1 }).options(unique()).build()).await?;
        ensure_ttl(&self.tags, "expires_at", Duration::ZERO).await?;
        Ok(())
    }
}
