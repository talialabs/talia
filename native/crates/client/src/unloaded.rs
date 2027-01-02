//! Why something that was asked for did not come, for the line that says so in its place
//! (`late.rs` of the app), and whether asking once more can help.

use hyper::StatusCode;
use serde_json::Value;

use crate::client::NOT_REACHED;
use crate::http::{ANSWERED, HttpError};
use crate::issues;
use crate::rpc::Refusal;

mod cause;

use cause::Cause;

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

    /// What a second try can change.
    #[must_use]
    pub fn again(why: &str) -> Self {
        Self {
            why: why.to_owned(),
            again: true,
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

impl Unloaded {
    /// Of what comes from a forge or a tracker, which `host` names ("GitHub", "the tracker"). Its
    /// own words are never shown: a program's output can hold the line it was called with, a token
    /// or a path, in more shapes than a filter knows.
    #[must_use]
    pub fn of_host(refusal: &Refusal, host: &str) -> Self {
        // The words of talia's own server and of this app.
        if refusal.is_unreached() || refusal.tag == "EnvironmentAuthorizationError" {
            return Self::of(refusal);
        }
        let error: Value = serde_json::from_str(&refusal.text).unwrap_or(Value::Null);
        let reason = error["reason"].as_str().unwrap_or_default();
        let text = issues::why(refusal);
        let cause = match (refusal.tag.as_str(), reason) {
            ("VcsProcessSpawnError", _) => Cause::NoProgram(""),
            ("VcsProcessTimeoutError", _) => Cause::Silent,
            // Before its last part stand the program and the folder it ran in.
            ("VcsProcessExitError", _) => Cause::of(text.rsplit(" - ").next().unwrap_or_default()),
            // Only Bitbucket's comes with its fields (`refusals::read`).
            (_, "cli-unauthenticated") => Cause::SignedOut(cause::SETTINGS),
            (_, "rate-limited") => {
                Cause::Limited(issues::rate_limited(refusal).filter(|at| *at > 0))
            }
            (_, "not-found") => Cause::NotFound,
            (_, "provider-unsupported") => Cause::Unsupported,
            _ => Cause::of(&text),
        };
        Self {
            why: cause.words(host),
            again: cause != Cause::Unsupported && reason != "not-found",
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

    /// The server answered, with an error of its own (500): nothing was lost on the way, and asked
    /// again at once it says the same. It can have the tag [`NOT_REACHED`], as something else can
    /// come over the next connection.
    #[must_use]
    pub fn is_servers_error(&self) -> bool {
        self.text.starts_with(ANSWERED)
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

    /// Of an error as the server sends it: most arrive as a sentence, a few with their fields.
    fn of_host(error: &Value) -> Unloaded {
        let tag = error["_tag"].as_str().expect("a tag");
        Unloaded::of_host(&refusal(tag, &crate::rpc::said(error)), "GitHub")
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

    fn said(tag: &str, text: &str) -> String {
        Unloaded::of_host(&refusal(tag, text), "GitHub").why
    }

    const UNKNOWN: &str = "GitHub gave no reason that can be shown here.";

    /// Each has something that is never shown, in a shape that a filter let through once.
    #[test]
    fn nothing_that_a_forge_wrote_is_shown() {
        for raw in [
            "GITHUB_TOKEN=0123456789abcdef0123456789abcdef01234567",
            "oauth_token=0123456789abcdef",
            "access_token: 0123456789abcdef",
            r#"{"token":"0123456789abcdef"}"#,
            "Authorization: Basic dXNlcjpwYXNz",
            "PRIVATE-TOKEN: short123",
            "The token ghp_abcDEF123456 was refused.",
            "Authorization: Bearer abcdefghijklmnopqrstuv is over.",
            "pictures.invalid/a.png?X-Amz-Signature=0123456789abcdef",
            "fatal: https://u:p/w@host/x is gone",
            "file:///home/x/.config/y",
            r"C:\Program Files\gh\hosts.yml",
            "</home/x/y>",
            "open /Users/Jane Doe/Library/hosts.yml: permission denied",
            "Could not run glab mr diff 4 --repo a/b --hostname git.invalid",
            "gh api graphql -f query=query {\n  viewer { login }\n}",
            "Command failed: gh api repos/a/b/pulls/4 --header x",
            "GitHub CLI command failed.",
            "",
        ] {
            assert_eq!(said("PullRequestOperationError", raw), UNKNOWN, "{raw}");
        }
        // Also where the cause is known, only that is said.
        let raw =
            "gh api /home/x --header 'Authorization: token abc'\ngh: Bad credentials (HTTP 401)";
        let told = said("PullRequestOperationError", raw);
        assert_eq!(told, "The server is not signed in to GitHub, or no longer.");
    }

    #[test]
    fn of_a_program_that_failed_neither_its_line_nor_its_folder_counts() {
        let exit = |detail: &str| {
            format!("VCS process failed in diff: gh (/work/timeout) exited with 1 - {detail}")
        };
        let told = said(
            "VcsProcessExitError",
            &exit("Process exited with a non-zero status."),
        );
        assert_eq!(told, UNKNOWN);
        let told = said("VcsProcessExitError", &exit("Authentication failed."));
        assert_eq!(told, Cause::SignedOut("").words("GitHub"));
        let told = said(
            "VcsProcessSpawnError",
            "VCS process failed to spawn in diff: gh (/work)",
        );
        assert_eq!(told, Cause::NoProgram("").words("GitHub"));
    }

    #[test]
    fn what_a_forge_no_longer_has_is_not_asked_for_again() {
        let of = |reason: &str| {
            of_host(
                &serde_json::json!({"_tag": "IssueOperationError", "operation": "comments",
                "detail": "No such issue.", "reason": reason}),
            )
        };
        assert_eq!(
            of("not-found"),
            Unloaded::for_good(&Cause::NotFound.words("GitHub"))
        );
        assert_eq!(
            of("rate-limited"),
            Unloaded::again(&Cause::Limited(None).words("GitHub"))
        );
        for (reason, cause, again) in [
            ("tool-missing", Cause::NoProgram(""), true),
            ("unauthenticated", Cause::SignedOut(""), true),
            ("tracker-unsupported", Cause::Unsupported, false),
        ] {
            let told =
                of_host(&serde_json::json!({"_tag": "IssueUnavailableError", "reason": reason}));
            assert_eq!((told.why, told.again), (cause.words("GitHub"), again));
        }
        let lost = Unloaded::of_host(&refusal(NOT_REACHED, "It broke."), "GitHub");
        assert_eq!((lost.why.as_str(), lost.again), ("It broke.", true));
    }

    #[test]
    fn a_servers_error_is_told_from_an_answer_that_did_not_come() {
        let error = |error: HttpError| refusal(NOT_REACHED, &error.to_string()).is_servers_error();
        let status = StatusCode::INTERNAL_SERVER_ERROR;
        assert!(error(HttpError::Status(status)));
        assert!(error(HttpError::Refused(status, "It is busy.".to_owned())));
        assert!(!error(HttpError::Silent));
        assert!(!error(HttpError::Unreadable("It broke.".to_owned())));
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
