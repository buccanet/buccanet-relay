//! The oldest protocol revision this relay accepts. A client names the revision it speaks in the
//! `buccanet-revision` header of every request (`buccanet_protocol::REVISION`). A client below the
//! oldest, or one that names none, gets `426 upgrade_required`, whose message every client shows.

use axum::extract::Request;
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use buccanet_protocol::REVISION_HEADER;
use buccanet_protocol::api::codes;

use crate::error::AppError;

/// Revision 1 carries the room settings in MLS: a client below it cannot read the rooms that hold them.
pub const OLDEST_REVISION: u32 = 1;

/// The revision a request names; a request without the header comes from a client older than revisions.
fn revision_of(headers: &HeaderMap) -> u32 {
    headers.get(REVISION_HEADER).and_then(|value| value.to_str().ok()).and_then(|value| value.parse().ok()).unwrap_or(0)
}

pub async fn require_revision(request: Request, next: Next) -> Response {
    if revision_of(request.headers()) < OLDEST_REVISION {
        return AppError::new(
            StatusCode::UPGRADE_REQUIRED,
            codes::UPGRADE_REQUIRED,
            "This Buccanet is older than the relay accepts. Update it: bucca update (or npm install -g buccanet@latest), or reload the web app.",
        )
        .into_response();
    }
    next.run(request).await
}

#[cfg(test)]
mod tests {
    use axum::http::HeaderValue;

    use super::*;

    #[test]
    fn reads_the_revision_a_client_names() {
        let mut headers = HeaderMap::new();
        assert_eq!(revision_of(&headers), 0);
        headers.insert(REVISION_HEADER, HeaderValue::from_static("1"));
        assert_eq!(revision_of(&headers), 1);
        headers.insert(REVISION_HEADER, HeaderValue::from_static("one"));
        assert_eq!(revision_of(&headers), 0);
    }
}
