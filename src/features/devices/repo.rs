//! Devices: a signing key and a token. The relay keeps no name, no kind and no list of the
//! rooms a device is in.

use mongodb::bson::{DateTime, doc};
use mongodb::options::IndexOptions;
use mongodb::{Collection, Database, IndexModel};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceDoc {
    #[serde(rename = "_id")]
    pub id: String,
    #[serde(with = "serde_bytes")]
    pub public_key: Vec<u8>,
    pub token_hash: String,
    pub created_at: DateTime,
}

#[derive(Clone)]
pub struct DevicesRepo {
    col: Collection<DeviceDoc>,
}

impl DevicesRepo {
    pub fn new(db: &Database) -> Self {
        Self { col: db.collection("devices") }
    }

    pub async fn insert(&self, device: &DeviceDoc) -> mongodb::error::Result<()> {
        self.col.insert_one(device).await.map(|_| ())
    }

    pub async fn by_token_hash(&self, token_hash: &str) -> mongodb::error::Result<Option<DeviceDoc>> {
        self.col.find_one(doc! { "token_hash": token_hash }).await
    }

    pub async fn delete(&self, device_id: &str) -> mongodb::error::Result<()> {
        self.col.delete_one(doc! { "_id": device_id }).await.map(|_| ())
    }

    pub async fn ensure_indexes(&self) -> mongodb::error::Result<()> {
        let unique = IndexOptions::builder().unique(true).build();
        self.col.create_index(IndexModel::builder().keys(doc! { "token_hash": 1 }).options(unique).build()).await?;
        Ok(())
    }
}
