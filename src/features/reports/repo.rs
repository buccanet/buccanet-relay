//! The reports collection: each report as the reporter filed it, its id, the reporting device and
//! when it arrived. A TTL index deletes a report 180 days after it arrived.

use std::time::Duration;

use buccanet_protocol::report::{FileReport, REPORT_DAYS};
use mongodb::bson::DateTime;
use mongodb::{Collection, Database};
use serde::{Deserialize, Serialize};

use crate::ttl::ensure_ttl;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ReportDoc {
    #[serde(rename = "_id")]
    pub id: String,
    pub reporter_device_id: String,
    pub report: FileReport,
    pub created_at: DateTime,
}

#[derive(Clone)]
pub struct ReportsRepo {
    col: Collection<ReportDoc>,
}

impl ReportsRepo {
    pub fn new(db: &Database) -> Self {
        Self { col: db.collection("reports") }
    }

    pub async fn insert(&self, report: &ReportDoc) -> mongodb::error::Result<()> {
        self.col.insert_one(report).await.map(|_| ())
    }

    pub async fn ensure_indexes(&self) -> mongodb::error::Result<()> {
        ensure_ttl(&self.col, "created_at", Duration::from_secs(REPORT_DAYS * 86_400)).await
    }
}
