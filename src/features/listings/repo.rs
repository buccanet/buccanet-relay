use futures::TryStreamExt;
use mongodb::bson::{DateTime, doc};
use mongodb::options::IndexOptions;
use mongodb::{Collection, Database, IndexModel};
use serde::{Deserialize, Serialize};

/// A public listing: its slug is the document id, so one slug names one room.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ListingDoc {
    #[serde(rename = "_id")]
    pub slug: String,
    pub room_id: String,
    pub title: String,
    pub description: String,
    /// The Ed25519 key that owns the slug: only it moves the slug to another room.
    #[serde(with = "serde_bytes")]
    pub owner_key: Vec<u8>,
    pub updated_at: DateTime,
}

#[derive(Clone)]
pub struct ListingsRepo {
    col: Collection<ListingDoc>,
}

impl ListingsRepo {
    pub fn new(db: &Database) -> Self {
        Self { col: db.collection("listings") }
    }

    pub async fn by_slug(&self, slug: &str) -> mongodb::error::Result<Option<ListingDoc>> {
        self.col.find_one(doc! { "_id": slug }).await
    }

    pub async fn of_room(&self, room_id: &str) -> mongodb::error::Result<Vec<ListingDoc>> {
        self.col.find(doc! { "room_id": room_id }).await?.try_collect().await
    }

    /// Stores a new slug; fails with a duplicate key error when the slug is taken.
    pub async fn insert(&self, listing: &ListingDoc) -> mongodb::error::Result<()> {
        self.col.insert_one(listing).await.map(|_| ())
    }

    /// Points a slug at `listing` while the same owner key holds it.
    pub async fn replace(&self, listing: &ListingDoc) -> mongodb::error::Result<bool> {
        let filter = doc! { "_id": &listing.slug, "owner_key": mongodb::bson::Binary { subtype: mongodb::bson::spec::BinarySubtype::Generic, bytes: listing.owner_key.clone() } };
        Ok(self.col.replace_one(filter, listing).await?.matched_count == 1)
    }

    pub async fn delete_room(&self, room_id: &str) -> mongodb::error::Result<()> {
        self.col.delete_many(doc! { "room_id": room_id }).await.map(|_| ())
    }

    pub async fn all(&self) -> mongodb::error::Result<Vec<ListingDoc>> {
        self.col.find(doc! {}).await?.try_collect().await
    }

    pub async fn delete(&self, slug: &str) -> mongodb::error::Result<()> {
        self.col.delete_one(doc! { "_id": slug }).await.map(|_| ())
    }

    pub async fn ensure_indexes(&self) -> mongodb::error::Result<()> {
        self.col.create_index(IndexModel::builder().keys(doc! { "room_id": 1 }).options(IndexOptions::builder().build()).build()).await?;
        Ok(())
    }
}
