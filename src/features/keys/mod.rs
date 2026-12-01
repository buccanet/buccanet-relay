//! The relay's own keys: the Ed25519 key that certifies devices and the key that issues day
//! credentials. Generated on first start and kept in the database, so a restart keeps every
//! certificate and credential valid.

use std::sync::Arc;

use buccanet_credentials::{IssuerKey, IssuerPublic};
use buccanet_protocol::crypto;
use mongodb::bson::doc;
use mongodb::{Collection, Database};
use serde::{Deserialize, Serialize};

const KEYS_ID: &str = "relay";

#[derive(Serialize, Deserialize)]
struct KeysDoc {
    #[serde(rename = "_id")]
    id: String,
    #[serde(with = "serde_bytes")]
    certificate_private: Vec<u8>,
    #[serde(with = "serde_bytes")]
    certificate_public: Vec<u8>,
    #[serde(with = "serde_bytes")]
    issuer: Vec<u8>,
}

pub struct RelayKeys {
    pub certificate_private: Vec<u8>,
    pub certificate_public: Vec<u8>,
    pub issuer: IssuerKey,
    pub issuer_public: IssuerPublic,
}

#[derive(Debug, thiserror::Error)]
pub enum KeysError {
    #[error("database: {0}")]
    Database(#[from] mongodb::error::Error),
    #[error("the stored relay keys are not valid")]
    Invalid,
}

/// The relay's keys, created the first time the relay starts on a database.
pub async fn load(db: &Database) -> Result<Arc<RelayKeys>, KeysError> {
    let col: Collection<KeysDoc> = db.collection("relay_keys");
    if col.find_one(doc! { "_id": KEYS_ID }).await?.is_none() {
        let (certificate_private, certificate_public) = crypto::new_signing_key().map_err(|_| KeysError::Invalid)?;
        let fresh = KeysDoc { id: KEYS_ID.into(), certificate_private, certificate_public, issuer: IssuerKey::generate().to_bytes() };
        // A relay starting at the same time may have stored its keys first; then those win.
        let _ = col.insert_one(&fresh).await;
    }
    let stored = col.find_one(doc! { "_id": KEYS_ID }).await?.ok_or(KeysError::Invalid)?;
    let issuer = IssuerKey::from_bytes(&stored.issuer).map_err(|_| KeysError::Invalid)?;
    let issuer_public = issuer.public();
    Ok(Arc::new(RelayKeys {
        certificate_private: stored.certificate_private,
        certificate_public: stored.certificate_public,
        issuer,
        issuer_public,
    }))
}
