//! The relay's own keys: the Ed25519 key that certifies devices and the key that issues day
//! credentials. Generated on first start and kept in the database, so a restart keeps every
//! certificate and credential valid. The private halves are sealed under `RELAY_KEYS_SECRET`
//! (`sealing.rs`); the database holds them only in that form.

mod sealing;

use std::sync::Arc;

use buccanet_credentials::{IssuerKey, IssuerPublic};
use buccanet_protocol::crypto;
use mongodb::bson::{Binary, doc, spec::BinarySubtype};
use mongodb::{Collection, Database};
use serde::{Deserialize, Serialize};

pub use sealing::KeysSecret;
use sealing::{PrivateKeys, SealError};

const KEYS_ID: &str = "relay";

#[derive(Serialize, Deserialize)]
struct KeysDoc {
    #[serde(rename = "_id")]
    id: String,
    #[serde(with = "serde_bytes")]
    certificate_public: Vec<u8>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "serde_bytes")]
    sealed: Option<Vec<u8>>,
    /// The private keys in clear, as relays before the sealing stored them; sealed on start.
    #[serde(default, skip_serializing_if = "Option::is_none", with = "serde_bytes")]
    certificate_private: Option<Vec<u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none", with = "serde_bytes")]
    issuer: Option<Vec<u8>>,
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
    #[error(transparent)]
    Sealed(#[from] SealError),
    #[error("the stored relay keys are not valid")]
    Invalid,
}

/// The relay's keys, created the first time the relay starts on a database.
pub async fn load(db: &Database, secret: &KeysSecret) -> Result<Arc<RelayKeys>, KeysError> {
    let col: Collection<KeysDoc> = db.collection("relay_keys");
    if col.find_one(doc! { "_id": KEYS_ID }).await?.is_none() {
        create(&col, secret).await?;
    }
    let stored = col.find_one(doc! { "_id": KEYS_ID }).await?.ok_or(KeysError::Invalid)?;
    let private = match (&stored.sealed, stored.certificate_private.clone(), stored.issuer.clone()) {
        (Some(sealed), _, _) => sealing::open(secret, sealed)?,
        (None, Some(certificate_private), Some(issuer)) => seal_stored(&col, secret, PrivateKeys { certificate_private, issuer }).await?,
        _ => return Err(KeysError::Invalid),
    };
    let issuer = IssuerKey::from_bytes(&private.issuer).map_err(|_| KeysError::Invalid)?;
    let issuer_public = issuer.public();
    Ok(Arc::new(RelayKeys {
        certificate_private: private.certificate_private,
        certificate_public: stored.certificate_public,
        issuer,
        issuer_public,
    }))
}

async fn create(col: &Collection<KeysDoc>, secret: &KeysSecret) -> Result<(), KeysError> {
    let (certificate_private, certificate_public) = crypto::new_signing_key().map_err(|_| KeysError::Invalid)?;
    let private = PrivateKeys { certificate_private, issuer: IssuerKey::generate().to_bytes() };
    let fresh = KeysDoc {
        id: KEYS_ID.into(),
        certificate_public,
        sealed: Some(sealing::seal(secret, &private)?),
        certificate_private: None,
        issuer: None,
    };
    // A relay starting at the same time may have stored its keys first; then those win.
    let _ = col.insert_one(&fresh).await;
    Ok(())
}

/// Replaces keys stored in clear with their sealed form, in one update.
async fn seal_stored(col: &Collection<KeysDoc>, secret: &KeysSecret, private: PrivateKeys) -> Result<PrivateKeys, KeysError> {
    let sealed = Binary { subtype: BinarySubtype::Generic, bytes: sealing::seal(secret, &private)? };
    col.update_one(doc! { "_id": KEYS_ID }, doc! { "$set": { "sealed": sealed }, "$unset": { "certificate_private": "", "issuer": "" } })
        .await?;
    tracing::info!("sealed the relay keys stored in clear");
    Ok(private)
}
