//! Appending to a room's log against a real MongoDB, in a database of its own that the test drops.
//! Run `BUCCANET_TEST_MONGODB=mongodb://127.0.0.1:27017 cargo test log -- --ignored`.

use buccanet_protocol::api::RoomPolicy;
use buccanet_protocol::log::LogBody;
use mongodb::bson::DateTime;

use super::appending::Appender;
use super::repo::EntryDoc;
use crate::config::Config;
use crate::features::keys::KeysSecret;
use crate::features::rooms::repo::{EpochDoc, RoomDoc};
use crate::state::AppState;

async fn relay() -> (AppState, String) {
    let uri = std::env::var("BUCCANET_TEST_MONGODB").expect("BUCCANET_TEST_MONGODB names a local MongoDB");
    let db = format!("buccanet_test_log_{}", uuid::Uuid::new_v4().simple());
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

fn room() -> RoomDoc {
    let policy = RoomPolicy { approval: true, max_members: 32, agent_burst: 0 };
    let created_at = DateTime::now();
    RoomDoc {
        id: "room".into(),
        group_id: vec![1],
        policy,
        epoch: 0,
        last_seq: 0,
        member_count: 1,
        admins: Vec::new(),
        created_at,
        listed: false,
    }
}

#[tokio::test]
#[ignore = "needs a local MongoDB named by BUCCANET_TEST_MONGODB"]
async fn a_room_counted_behind_its_log_takes_the_next_free_seq() {
    let (state, db) = relay().await;
    let first = EpochDoc { room_id: "room".into(), epoch: 0, access_hash: vec![0; 32], from_seq: 1 };
    state.rooms.insert(&room(), &first).await.unwrap();
    // An entry stored without the room counting it, as when a request ends between the two.
    let stray = buccanet_protocol::log::LogEntry { seq: 1, epoch: 0, body: LogBody::RequestArrived { request_id: "r".into() } };
    assert!(state.log.insert(&EntryDoc::new("room", &stray, None)).await.unwrap());
    assert!(!state.log.insert(&EntryDoc::new("room", &stray, None)).await.unwrap(), "a seq is taken once");

    let mut log = Appender::lock(&state, "room").await.unwrap();
    let next = log.push(LogBody::RequestArrived { request_id: "s".into() }, None).await.unwrap();
    assert_eq!(next.seq, 2, "the room is counted again from its log");
    assert_eq!(state.rooms.by_id("room").await.unwrap().unwrap().last_seq, 2);
    drop(log);
    mongodb::Client::with_uri_str(std::env::var("BUCCANET_TEST_MONGODB").unwrap()).await.unwrap().database(&db).drop().await.unwrap();
}
