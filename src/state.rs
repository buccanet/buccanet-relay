use std::sync::Arc;
use std::time::Duration;

use axum::http::HeaderName;
use mongodb::{Client, Database};

use crate::config::Config;
use crate::features::credentials::repo::CredentialsRepo;
use crate::features::delivery::hub::Hub;
use crate::features::devices::repo::DevicesRepo;
use crate::features::handles::repo::HandlesRepo;
use crate::features::joins::repo::JoinsRepo;
use crate::features::keys::{self, KeysError, RelayKeys};
use crate::features::listings::repo::ListingsRepo;
use crate::features::log::repo::LogRepo;
use crate::features::mailboxes::repo::MailboxesRepo;
use crate::features::reports::email::Mailer;
use crate::features::reports::repo::ReportsRepo;
use crate::features::rooms::repo::RoomsRepo;
use crate::features::wakes::gateway::WakeGateway;
use crate::features::wakes::repo::WakesRepo;
use crate::limits::RateLimiter;
use crate::locks::{KeyedGuard, KeyedLocks};

const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(3600);

/// The limits the relay keeps in memory, by device token, client address or room. The limits per
/// member of a room are anonymous credentials (`features/credentials`).
pub struct Limits {
    /// Requests per device on the routes that take a device token.
    pub device: RateLimiter,
    /// New devices per client address.
    pub register: RateLimiter,
    /// Invite previews and listing reads per client address; they need no device.
    pub preview: RateLimiter,
    /// Rooms created per client address.
    pub create: RateLimiter,
    /// Join requests per client address.
    pub join: RateLimiter,
    /// Messages per room.
    pub room: RateLimiter,
    /// Messages per client address, a second line behind the credentials.
    pub post_address: RateLimiter,
    /// Admin requests and reads per client address.
    pub member: RateLimiter,
    /// Signals per room, and per client address: heartbeats, typing and read positions.
    pub signal_room: RateLimiter,
    pub signal_address: RateLimiter,
    /// Mailboxes opened and letters posted per client address.
    pub mailbox_address: RateLimiter,
    pub letter_address: RateLimiter,
    /// Friend names left and claimed per client address, a second line behind the credentials
    /// against anyone who tries names.
    pub handle_address: RateLimiter,
    pub handle_claim_address: RateLimiter,
    /// Reports per device.
    pub report: RateLimiter,
    /// Wake handles registered and taken back per client address.
    pub wake_address: RateLimiter,
}

impl Limits {
    fn new(scale: u32) -> Self {
        let per = |count: u64| count.saturating_mul(u64::from(scale));
        Self {
            device: RateLimiter::new(per(600), MINUTE),
            register: RateLimiter::new(per(30), HOUR),
            preview: RateLimiter::new(per(120), MINUTE),
            create: RateLimiter::new(per(30), HOUR),
            join: RateLimiter::new(per(30), HOUR),
            room: RateLimiter::new(per(300), MINUTE),
            post_address: RateLimiter::new(per(600), MINUTE),
            member: RateLimiter::new(per(1200), MINUTE),
            signal_room: RateLimiter::new(per(600), MINUTE),
            signal_address: RateLimiter::new(per(1200), MINUTE),
            mailbox_address: RateLimiter::new(per(30), HOUR),
            letter_address: RateLimiter::new(per(120), HOUR),
            handle_address: RateLimiter::new(per(30), HOUR),
            handle_claim_address: RateLimiter::new(per(60), HOUR),
            report: RateLimiter::new(per(10), HOUR),
            wake_address: RateLimiter::new(per(600), HOUR),
        }
    }

    fn sweep(&self) {
        let limiters = [
            &self.device,
            &self.register,
            &self.preview,
            &self.create,
            &self.join,
            &self.room,
            &self.post_address,
            &self.member,
            &self.signal_room,
            &self.signal_address,
            &self.mailbox_address,
            &self.letter_address,
            &self.handle_address,
            &self.handle_claim_address,
            &self.report,
            &self.wake_address,
        ];
        for limiter in limiters {
            limiter.sweep();
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum StateError {
    #[error("database: {0}")]
    Database(#[from] mongodb::error::Error),
    #[error("relay keys: {0}")]
    Keys(#[from] KeysError),
}

/// Shared by every request. Cheap to clone.
#[derive(Clone)]
pub struct AppState {
    /// Origin of the web app, used to build invite links.
    pub public_origin: Arc<str>,
    /// Header the reverse proxy sets to the client's address, when one is in front.
    pub client_ip_header: Option<HeaderName>,
    pub keys: Arc<RelayKeys>,
    pub devices: DevicesRepo,
    pub credentials: CredentialsRepo,
    pub rooms: RoomsRepo,
    pub log: LogRepo,
    pub joins: JoinsRepo,
    pub mailboxes: MailboxesRepo,
    pub handles: HandlesRepo,
    pub listings: ListingsRepo,
    pub reports: ReportsRepo,
    /// Sends each report to the operator, when the relay has the settings for it.
    pub mailer: Option<Arc<Mailer>>,
    pub wakes: WakesRepo,
    /// The push gateway that wakes devices, when the relay has the settings for it.
    pub wake_gateway: Option<Arc<WakeGateway>>,
    pub hub: Hub,
    room_locks: KeyedLocks,
    pub limits: Arc<Limits>,
}

impl AppState {
    pub async fn connect(config: &Config) -> Result<Self, StateError> {
        let client = Client::with_uri_str(&config.mongodb_uri).await?;
        let db: Database = client.database(&config.mongodb_db);
        let ttl = Duration::from_secs(config.message_ttl_days * 86_400);
        Ok(Self {
            public_origin: Arc::from(config.public_origin.trim_end_matches('/')),
            client_ip_header: config.client_ip_header.clone(),
            keys: keys::load(&db, &config.keys_secret).await?,
            devices: DevicesRepo::new(&db),
            credentials: CredentialsRepo::new(&db),
            rooms: RoomsRepo::new(&db),
            log: LogRepo::new(&db, ttl),
            joins: JoinsRepo::new(&db),
            mailboxes: MailboxesRepo::new(&db),
            handles: HandlesRepo::new(&db),
            listings: ListingsRepo::new(&db),
            reports: ReportsRepo::new(&db),
            mailer: config.reports_email.clone().map(|settings| Arc::new(Mailer::new(settings))),
            wakes: WakesRepo::new(&db),
            wake_gateway: config.wake_gateway.clone().map(|settings| Arc::new(WakeGateway::new(settings))),
            hub: Hub::default(),
            room_locks: KeyedLocks::default(),
            limits: Arc::new(Limits::new(config.limits_scale)),
        })
    }

    pub async fn ensure_indexes(&self) -> Result<(), mongodb::error::Error> {
        self.devices.ensure_indexes().await?;
        self.credentials.ensure_indexes().await?;
        self.rooms.ensure_indexes().await?;
        self.log.ensure_indexes().await?;
        self.joins.ensure_indexes().await?;
        self.mailboxes.ensure_indexes().await?;
        self.handles.ensure_indexes().await?;
        self.reports.ensure_indexes().await?;
        self.wakes.ensure_indexes().await?;
        self.listings.ensure_indexes().await
    }

    /// Serializes every change of one room's log: epochs and seqs never race.
    pub async fn lock_room(&self, room_id: &str) -> KeyedGuard {
        self.room_locks.lock(room_id).await
    }

    /// Drops what the limits keep for keys no longer in use.
    pub fn sweep(&self) {
        self.limits.sweep();
    }
}
