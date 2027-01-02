//! Why something that was asked for did not come, for the line that says so in its place
//! (`late.rs` of the app), and whether asking once more can help.

use hyper::StatusCode;

use crate::client::NOT_REACHED;
use crate::http::HttpError;
use crate::rpc::Refusal;

/// Tags of refusals of a file, for what the one who has it said for good. No server sends them.
pub const FILE_GONE: &str = "FileGone";
pub const FILE_REFUSED: &str = "FileRefused";

/// What the reader of a body says of one that is longer than it may be.
const TOO_LONG: &str = "length limit";
const TOO_LARGE: &str = "It is too large to be shown here.";
const GONE: &str = "It is no longer there.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unloaded {
    /// A sentence; may be empty.
    pub why: String,
    /// A second try can have another answer.
    pub again: bool,
}

impl Unloaded {
    /// What no second try changes.
    #[must_use]
    pub fn for_good(why: &str) -> Self {
        Self {
            why: why.to_owned(),
            again: false,
        }
    }

    #[must_use]
    pub fn of(refusal: &Refusal) -> Self {
        let tag = refusal.tag.as_str();
        if refusal.text.contains(TOO_LONG) {
            return Self::for_good(TOO_LARGE);
        }
        let for_good = tag == FILE_REFUSED
            || tag == "EnvironmentAuthorizationError"
            || tag.ends_with("NotFoundError")
            || tag.ends_with("ValidationError");
        match tag {
            FILE_GONE => Self::for_good(GONE),
            _ => Self {
                why: refusal.text.clone(),
                again: !for_good,
            },
        }
    }
}

impl From<&HttpError> for Unloaded {
    fn from(error: &HttpError) -> Self {
        Self {
            why: error.to_string(),
            again: !matches!(error, HttpError::SignInRefused | HttpError::Forbidden),
        }
    }
}

/// The tag for what a server said instead of a file. Empty where it may say something else soon.
pub(crate) fn tag_of(error: &HttpError) -> &'static str {
    match error {
        HttpError::SignInRefused | HttpError::Forbidden => FILE_REFUSED,
        HttpError::Status(StatusCode::NOT_FOUND | StatusCode::GONE) => FILE_GONE,
        HttpError::Status(
            StatusCode::REQUEST_TIMEOUT | StatusCode::TOO_EARLY | StatusCode::TOO_MANY_REQUESTS,
        ) => "",
        HttpError::Status(status) if status.is_client_error() => FILE_REFUSED,
        _ => "",
    }
}

impl Refusal {
    /// There was no connection, it broke, or the time was over.
    #[must_use]
    pub fn is_unreached(&self) -> bool {
        self.tag == NOT_REACHED
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refusal(tag: &str, text: &str) -> Refusal {
        Refusal {
            tag: tag.to_owned(),
            text: text.to_owned(),
        }
    }

    #[test]
    fn a_second_try_is_offered_only_where_it_can_help() {
        for (tag, again) in [
            (NOT_REACHED, true),
            ("", true),
            ("AssetWorkspaceAssetInspectionError", true),
            ("AssetWorkspaceAssetNotFoundError", false),
            ("AssetPreviewTypeValidationError", false),
            ("EnvironmentAuthorizationError", false),
            (FILE_REFUSED, false),
        ] {
            let said = Unloaded::of(&refusal(tag, "Words."));
            assert_eq!((said.why.as_str(), said.again), ("Words.", again), "{tag}");
        }
        let gone = Unloaded::of(&refusal(FILE_GONE, "404 Not Found"));
        assert_eq!(gone, Unloaded::for_good(GONE));
        let long = "The server's answer cannot be read: length limit exceeded";
        let large = Unloaded::of(&refusal(NOT_REACHED, long));
        assert_eq!(large, Unloaded::for_good(TOO_LARGE));
    }

    #[test]
    fn what_a_server_said_of_a_file_has_its_tag() {
        let of = |status| tag_of(&HttpError::Status(status));
        assert_eq!(of(StatusCode::NOT_FOUND), FILE_GONE);
        assert_eq!(of(StatusCode::IM_A_TEAPOT), FILE_REFUSED);
        assert_eq!(of(StatusCode::TOO_MANY_REQUESTS), "");
        assert_eq!(of(StatusCode::BAD_GATEWAY), "");
        assert_eq!(tag_of(&HttpError::Silent), "");
    }
}
