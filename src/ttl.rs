//! TTL indexes that follow the configuration: when a retention changes, the index takes the new
//! expiry in place, where creating it again would fail on the old one's options.

use std::time::Duration;

use mongodb::bson::doc;
use mongodb::error::ErrorKind;
use mongodb::options::IndexOptions;
use mongodb::{Collection, IndexModel};

/// MongoDB's code for an index that exists with other options.
const INDEX_OPTIONS_CONFLICT: i32 = 85;

/// Ensures a TTL index on `field` that deletes documents `ttl` after its value.
pub async fn ensure_ttl<T: Send + Sync>(col: &Collection<T>, field: &str, ttl: Duration) -> mongodb::error::Result<()> {
    let options = IndexOptions::builder().expire_after(ttl).build();
    match col.create_index(IndexModel::builder().keys(doc! { field: 1 }).options(options).build()).await {
        Ok(_) => Ok(()),
        Err(error) if matches!(error.kind.as_ref(), ErrorKind::Command(command) if command.code == INDEX_OPTIONS_CONFLICT) => {
            let namespace = col.namespace();
            let index = doc! { "keyPattern": { field: 1 }, "expireAfterSeconds": ttl.as_secs() as i64 };
            col.client().database(&namespace.db).run_command(doc! { "collMod": &namespace.coll, "index": index }).await.map(|_| ())
        }
        Err(error) => Err(error),
    }
}
