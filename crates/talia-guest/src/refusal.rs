//! What a guest is told when something is refused (`GuestShareAccessError`).
//! It never says more than the reason: a cause goes to the log.

use axum::Json;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde_json::json;
use talia_rules::guest_failure;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    Invalid,
    Inactive,
    Used,
    Busy,
    StalePage,
    Unavailable,
    Rejected,
    Empty,
    TooManyFiles,
    TooLarge,
    UnsupportedFile,
    FilesBusy,
    /// This share has as many streams open as it may. Not upstream's.
    TooManyStreams,
    /// No request this route understands.
    BadRequest,
}

impl Refusal {
    /// What a refused command said, as far as a guest may know it.
    pub(crate) fn of_command(cause: Option<&str>) -> Self {
        match cause {
            Some(guest_failure::INACTIVE) => Self::Inactive,
            Some(guest_failure::USED) => Self::Used,
            Some(guest_failure::BUSY) => Self::Busy,
            Some(guest_failure::FILES_BUSY) => Self::FilesBusy,
            _ => Self::Rejected,
        }
    }

    fn says(self) -> (StatusCode, &'static str, &'static str) {
        let forbidden = StatusCode::FORBIDDEN;
        let bad = StatusCode::BAD_REQUEST;
        let conflict = StatusCode::CONFLICT;
        match self {
            Self::Invalid => (forbidden, "invalid", "This guest link is not valid."),
            Self::Inactive => (forbidden, "inactive", guest_failure::INACTIVE),
            Self::Unavailable => (forbidden, "unavailable", "This item is not available."),
            Self::Used => (conflict, "used", guest_failure::USED),
            Self::Busy => (conflict, "busy", guest_failure::BUSY),
            Self::FilesBusy => (conflict, "files_busy", guest_failure::FILES_BUSY),
            Self::TooManyStreams => (
                StatusCode::TOO_MANY_REQUESTS,
                "unavailable",
                "This guest link is open too many times. Close other tabs that show it.",
            ),
            Self::StalePage => (
                conflict,
                "stale_page",
                "This page is for an older guest link. Reload it to continue.",
            ),
            Self::Rejected => (
                conflict,
                "rejected",
                "The owner's server rejected this request.",
            ),
            Self::Empty => (bad, "empty", "Write a message or attach a file."),
            Self::TooManyFiles => (bad, "too_many_files", "Attach up to 4 files to a message."),
            Self::TooLarge => (
                bad,
                "too_large",
                "Attached files can total up to 10 MB per message.",
            ),
            Self::UnsupportedFile => (
                bad,
                "unsupported_file",
                "This file cannot be attached. Images must be PNG, JPEG, GIF, or WebP.",
            ),
            Self::BadRequest => (bad, "invalid", "The request was not valid."),
        }
    }
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let (status, reason, message) = self.says();
        let body = Json(json!({ "reason": reason, "message": message }));
        (status, [(header::CACHE_CONTROL, "no-store")], body).into_response()
    }
}
