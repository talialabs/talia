//! Why something that was asked for did not come, for the line that says so in its place
//! (`late.rs` of the app), and whether asking once more can help.

use std::sync::LazyLock;

use hyper::StatusCode;
use regex::Regex;
use serde_json::Value;

use crate::client::NOT_REACHED;
use crate::http::HttpError;
use crate::issues;
use crate::rpc::Refusal;
use crate::time::{self, Millis, millis};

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
            ("VcsProcessSpawnError", _) | (_, "cli-missing" | "tool-missing") => Cause::NoProgram,
            ("VcsProcessTimeoutError", _) => Cause::Silent,
            // Before its last part stand the program and the folder it ran in.
            ("VcsProcessExitError", _) => Cause::of(text.rsplit(" - ").next().unwrap_or_default()),
            (_, "cli-unauthenticated" | "unauthenticated") => Cause::SignedOut,
            (_, "rate-limited") => {
                Cause::Limited(issues::rate_limited(refusal).filter(|at| *at > 0))
            }
            (_, "not-found") => Cause::NotFound,
            (_, "provider-unsupported" | "tracker-unsupported") => Cause::Unsupported,
            _ => Cause::of(&text),
        };
        Self {
            why: cause.words(host),
            again: cause != Cause::Unsupported && reason != "not-found",
        }
    }
}

/// Why a forge or a tracker did not give something, as far as it can be told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cause {
    /// Until then, where that was said.
    Limited(Option<Millis>),
    NoProgram,
    OldProgram,
    NoRepository,
    Network,
    SignedOut,
    Forbidden,
    NotFound,
    Silent,
    TooLarge,
    Unsupported,
    Unknown,
}

/// The status of an answer, as programs write it: `HTTP 403`, `HTTP/2 403`, `status code: 403`.
static STATUS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:http(?:/[0-9.]+)?|status(?:[ _]code)?)\s*[:=]?\s*([45][0-9]{2})\b")
        .expect("a pattern of this file")
});

impl Cause {
    /// Phrases that the programs and the servers of the forges use, the surer ones first.
    fn of(text: &str) -> Self {
        let text = text.to_lowercase();
        let says = |phrases: &[&str]| phrases.iter().any(|phrase| text.contains(phrase));
        if says(&["rate limit", "too many requests"]) {
            return Self::Limited(until(&text));
        }
        if says(&[
            "command not found",
            "not installed",
            "enoent",
            "executable file not found",
        ]) {
            return Self::NoProgram;
        }
        if says(&[
            "unknown command",
            "unknown flag",
            "unknown shorthand flag",
            "is too old",
        ]) {
            return Self::OldProgram;
        }
        if says(&["not a git repository"]) {
            return Self::NoRepository;
        }
        if says(&[
            "could not resolve host",
            "no such host",
            "enotfound",
            "econnrefused",
            "econnreset",
            "connection refused",
            "connection reset",
            "network is unreachable",
            "error connecting to",
            "x509:",
        ]) {
            return Self::Network;
        }
        if says(&["diff exceeded", "diff is too large", "too_large"]) {
            return Self::TooLarge;
        }
        let status = STATUS.captures(&text);
        match status.and_then(|found| found[1].parse::<u16>().ok()) {
            Some(429) => return Self::Limited(until(&text)),
            Some(401) => return Self::SignedOut,
            Some(403) => return Self::Forbidden,
            Some(404 | 410) => return Self::NotFound,
            Some(408 | 500..) => return Self::Silent,
            _ => {}
        }
        if says(&[
            "bad credentials",
            "not logged in",
            "authentication failed",
            "unauthorized",
            "unauthenticated",
            "auth login",
            "no oauth token",
            "no working credentials",
        ]) {
            return Self::SignedOut;
        }
        if says(&[
            "forbidden",
            "resource not accessible",
            "saml",
            "insufficient scope",
        ]) {
            return Self::Forbidden;
        }
        if says(&["timed out", "timeout", "deadline exceeded"]) {
            return Self::Silent;
        }
        if says(&[
            "not found",
            "cannot find",
            "could not find",
            "could not resolve to a",
        ]) {
            return Self::NotFound;
        }
        Self::Unknown
    }

    fn words(self, host: &str) -> String {
        let words = match self {
            Self::Limited(None) => format!("{host} takes no more requests for now."),
            Self::Limited(Some(at)) => {
                let time = time::clock(at, at);
                format!("{host} takes no more requests until {time}.")
            }
            Self::NoProgram => format!("The program that reads {host} is missing on the server."),
            Self::OldProgram => format!("The program that reads {host} is too old on the server."),
            Self::NoRepository => "Its folder on the server is no git repository.".to_owned(),
            Self::Network => format!("The server cannot reach {host}."),
            Self::SignedOut => format!("The server is not signed in to {host}, or no longer."),
            Self::Forbidden => format!("The server's sign-in to {host} has no access to it."),
            Self::NotFound => {
                format!("{host} does not find it, or the server's sign-in may not see it.")
            }
            Self::Silent => format!("{host} did not answer as it should, or not in time."),
            Self::TooLarge => format!("It is more than {host} gives out."),
            Self::Unsupported => "It cannot be read from this kind of host.".to_owned(),
            Self::Unknown => format!("{host} gave no reason that can be shown here."),
        };
        // "the tracker" begins a sentence too.
        let mut letters = words.chars();
        let first = letters.next().map(|first| first.to_ascii_uppercase());
        first.into_iter().chain(letters).collect()
    }
}

/// When requests are taken again, as the server writes it behind a limit: `Retry at <time>.`
fn until(text: &str) -> Option<Millis> {
    let (_, rest) = text.split_once("retry at ")?;
    let time = rest.split_whitespace().next()?.trim_end_matches('.');
    millis(&time.to_uppercase())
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
    fn a_cause_that_is_known_is_told_in_this_apps_words() {
        for (raw, cause) in [
            ("gh: Bad credentials (HTTP 401)", Cause::SignedOut),
            (
                "Run `gh auth login --hostname github.com`.",
                Cause::SignedOut,
            ),
            (
                "GitHub CLI failed: API rate limit exceeded (HTTP 403)",
                Cause::Limited(None),
            ),
            (
                "Reads of a/b are paused due to a rate limit. Retry at 2026-12-21T13:00:00.000Z.",
                Cause::Limited(millis("2026-12-21T13:00:00.000Z")),
            ),
            ("HTTP/2 403", Cause::Forbidden),
            (
                "Resource not accessible by personal access token",
                Cause::Forbidden,
            ),
            ("gh: Not Found (HTTP 404)", Cause::NotFound),
            (
                "GitHub cannot find a/b and/or its pull request.",
                Cause::NotFound,
            ),
            (
                "Pull request operation diff failed: HTTP 502",
                Cause::Silent,
            ),
            ("status code: 503", Cause::Silent),
            ("could not resolve host: github.com", Cause::Network),
            ("dial tcp 10.0.0.1:443: connection refused", Cause::Network),
            ("gh: command not found", Cause::NoProgram),
            (
                "The tool this tracker is read through is not installed or set up.",
                Cause::NoProgram,
            ),
            ("unknown flag: --json", Cause::OldProgram),
            (
                "failed to run git: fatal: not a git repository",
                Cause::NoRepository,
            ),
            (
                "Sorry, the diff exceeded the maximum number of lines (HTTP 406)",
                Cause::TooLarge,
            ),
            ("Pull request 403 is odd", Cause::Unknown),
        ] {
            assert_eq!(Cause::of(raw), cause, "{raw}");
        }
        assert!(millis("2026-12-21T13:00:00.000Z").is_some());
        let tracker = Cause::Limited(None).words("the tracker");
        assert_eq!(tracker, "The tracker takes no more requests for now.");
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
        assert_eq!(told, Cause::SignedOut.words("GitHub"));
        let told = said(
            "VcsProcessSpawnError",
            "VCS process failed to spawn in diff: gh (/work)",
        );
        assert_eq!(told, Cause::NoProgram.words("GitHub"));
    }

    #[test]
    fn what_a_forge_no_longer_has_is_not_asked_for_again() {
        let of = |reason: &str| {
            let text = serde_json::json!({"_tag": "IssueOperationError", "operation": "comments",
                "detail": "No such issue.", "reason": reason});
            Unloaded::of_host(&refusal("IssueOperationError", &text.to_string()), "GitHub")
        };
        assert_eq!(
            of("not-found"),
            Unloaded::for_good(&Cause::NotFound.words("GitHub"))
        );
        assert_eq!(
            of("rate-limited"),
            Unloaded::again(&Cause::Limited(None).words("GitHub"))
        );
        let unavailable = |reason: &str| {
            let text = serde_json::json!({"_tag": "IssueUnavailableError", "reason": reason});
            Unloaded::of_host(
                &refusal("IssueUnavailableError", &text.to_string()),
                "GitHub",
            )
        };
        for (reason, cause, again) in [
            ("tool-missing", Cause::NoProgram, true),
            ("unauthenticated", Cause::SignedOut, true),
            ("tracker-unsupported", Cause::Unsupported, false),
        ] {
            let told = unavailable(reason);
            assert_eq!((told.why, told.again), (cause.words("GitHub"), again));
        }
        let lost = Unloaded::of_host(&refusal(NOT_REACHED, "It broke."), "GitHub");
        assert_eq!((lost.why.as_str(), lost.again), ("It broke.", true));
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
