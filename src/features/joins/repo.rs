use std::time::Duration;

use buccanet_protocol::api::{RequestState, RoomPolicy};
use buccanet_protocol::join_seal::SealedFor;
use futures::TryStreamExt;
use mongodb::bson::{DateTime, doc, to_bson};
use mongodb::options::IndexOptions;
use mongodb::{Collection, Database, IndexModel};
use serde::{Deserialize, Serialize};

use crate::features::rooms::policy::RequestVia;

/// Join requests, decided or not, are deleted after this long.
const REQUEST_KEPT: Duration = Duration::from_secs(2 * 86_400);
/// A pending request older than this is no longer offered to the admins.
pub const PENDING_FOR_MS: i64 = 86_400_000;
/// An expired invite still answers "expired" for this long, then is deleted.
const EXPIRED_INVITE_KEPT: Duration = Duration::from_secs(7 * 86_400);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InviteDoc {
    #[serde(rename = "_id")]
    pub id: String,
    pub room_id: String,
    pub token_hash: String,
    pub expires_at: DateTime,
    pub revoked: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RequestDoc {
    #[serde(rename = "_id")]
    pub id: String,
    pub room_id: String,
    /// The request sealed for each admin request key, as JSON; the relay never opens it.
    pub sealed: String,
    #[serde(with = "serde_bytes")]
    pub secret_hash: Vec<u8>,
    pub state: RequestState,
    pub via: RequestVia,
    pub created_at: DateTime,
    #[serde(default, with = "serde_bytes")]
    pub welcome: Option<Vec<u8>>,
    #[serde(default)]
    pub policy: Option<RoomPolicy>,
    #[serde(default)]
    pub start_seq: Option<i64>,
    #[serde(default)]
    pub post_limit: Option<i64>,
}

impl RequestDoc {
    pub fn sealed(&self) -> Vec<SealedFor> {
        serde_json::from_str(&self.sealed).unwrap_or_default()
    }
}

/// What an approval stores for the requester to pick up.
pub struct Approval {
    pub welcome: Vec<u8>,
    pub policy: RoomPolicy,
    pub start_seq: i64,
    pub post_limit: i64,
}

#[derive(Clone)]
pub struct JoinsRepo {
    invites: Collection<InviteDoc>,
    requests: Collection<RequestDoc>,
}

impl JoinsRepo {
    pub fn new(db: &Database) -> Self {
        Self { invites: db.collection("invites"), requests: db.collection("join_requests") }
    }

    pub async fn insert_invite(&self, invite: &InviteDoc) -> mongodb::error::Result<()> {
        self.invites.insert_one(invite).await.map(|_| ())
    }

    pub async fn invite_by_token_hash(&self, token_hash: &str) -> mongodb::error::Result<Option<InviteDoc>> {
        self.invites.find_one(doc! { "token_hash": token_hash }).await
    }

    pub async fn revoke_invite(&self, room_id: &str, invite_id: &str) -> mongodb::error::Result<bool> {
        let result = self.invites.update_one(doc! { "_id": invite_id, "room_id": room_id }, doc! { "$set": { "revoked": true } }).await?;
        Ok(result.matched_count == 1)
    }

    pub async fn insert_request(&self, request: &RequestDoc) -> mongodb::error::Result<()> {
        self.requests.insert_one(request).await.map(|_| ())
    }

    pub async fn request(&self, id: &str) -> mongodb::error::Result<Option<RequestDoc>> {
        self.requests.find_one(doc! { "_id": id }).await
    }

    fn fresh() -> DateTime {
        DateTime::from_millis(DateTime::now().timestamp_millis() - PENDING_FOR_MS)
    }

    /// Requests waiting in a room, oldest first, younger than a day.
    pub async fn pending(&self, room_id: &str) -> mongodb::error::Result<Vec<RequestDoc>> {
        let filter = doc! { "room_id": room_id, "state": "pending", "created_at": { "$gt": Self::fresh() } };
        self.requests.find(filter).sort(doc! { "created_at": 1 }).await?.try_collect().await
    }

    /// Requests waiting in the room that came the way `via` says.
    pub async fn count_pending(&self, room_id: &str, via: RequestVia) -> mongodb::error::Result<u64> {
        let via = to_bson(&via).expect("via always serializes");
        let filter = doc! { "room_id": room_id, "state": "pending", "via": via, "created_at": { "$gt": Self::fresh() } };
        self.requests.count_documents(filter).await
    }

    /// Approves a request still pending in the room; false when it was decided already.
    pub async fn approve(&self, room_id: &str, id: &str, approval: Approval) -> mongodb::error::Result<bool> {
        let policy = to_bson(&approval.policy).expect("policies serialize");
        let welcome = mongodb::bson::Binary { subtype: mongodb::bson::spec::BinarySubtype::Generic, bytes: approval.welcome };
        let set = doc! {
            "state": "approved",
            "welcome": welcome,
            "policy": policy,
            "start_seq": approval.start_seq,
            "post_limit": approval.post_limit,
        };
        let result = self.requests.update_one(doc! { "_id": id, "room_id": room_id, "state": "pending" }, doc! { "$set": set }).await?;
        Ok(result.modified_count == 1)
    }

    pub async fn reject(&self, room_id: &str, id: &str) -> mongodb::error::Result<bool> {
        let filter = doc! { "_id": id, "room_id": room_id, "state": "pending" };
        Ok(self.requests.update_one(filter, doc! { "$set": { "state": "rejected" } }).await?.modified_count == 1)
    }

    pub async fn ensure_indexes(&self) -> mongodb::error::Result<()> {
        let unique = IndexOptions::builder().unique(true).build();
        self.invites.create_index(IndexModel::builder().keys(doc! { "token_hash": 1 }).options(unique).build()).await?;
        let invites_ttl = IndexOptions::builder().expire_after(EXPIRED_INVITE_KEPT).build();
        self.invites.create_index(IndexModel::builder().keys(doc! { "expires_at": 1 }).options(invites_ttl).build()).await?;
        self.requests.create_index(IndexModel::builder().keys(doc! { "room_id": 1, "state": 1, "created_at": 1 }).build()).await?;
        let requests_ttl = IndexOptions::builder().expire_after(REQUEST_KEPT).build();
        self.requests.create_index(IndexModel::builder().keys(doc! { "created_at": 1 }).options(requests_ttl).build()).await?;
        Ok(())
    }
}
