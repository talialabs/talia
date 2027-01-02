//! Why something that was asked for did not come, for the line that says so in its place
//! (`late.rs` of the app), and whether asking once more can help.

use std::sync::LazyLock;

use hyper::StatusCode;
use regex::Regex;
use serde_json::Value;

use crate::client::NOT_REACHED;
use crate::http::HttpError;
use crate::pull_review::readable_failure;
use crate::rpc::Refusal;
use crate::{issues, readable_error};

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
    /// Of what comes from a forge or a tracker, which `host` names: what its program or its answer
    /// said, in short.
    #[must_use]
    pub fn of_host(refusal: &Refusal, host: &str) -> Self {
        if refusal.is_unreached() {
            return Self::of(refusal);
        }
        // They say nothing but the line of the command and its folder.
        if refusal.tag.starts_with("VcsProcess") {
            return Self {
                why: host_words("", host),
                again: true,
            };
        }
        let error: Value = serde_json::from_str(&refusal.text).unwrap_or(Value::Null);
        let for_good = matches!(
            error["reason"].as_str(),
            Some("not-found" | "provider-unsupported")
        );
        Self {
            why: host_words(&issues::why(refusal), host),
            again: !for_good && Self::of(refusal).again,
        }
    }
}

fn pattern(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a pattern of this file")
}

/// What signs in: a token by its beginning, or by the word before it.
static SECRET: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?:gh[a-z]_|github_pat_|glpat-|glcbt-|gldt-|ATATT|ATBB|xox[a-z]-)[A-Za-z0-9_\-=.]+|(?i:\b(?:bearer|basic|token|password|secret)(?:\s*[:=]\s*|\s+)[A-Za-z0-9_\-+/=.~]{20,})",
    )
});
/// An address, apart from who signs in with it and from what stands behind its path.
static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r#"(?i:\b([a-z][a-z0-9+.\-]*://)(?:[^\s/@"'`]*@)?([^\s?#"'`)]*)([?#][^\s"'`)]*)?)"#)
});
/// A path from the root, the home folder or a drive, of two names at least: the last one stays.
static PATH: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"(^|[\s"'`(=:,\[])(?:~|[A-Za-z]:)?[/\\](?:[^\s/\\"'`:,;()]+[/\\])+([^\s/\\"'`:,;()]*)"#,
    )
});
/// A program with what it was called with, as `execFile` and the server's own errors tell it.
static COMMAND: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r"(?i:^\s*(?:error:\s*)?(?:command failed(?: with exit code \d+)?|spawn(?: failed)?|failed to run)\s*:?\s*\S.*$)|^\s*[$>]\s.*$|(?-u:\b)(?:gh|glab|az|fj|tea|git|curl) (?:api|-[A-Za-z]+)\s[^\n]*$",
    )
});

/// What a forge's program or answer said, in short: without the name of the call, a token, the
/// line of a command or a path of its machine. What says nothing then is that `host` gave no reason.
#[must_use]
pub fn host_words(raw: &str, host: &str) -> String {
    let none = || format!("{host} gave no reason.");
    let lines = raw.lines().map(|line| COMMAND.replace(line, ""));
    let kept: Vec<_> = lines.filter(|line| !line.trim().is_empty()).collect();
    let words = SECRET.replace_all(&kept.join("\n"), "…").into_owned();
    let words = ADDRESS.replace_all(&words, "$1$2");
    let words = PATH.replace_all(&words, "$1…/$2");
    let words = readable_error::line(&readable_failure(&words, &none()));
    // A command's line was all there was.
    match words.chars().any(char::is_alphanumeric) {
        true => words,
        false => none(),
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
    fn what_a_forge_says_has_no_token_no_command_and_no_path() {
        for (raw, said) in [
            ("Pull request operation diff failed: HTTP 502", "HTTP 502"),
            ("GitHub CLI command failed.", "GitHub gave no reason."),
            ("", "GitHub gave no reason."),
            (
                "Command failed: gh api repos/a/b/pulls/4 --header x\ngh: Bad credentials (HTTP 401)",
                "gh: Bad credentials (HTTP 401)",
            ),
            (
                "Command failed: gh api repos/a/b/pulls/4 --header x",
                "GitHub gave no reason.",
            ),
            ("Could not run gh api repos/a/b --jq .x", "Could not run"),
            (
                "The token ghp_abcDEF123456 was refused.",
                "The token … was refused.",
            ),
            (
                "Authorization: Bearer abcdefghijklmnopqrstuv is over.",
                "Authorization: … is over.",
            ),
            (
                "fatal: https://bea:hunter22@github.com/a/b?token=x#y is gone",
                "fatal: https://github.com/a/b is gone",
            ),
            (
                "open /home/bea/.config/gh/hosts.yml: permission denied",
                "open …/hosts.yml: permission denied",
            ),
            (
                r"open C:\Users\bea\hosts.yml: access denied",
                "open …/hosts.yml: access denied",
            ),
            // What one can do about it stays, and so does what is no path.
            (
                "No GitHub credential for github.com: run `gh auth login --hostname github.com`.",
                "No GitHub credential for github.com: run `gh auth login --hostname github.com`.",
            ),
            (
                "GitHub cannot find Harbour/Lighthouse and/or its pull request.",
                "GitHub cannot find Harbour/Lighthouse and/or its pull request.",
            ),
        ] {
            assert_eq!(host_words(raw, "GitHub"), said, "{raw}");
        }
    }

    #[test]
    fn what_a_forge_no_longer_has_is_not_asked_for_again() {
        let of = |reason: &str| {
            let text = serde_json::json!({"_tag": "IssueOperationError", "operation": "comments",
                "detail": "No such issue.", "reason": reason});
            Unloaded::of_host(&refusal("IssueOperationError", &text.to_string()), "GitHub")
        };
        assert_eq!(of("not-found"), Unloaded::for_good("No such issue."));
        assert!(of("rate-limited").again);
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
