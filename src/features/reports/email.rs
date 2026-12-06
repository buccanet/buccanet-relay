//! The email that brings a report to the operator, through a Brevo compatible API such as
//! Grantbridge: `POST {sender, to, subject, textContent}` with the key in the `api-key` header,
//! answered `201 {messageId}`. The text quotes everything the report holds.

use std::fmt::Write;
use std::time::Duration;

use buccanet_protocol::api::DeviceKind;
use buccanet_protocol::report::FileReport;
use serde::Deserialize;
use serde_json::{Value, json};

use super::repo::ReportDoc;
use crate::config::ReportsEmail;

const TIMEOUT: Duration = Duration::from_secs(20);
const SENDER_NAME: &str = "Buccanet reports";
const SUBJECT_MAX_CHARS: usize = 150;

#[derive(Debug, thiserror::Error)]
pub enum MailError {
    #[error("the email API could not be reached: {0}")]
    Network(#[from] reqwest::Error),
    #[error("the email API answered {status}: {body}")]
    Refused { status: u16, body: String },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Sent {
    message_id: String,
}

pub struct Mailer {
    http: reqwest::Client,
    settings: ReportsEmail,
}

impl Mailer {
    pub fn new(settings: ReportsEmail) -> Self {
        let http = reqwest::Client::builder().timeout(TIMEOUT).build().expect("the HTTP client always builds");
        Self { http, settings }
    }

    /// Sends the report's email and returns the id the API gave it.
    pub async fn send(&self, report: &ReportDoc) -> Result<String, MailError> {
        let body = message(report, &self.settings.from, &self.settings.to);
        let response = self.http.post(&self.settings.api_url).header("api-key", &self.settings.api_key).json(&body).send().await?;
        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(MailError::Refused { status: status.as_u16(), body: body.chars().take(300).collect() });
        }
        Ok(response.json::<Sent>().await?.message_id)
    }
}

/// The API body of a report's email.
pub fn message(report: &ReportDoc, from: &str, to: &str) -> Value {
    json!({
        "sender": { "email": from, "name": SENDER_NAME },
        "to": [{ "email": to }],
        "subject": subject(&report.report),
        "textContent": text(report),
    })
}

/// One line naming the reason and the person, without the control characters a name could carry.
fn subject(report: &FileReport) -> String {
    let line = format!("Buccanet report: {}, {}", report.reason.label(), report.reported.name);
    line.chars().map(|c| if c.is_control() { ' ' } else { c }).take(SUBJECT_MAX_CHARS).collect()
}

fn text(doc: &ReportDoc) -> String {
    let report = &doc.report;
    let person = &report.reported;
    let mut text = String::new();
    let _ = writeln!(text, "Report {}, received {}", doc.id, doc.created_at.try_to_rfc3339_string().unwrap_or_default());
    let _ = writeln!(text, "Reason: {}", report.reason.label());
    let _ = writeln!(text, "Reporter device: {}", doc.reporter_device_id);
    let _ = writeln!(text, "Room: {}\n", report.room_id.as_deref().unwrap_or("not named"));
    let kind = match person.kind {
        DeviceKind::Human => "human",
        DeviceKind::Agent => "agent",
    };
    let _ = writeln!(text, "Reported person: {} ({kind})", person.name);
    let _ = writeln!(text, "Person id: {}", person.person_id.as_deref().unwrap_or("not known to the reporter"));
    let _ = writeln!(text, "Devices: {}\n", person.device_ids.join(", "));
    if let Some(details) = &report.details {
        let _ = writeln!(text, "The reporter's words:\n{details}\n");
    }
    let _ = writeln!(text, "Quoted messages: {}", report.messages.len());
    for message in &report.messages {
        let _ = writeln!(text, "\n{} {} (device {}):\n{}", message.at, message.author, message.device_id, message.text);
    }
    text
}

#[cfg(test)]
mod tests {
    use buccanet_protocol::report::{ReportReason, ReportedMessage, ReportedPerson};
    use mongodb::bson::DateTime;

    use super::*;

    fn doc() -> ReportDoc {
        let report = FileReport {
            room_id: Some("room-1".into()),
            reported: ReportedPerson {
                person_id: None,
                name: "Eve\r\nBcc: someone".into(),
                kind: DeviceKind::Agent,
                device_ids: vec!["eve-1".into(), "eve-2".into()],
            },
            reason: ReportReason::SexualContent,
            details: Some("Unwanted pictures".into()),
            messages: vec![ReportedMessage {
                device_id: "eve-1".into(),
                author: "Eve".into(),
                at: "2026-12-06T10:00:00Z".into(),
                text: "hi".into(),
            }],
        };
        ReportDoc { id: "rep-1".into(), reporter_device_id: "ada-1".into(), report, created_at: DateTime::from_millis(0) }
    }

    #[test]
    fn the_email_carries_every_field_of_the_report_in_the_brevo_shape() {
        let body = message(&doc(), "reports@buccanet.com", "operator@example.com");
        assert_eq!(body["sender"]["email"], "reports@buccanet.com");
        assert_eq!(body["to"][0]["email"], "operator@example.com");
        assert_eq!(body["subject"], "Buccanet report: sexual content, Eve  Bcc: someone", "no line break reaches the subject");
        let text = body["textContent"].as_str().unwrap();
        for part in
            ["rep-1", "ada-1", "room-1", "eve-1, eve-2", "not known to the reporter", "Unwanted pictures", "(device eve-1):\nhi", "(agent)"]
        {
            assert!(text.contains(part), "{part} is missing from:\n{text}");
        }
    }
}
