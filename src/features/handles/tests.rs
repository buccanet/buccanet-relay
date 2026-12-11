//! The friend name routes against a real MongoDB, each test in a database of its own that it drops.
//! Run `BUCCANET_TEST_MONGODB=mongodb://127.0.0.1:27017 cargo test handles -- --ignored`.

use buccanet_credentials::{Credential, Issuance, context};
use buccanet_protocol::api::codes;
use buccanet_protocol::handle::{ClaimHandle, CreateHandle};
use mongodb::bson::DateTime;

use super::repo::HandleDoc;
use super::service::{claim, create};
use crate::config::Config;
use crate::features::credentials::service::{LIMITS, today};
use crate::features::keys::KeysSecret;
use crate::state::AppState;

const CLIENT: &str = "203.0.113.7";

/// A relay on a fresh database, and that database's name.
async fn relay() -> (AppState, String) {
    let uri = std::env::var("BUCCANET_TEST_MONGODB").expect("BUCCANET_TEST_MONGODB names a local MongoDB");
    let db = format!("buccanet_test_handles_{}", uuid::Uuid::new_v4().simple());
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
        wake_gateway: None,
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

/// Today's credential of a new device.
fn credential(state: &AppState) -> Credential {
    let issuance = Issuance::start(&state.keys.issuer_public).unwrap();
    let reply = state.keys.issuer.issue(&issuance.request, today()).unwrap();
    issuance.finish(&reply).unwrap()
}

fn leave(held: &Credential, counter: u32, id: [u8; 32], sealed: &[u8]) -> CreateHandle {
    let presentation = held.present(&context::handle(today()), counter, LIMITS.handle).unwrap();
    CreateHandle { id: id.to_vec(), sealed: sealed.to_vec(), presentation }
}

fn take(held: &Credential, counter: u32, id: [u8; 32]) -> ClaimHandle {
    ClaimHandle { id: id.to_vec(), presentation: held.present(&context::handle_claim(today()), counter, LIMITS.handle_claim).unwrap() }
}

#[tokio::test]
#[ignore = "needs a local MongoDB named by BUCCANET_TEST_MONGODB"]
async fn a_card_goes_to_the_first_claim_only() {
    let (state, db) = relay().await;
    let (ada, bob) = (credential(&state), credential(&state));
    let created = create(&state, CLIENT, leave(&ada, 0, [1; 32], b"card")).await.unwrap();
    let expires = DateTime::parse_rfc3339_str(&created.expires_at).unwrap().timestamp_millis() - DateTime::now().timestamp_millis();
    assert!((590_000..=600_000).contains(&expires), "the card lives ten minutes: {expires} ms");

    assert_eq!(claim(&state, CLIENT, take(&bob, 0, [1; 32])).await.unwrap().sealed, b"card");
    let again = claim(&state, CLIENT, take(&bob, 1, [1; 32])).await.unwrap_err();
    assert_eq!((again.status.as_u16(), again.code), (404, codes::HANDLE_UNKNOWN));
    let never = claim(&state, CLIENT, take(&bob, 2, [2; 32])).await.unwrap_err();
    assert_eq!(never.code, codes::HANDLE_UNKNOWN);
    drop_database(&db).await;
}

#[tokio::test]
#[ignore = "needs a local MongoDB named by BUCCANET_TEST_MONGODB"]
async fn a_live_name_is_taken_and_an_expired_one_is_free() {
    let (state, db) = relay().await;
    let ada = credential(&state);
    create(&state, CLIENT, leave(&ada, 0, [3; 32], b"first")).await.unwrap();
    let taken = create(&state, CLIENT, leave(&ada, 1, [3; 32], b"second")).await.unwrap_err();
    assert_eq!((taken.status.as_u16(), taken.code), (409, codes::HANDLE_TAKEN));

    // A card past its expiry that MongoDB's monitor has not deleted yet.
    let past = DateTime::from_millis(DateTime::now().timestamp_millis() - 1_000);
    let id = buccanet_protocol::b64::encode(&[4; 32]);
    assert!(state.handles.insert(&HandleDoc { id, sealed: b"old".to_vec(), expires_at: past }).await.unwrap());
    let expired = claim(&state, CLIENT, take(&ada, 0, [4; 32])).await.unwrap_err();
    assert_eq!(expired.code, codes::HANDLE_UNKNOWN);
    create(&state, CLIENT, leave(&ada, 2, [4; 32], b"new")).await.unwrap();
    assert_eq!(claim(&state, CLIENT, take(&ada, 1, [4; 32])).await.unwrap().sealed, b"new");
    drop_database(&db).await;
}

#[tokio::test]
#[ignore = "needs a local MongoDB named by BUCCANET_TEST_MONGODB"]
async fn presentations_hold_each_device_to_its_daily_pace() {
    let (state, db) = relay().await;
    let ada = credential(&state);
    create(&state, CLIENT, leave(&ada, 0, [5; 32], b"card")).await.unwrap();
    let repeated = create(&state, CLIENT, leave(&ada, 0, [6; 32], b"card")).await.unwrap_err();
    assert_eq!((repeated.status.as_u16(), repeated.code), (429, codes::RATE_LIMITED), "a counter counts once a day");
    assert!(ada.present(&context::handle(today()), LIMITS.handle, LIMITS.handle).is_err(), "no counter past the limit");

    let mut wrong_context = take(&ada, 0, [5; 32]);
    wrong_context.presentation = ada.present(&context::handle(today()), 1, LIMITS.handle).unwrap();
    let refused = claim(&state, CLIENT, wrong_context).await.unwrap_err();
    assert_eq!(refused.code, codes::PRESENTATION_REFUSED, "a presentation counts in its own context only");
    let short = create(&state, CLIENT, CreateHandle { id: vec![7; 16], ..leave(&ada, 2, [7; 32], b"card") }).await.unwrap_err();
    assert_eq!(short.code, codes::INVALID_INPUT);
    drop_database(&db).await;
}
