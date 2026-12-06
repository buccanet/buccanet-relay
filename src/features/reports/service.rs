//! Filing a report: checked against the protocol's limits, counted per device, stored, then sent
//! to the operator by email in the background, so the reporter does not wait on the email API.

use std::sync::Arc;

use buccanet_protocol::report::{FileReport, ReportFiled};
use mongodb::bson::DateTime;

use super::email::Mailer;
use super::repo::ReportDoc;
use crate::error::{AppError, AppResult};
use crate::features::devices::repo::DeviceDoc;
use crate::state::AppState;

pub async fn file(state: &AppState, reporter: &DeviceDoc, input: FileReport) -> AppResult<ReportFiled> {
    if !state.limits.report.allow(&reporter.id) {
        return Err(AppError::rate_limited("This device sent as many reports as an hour allows. Try again later."));
    }
    input.check().map_err(AppError::invalid)?;
    let report = ReportDoc {
        id: uuid::Uuid::new_v4().to_string(),
        reporter_device_id: reporter.id.clone(),
        report: input,
        created_at: DateTime::now(),
    };
    state.reports.insert(&report).await?;
    let report_id = report.id.clone();
    tokio::spawn(notify(state.mailer.clone(), report));
    Ok(ReportFiled { report_id })
}

/// Sends a stored report to the operator, or says in the log that no email goes out.
async fn notify(mailer: Option<Arc<Mailer>>, report: ReportDoc) {
    let Some(mailer) = mailer else {
        tracing::warn!(report_id = %report.id, "report stored; no email goes out without the REPORTS_EMAIL_ variables");
        return;
    };
    match mailer.send(&report).await {
        Ok(message_id) => tracing::info!(report_id = %report.id, %message_id, "report emailed to the operator"),
        Err(error) => tracing::error!(report_id = %report.id, %error, "the report email failed; the report stays stored"),
    }
}
