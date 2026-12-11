//! Wake handles against a real MongoDB, each test in a database of its own that it drops.
//! Run `BUCCANET_TEST_MONGODB=mongodb://127.0.0.1:27017 cargo test wakes -- --ignored`.

use buccanet_protocol::api::codes;
use buccanet_protocol::b64;
use buccanet_protocol::crypto::sha256;
use buccanet_protocol::wake::WakeHandle;
use mongodb::bson::DateTime;

use super::repo::{Registered, Spot, WakeDoc};
use super::service::register_request;
use crate::config::{Config, WakeGatewaySettings};
use crate::features::keys::KeysSecret;
use crate::state::AppState;

/// A relay with a gateway on a fresh database, and that database's name.
async fn relay() -> (AppState, String) {
    let uri = std::env::var("BUCCANET_TEST_MONGODB").expect("BUCCANET_TEST_MONGODB names a local MongoDB");
    let db = format!("buccanet_test_wakes_{}", uuid::Uuid::new_v4().simple());
    let config = Config {
        bind: "127.0.0.1:0".parse().unwrap(),
        mongodb_uri: uri,
        mongodb_db: db.clone(),
        public_origin: "http://localhost:8759".into(),
        message_ttl_days: 30,
        static_dir: None,
        client_ip_header: None,
        keys_secret: KeysSecret::from_base64("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA").unwrap(),
        reports_email: None,
        wake_gateway: Some(WakeGatewaySettings { url: "http://127.0.0.1:9/wake".into(), token: "t".into(), public_key: vec![7; 32] }),
        limits_scale: 1,
    };
    let state = AppState::connect(&config).await.unwrap();
    state.ensure_indexes().await.unwrap();
    (state, db)
}

async fn drop_database(name: &str) {
    let uri = std::env::var("BUCCANET_TEST_MONGODB").unwrap();
    mongodb::Client::with_uri_str(uri).await.unwrap().database(name).drop().await.unwrap();
}

fn wake(id: &str, secret: &[u8], interval: i64) -> WakeDoc {
    WakeDoc {
        id: id.into(),
        spot: Spot::Room("room").key(),
        sealed: vec![1, 2, 3],
        secret_hash: sha256(secret),
        interval,
        woken_at: DateTime::from_millis(0),
        claim: None,
        expires_at: DateTime::from_millis(DateTime::now().timestamp_millis() + 86_400_000),
    }
}

#[tokio::test]
#[ignore = "needs a local MongoDB named by BUCCANET_TEST_MONGODB"]
async fn a_handle_wakes_once_per_interval_and_only_its_secret_replaces_or_deletes_it() {
    let (state, db) = relay().await;
    let spot = Spot::Room("room").key();
    assert_eq!(state.wakes.register(&wake("a", b"secret", 30)).await.unwrap(), Registered::Stored);
    assert_eq!(state.wakes.register(&wake("b", b"other", 0)).await.unwrap(), Registered::Stored);
    assert_eq!(state.wakes.register(&wake("a", b"stranger", 30)).await.unwrap(), Registered::Taken);

    let now = DateTime::now();
    let mut first: Vec<String> = state.wakes.claim_due(&spot, now).await.unwrap().into_iter().map(|doc| doc.id).collect();
    first.sort();
    assert_eq!(first, ["a", "b"]);
    let again: Vec<String> = state.wakes.claim_due(&spot, now).await.unwrap().into_iter().map(|doc| doc.id).collect();
    assert_eq!(again, ["b"], "a waits its 30 seconds; b has none to wait");

    assert_eq!(state.wakes.register(&wake("a", b"secret", 600)).await.unwrap(), Registered::Stored);
    assert!(state.wakes.claim_due(&spot, now).await.unwrap().iter().all(|doc| doc.id != "a"), "a replaced handle keeps its last wake");

    assert!(!state.wakes.delete("a", &sha256(b"stranger")).await.unwrap());
    assert!(state.wakes.delete("a", &sha256(b"secret")).await.unwrap());
    assert_eq!(state.wakes.count(&spot).await.unwrap(), 1);
    drop_database(&db).await;
}

#[tokio::test]
#[ignore = "needs a local MongoDB named by BUCCANET_TEST_MONGODB"]
async fn a_join_request_keeps_one_well_formed_handle() {
    let (state, db) = relay().await;
    let handle = |id: u8| WakeHandle { handle_id: vec![id; 16], sealed: vec![1; 40], secret_hash: vec![2; 32], interval: 30 };
    register_request(&state, "request", &handle(1)).await.unwrap();
    let error = register_request(&state, "request", &handle(2)).await.unwrap_err();
    assert_eq!(error.code, codes::RATE_LIMITED, "a request holds one handle");
    let short = WakeHandle { interval: 5, ..handle(3) };
    assert_eq!(register_request(&state, "other", &short).await.unwrap_err().code, codes::INVALID_INPUT);
    let held = state.wakes.by_id(&b64::encode(&[1; 16])).await.unwrap().unwrap();
    assert_eq!(held.spot, Spot::Request("request").key());
    drop_database(&db).await;
}
