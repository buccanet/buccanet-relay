//! Wake handles under their spot: a room, a mailbox or a join request. A handle is a random id,
//! a push token sealed to the gateway, the hash of its device's secret, its interval and the
//! time of its last wake. Nothing names a device.

use std::time::Duration;

use futures::TryStreamExt;
use mongodb::bson::spec::BinarySubtype;
use mongodb::bson::{Binary, DateTime, doc};
use mongodb::{Collection, Database, IndexModel};
use serde::{Deserialize, Serialize};

use crate::ttl::ensure_ttl;

/// Where a handle waits for something to wake its device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Spot<'a> {
    Room(&'a str),
    Mailbox(&'a str),
    Request(&'a str),
}

impl Spot<'_> {
    pub fn key(&self) -> String {
        match self {
            Spot::Room(id) => format!("room:{id}"),
            Spot::Mailbox(id) => format!("mailbox:{id}"),
            Spot::Request(id) => format!("request:{id}"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WakeDoc {
    /// The handle id, in base64.
    #[serde(rename = "_id")]
    pub id: String,
    pub spot: String,
    #[serde(with = "serde_bytes")]
    pub sealed: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub secret_hash: Vec<u8>,
    /// Seconds between two wakes.
    pub interval: i64,
    pub woken_at: DateTime,
    /// The wake that last took the handle, so a claim reads back only what it took.
    #[serde(default)]
    pub claim: Option<String>,
    /// When the handle goes, unless its device registers it again.
    pub expires_at: DateTime,
}

/// What a registration does to a handle id the relay may hold already.
#[derive(Debug, PartialEq, Eq)]
pub enum Registered {
    Stored,
    /// The id is held under another secret, or in another spot.
    Taken,
}

#[derive(Clone)]
pub struct WakesRepo {
    wakes: Collection<WakeDoc>,
}

impl WakesRepo {
    pub fn new(db: &Database) -> Self {
        Self { wakes: db.collection("wakes") }
    }

    pub async fn ensure_indexes(&self) -> mongodb::error::Result<()> {
        ensure_ttl(&self.wakes, "expires_at", Duration::ZERO).await?;
        self.wakes.create_index(IndexModel::builder().keys(doc! { "spot": 1 }).build()).await?;
        self.wakes.create_index(IndexModel::builder().keys(doc! { "claim": 1 }).build()).await.map(|_| ())
    }

    pub async fn by_id(&self, id: &str) -> mongodb::error::Result<Option<WakeDoc>> {
        self.wakes.find_one(doc! { "_id": id }).await
    }

    pub async fn count(&self, spot: &str) -> mongodb::error::Result<u64> {
        self.wakes.count_documents(doc! { "spot": spot }).await
    }

    /// Stores a handle, or replaces the one under its id when the secret and the spot match. A
    /// replaced handle keeps the time of its last wake.
    pub async fn register(&self, wake: &WakeDoc) -> mongodb::error::Result<Registered> {
        let held = self.by_id(&wake.id).await?;
        if held.as_ref().is_some_and(|held| held.secret_hash != wake.secret_hash || held.spot != wake.spot) {
            return Ok(Registered::Taken);
        }
        let woken_at = held.map_or(wake.woken_at, |held| held.woken_at);
        let stored = WakeDoc { woken_at, ..wake.clone() };
        self.wakes.replace_one(doc! { "_id": &wake.id }, &stored).upsert(true).await?;
        Ok(Registered::Stored)
    }

    /// Deletes a handle its device takes back; true when the secret was the handle's.
    pub async fn delete(&self, id: &str, secret_hash: &[u8]) -> mongodb::error::Result<bool> {
        let secret_hash = Binary { subtype: BinarySubtype::Generic, bytes: secret_hash.to_vec() };
        let deleted = self.wakes.delete_one(doc! { "_id": id, "secret_hash": secret_hash }).await?;
        Ok(deleted.deleted_count == 1)
    }

    pub async fn delete_ids(&self, ids: &[String]) -> mongodb::error::Result<()> {
        self.wakes.delete_many(doc! { "_id": { "$in": ids } }).await.map(|_| ())
    }

    pub async fn delete_spot(&self, spot: &str) -> mongodb::error::Result<()> {
        self.wakes.delete_many(doc! { "spot": spot }).await.map(|_| ())
    }

    /// Takes the handles of a spot whose interval has passed since their last wake, and marks
    /// them woken now. Two wakes at once never take the same handle.
    pub async fn claim_due(&self, spot: &str, now: DateTime) -> mongodb::error::Result<Vec<WakeDoc>> {
        let claim = uuid::Uuid::new_v4().to_string();
        let due = doc! { "$lte": [{ "$add": ["$woken_at", { "$multiply": ["$interval", 1000] }] }, now] };
        let filter = doc! { "spot": spot, "$expr": due };
        self.wakes.update_many(filter, doc! { "$set": { "woken_at": now, "claim": &claim } }).await?;
        self.wakes.find(doc! { "claim": &claim }).await?.try_collect().await
    }
}
