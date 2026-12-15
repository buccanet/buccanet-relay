//! Rooms as the relay knows them: a group id, a policy, the position of the log, a member count
//! and the admins' pseudonymous keys. No member list.

use buccanet_protocol::api::{AdminKey, RoomPolicy};
use mongodb::bson::{Binary, DateTime, doc, spec::BinarySubtype};
use mongodb::options::IndexOptions;
use mongodb::{Collection, Database, IndexModel};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AdminKeyDoc {
    #[serde(with = "serde_bytes")]
    pub key: Vec<u8>,
    #[serde(with = "serde_bytes")]
    pub request_key: Vec<u8>,
}

impl From<&AdminKeyDoc> for AdminKey {
    fn from(doc: &AdminKeyDoc) -> Self {
        AdminKey { key: doc.key.clone(), request_key: doc.request_key.clone() }
    }
}

impl From<AdminKey> for AdminKeyDoc {
    fn from(key: AdminKey) -> Self {
        AdminKeyDoc { key: key.key, request_key: key.request_key }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoomDoc {
    #[serde(rename = "_id")]
    pub id: String,
    #[serde(with = "serde_bytes")]
    pub group_id: Vec<u8>,
    pub policy: RoomPolicy,
    pub epoch: i64,
    pub last_seq: i64,
    pub member_count: i64,
    pub admins: Vec<AdminKeyDoc>,
    pub created_at: DateTime,
    pub listed: bool,
}

impl RoomDoc {
    pub fn is_admin_key(&self, key: &[u8]) -> bool {
        self.admins.iter().any(|admin| admin.key == key)
    }

    pub fn request_keys(&self) -> Vec<Vec<u8>> {
        self.admins.iter().map(|admin| admin.request_key.clone()).collect()
    }
}

/// One epoch of a room: the hash of its access token and the first seq it holds.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EpochDoc {
    pub room_id: String,
    pub epoch: i64,
    #[serde(with = "serde_bytes")]
    pub access_hash: Vec<u8>,
    pub from_seq: i64,
}

/// A nonce an admin request used, kept while its epoch is the room's: a signature covers its epoch, so a request of
/// an earlier epoch is refused anyway.
#[derive(Serialize, Deserialize)]
struct NonceDoc {
    room_id: String,
    epoch: i64,
    #[serde(with = "serde_bytes")]
    nonce: Vec<u8>,
    created_at: DateTime,
}

/// What a commit changes on its room.
pub struct EpochChange {
    pub last_seq: i64,
    pub next_epoch: i64,
    pub member_delta: i64,
}

fn binary(bytes: &[u8]) -> Binary {
    Binary { subtype: BinarySubtype::Generic, bytes: bytes.to_vec() }
}

#[derive(Clone)]
pub struct RoomsRepo {
    rooms: Collection<RoomDoc>,
    epochs: Collection<EpochDoc>,
    nonces: Collection<NonceDoc>,
}

impl RoomsRepo {
    pub fn new(db: &Database) -> Self {
        Self { rooms: db.collection("rooms"), epochs: db.collection("epochs"), nonces: db.collection("admin_nonces") }
    }

    pub async fn insert(&self, room: &RoomDoc, first: &EpochDoc) -> mongodb::error::Result<()> {
        self.rooms.insert_one(room).await?;
        self.epochs.insert_one(first).await.map(|_| ())
    }

    pub async fn by_id(&self, id: &str) -> mongodb::error::Result<Option<RoomDoc>> {
        self.rooms.find_one(doc! { "_id": id }).await
    }

    pub async fn epoch(&self, room_id: &str, epoch: u64) -> mongodb::error::Result<Option<EpochDoc>> {
        self.epochs.find_one(doc! { "room_id": room_id, "epoch": epoch as i64 }).await
    }

    pub async fn set_last_seq(&self, id: &str, last_seq: i64) -> mongodb::error::Result<()> {
        self.rooms.update_one(doc! { "_id": id }, doc! { "$set": { "last_seq": last_seq } }).await.map(|_| ())
    }

    /// Moves a room past a commit: the next epoch, its access hash, and the member count.
    pub async fn advance(&self, id: &str, change: EpochChange, access_hash: &[u8]) -> mongodb::error::Result<()> {
        let epoch =
            EpochDoc { room_id: id.into(), epoch: change.next_epoch, access_hash: access_hash.to_vec(), from_seq: change.last_seq + 1 };
        self.epochs.insert_one(&epoch).await?;
        let update = doc! {
            "$set": { "epoch": change.next_epoch, "last_seq": change.last_seq },
            "$inc": { "member_count": change.member_delta },
        };
        self.rooms.update_one(doc! { "_id": id }, update).await.map(|_| ())
    }

    pub async fn add_admin_key(&self, id: &str, admin: &AdminKeyDoc) -> mongodb::error::Result<()> {
        let admin = mongodb::bson::to_bson(admin).expect("admin keys serialize");
        self.rooms.update_one(doc! { "_id": id }, doc! { "$addToSet": { "admins": admin } }).await.map(|_| ())
    }

    pub async fn drop_admin_keys(&self, id: &str, keys: &[Vec<u8>]) -> mongodb::error::Result<()> {
        let keys: Vec<Binary> = keys.iter().map(|key| binary(key)).collect();
        self.rooms.update_one(doc! { "_id": id }, doc! { "$pull": { "admins": { "key": { "$in": keys } } } }).await.map(|_| ())
    }

    pub async fn set_policy(&self, id: &str, policy: &RoomPolicy) -> mongodb::error::Result<()> {
        let policy = mongodb::bson::to_bson(policy).expect("policies serialize");
        self.rooms.update_one(doc! { "_id": id }, doc! { "$set": { "policy": policy } }).await.map(|_| ())
    }

    pub async fn set_listed(&self, id: &str, listed: bool) -> mongodb::error::Result<()> {
        self.rooms.update_one(doc! { "_id": id }, doc! { "$set": { "listed": listed } }).await.map(|_| ())
    }

    /// Records an admin request nonce of an epoch; false when the room saw it already.
    pub async fn use_nonce(&self, room_id: &str, epoch: u64, nonce: &[u8]) -> mongodb::error::Result<bool> {
        let entry = NonceDoc { room_id: room_id.into(), epoch: epoch as i64, nonce: nonce.to_vec(), created_at: DateTime::now() };
        match self.nonces.insert_one(&entry).await {
            Ok(_) => Ok(true),
            Err(error) if matches!(error.kind.as_ref(), mongodb::error::ErrorKind::Write(_)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Forgets the nonces of epochs a room left.
    pub async fn forget_nonces(&self, room_id: &str, before_epoch: i64) -> mongodb::error::Result<()> {
        self.nonces.delete_many(doc! { "room_id": room_id, "epoch": { "$lt": before_epoch } }).await.map(|_| ())
    }

    pub async fn ensure_indexes(&self) -> mongodb::error::Result<()> {
        let unique = || IndexOptions::builder().unique(true).build();
        self.rooms.create_index(IndexModel::builder().keys(doc! { "group_id": 1 }).options(unique()).build()).await?;
        self.epochs.create_index(IndexModel::builder().keys(doc! { "room_id": 1, "epoch": 1 }).options(unique()).build()).await?;
        self.nonces.create_index(IndexModel::builder().keys(doc! { "room_id": 1, "nonce": 1 }).options(unique()).build()).await?;
        // Nonces lived two days until 1 December 2026, which let a room that stayed in one epoch longer take a replay.
        if self.nonces.list_index_names().await?.iter().any(|name| name == "created_at_1") {
            self.nonces.drop_index("created_at_1").await?;
        }
        Ok(())
    }
}
