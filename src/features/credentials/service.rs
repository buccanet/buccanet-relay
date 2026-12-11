use axum::http::StatusCode;
use buccanet_credentials::{CredentialError, context};
use buccanet_protocol::api::{CredentialIssued, IssueCredential, Limits, codes};
use buccanet_protocol::crypto::sha256;
use mongodb::bson::DateTime;

use crate::error::{AppError, AppResult};
use crate::features::devices::repo::DeviceDoc;
use crate::state::AppState;

/// Credentials one device may take per day: a second covers a device that lost the first before
/// saving it.
const ISSUANCES_PER_DAY: i64 = 2;

/// The limits this relay counts presentations against, as it publishes them.
pub const LIMITS: Limits = Limits {
    post_listed: 12,
    post: 120,
    join: 3,
    create: 20,
    bytes_per_presentation: 16 * 1024,
    mailbox: 3,
    letter: 10,
    handle: 5,
    handle_claim: 10,
    media: 960,
};

pub fn now_secs() -> u64 {
    (DateTime::now().timestamp_millis() / 1000) as u64
}

pub fn today() -> u64 {
    now_secs() / 86_400
}

pub async fn issue(state: &AppState, device: &DeviceDoc, input: IssueCredential) -> AppResult<CredentialIssued> {
    let day = today();
    if state.credentials.count_issuance(&device.id, day).await? > ISSUANCES_PER_DAY {
        return Err(AppError::rate_limited("This device already took today's credential. It renews at midnight UTC."));
    }
    let reply = state.keys.issuer.issue(&input.request, day).map_err(|error| AppError::invalid(error.to_string()))?;
    Ok(CredentialIssued { reply, day })
}

/// Where a presentation counts: its context bytes, its limit, and when the context ends.
pub struct Spending {
    pub context: Vec<u8>,
    pub limit: u32,
    pub ends_at: DateTime,
    /// What the refusal says once the limit is reached.
    pub over_limit: &'static str,
}

/// Checks a presentation of today's credential in `spending` and spends its tag.
pub async fn spend(state: &AppState, presentation: &[u8], spending: &Spending) -> AppResult<()> {
    let tag = match state.keys.issuer.verify(presentation, &spending.context, spending.limit, today()) {
        Ok(tag) => tag,
        Err(CredentialError::WrongDay) => {
            return Err(AppError::new(
                StatusCode::UNAUTHORIZED,
                codes::CREDENTIAL_EXPIRED,
                "This credential is from another day. Take today's and send again.",
            ));
        }
        Err(_) => {
            return Err(AppError::new(
                StatusCode::FORBIDDEN,
                codes::PRESENTATION_REFUSED,
                "This credential presentation does not check out. Read the room again for its limit and present anew.",
            ));
        }
    };
    if !state.credentials.spend(&sha256(&spending.context), &tag, spending.ends_at).await? {
        return Err(AppError::rate_limited(spending.over_limit));
    }
    Ok(())
}

fn ends_in(secs: u64) -> DateTime {
    DateTime::from_millis(((now_secs() + secs) * 1000) as i64)
}

/// Posting in a room during `minute`, which must be the relay's current minute or a neighbour.
/// The posting pace of a room for one minute: its media pace for a chunk of an attachment in a
/// room that is not listed, its posting pace otherwise.
pub fn posting(room_id: &str, minute: u64, limit: u32, media: bool) -> AppResult<Spending> {
    let now = now_secs() / 60;
    if minute + 1 < now || minute > now + 1 {
        return Err(AppError::invalid("The posting minute is too far from the relay's clock."));
    }
    let (context, limit) = if media { (context::media(room_id, minute), LIMITS.media) } else { (context::post(room_id, minute), limit) };
    Ok(Spending {
        context,
        limit,
        ends_at: ends_in(180),
        over_limit: "This device reached the room's pace for this minute. Wait a little.",
    })
}

pub fn joining(room_id: &str) -> Spending {
    Spending {
        context: context::join(room_id, today()),
        limit: LIMITS.join,
        ends_at: ends_in(2 * 86_400),
        over_limit: "This device asked to join this room as often as a day allows. Try again tomorrow.",
    }
}

pub fn mailboxing() -> Spending {
    Spending {
        context: context::mailbox(today()),
        limit: LIMITS.mailbox,
        ends_at: ends_in(2 * 86_400),
        over_limit: "This device opened as many mailboxes as a day allows. Try again tomorrow.",
    }
}

/// Letters to one mailbox, named by its id in base64, during today.
pub fn lettering(mailbox_id: &str) -> Spending {
    Spending {
        context: context::letter(mailbox_id, today()),
        limit: LIMITS.letter,
        ends_at: ends_in(2 * 86_400),
        over_limit: "This device wrote to this mailbox as often as a day allows. Try again tomorrow.",
    }
}

pub fn leaving_handles() -> Spending {
    Spending {
        context: context::handle(today()),
        limit: LIMITS.handle,
        ends_at: ends_in(2 * 86_400),
        over_limit: "This device left as many friend names as a day allows. Try again tomorrow.",
    }
}

pub fn claiming_handles() -> Spending {
    Spending {
        context: context::handle_claim(today()),
        limit: LIMITS.handle_claim,
        ends_at: ends_in(2 * 86_400),
        over_limit: "This device claimed as many friend names as a day allows. Try again tomorrow.",
    }
}

pub fn creating() -> Spending {
    Spending {
        context: context::create(today()),
        limit: LIMITS.create,
        ends_at: ends_in(2 * 86_400),
        over_limit: "This device created as many rooms as a day allows.",
    }
}

/// Presentations a sealed message of `bytes` spends.
pub fn presentations_for(bytes: usize) -> usize {
    bytes.div_ceil(LIMITS.bytes_per_presentation as usize).max(1)
}
