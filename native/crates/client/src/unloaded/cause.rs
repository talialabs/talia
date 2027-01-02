//! Why a forge or a tracker did not give something, as far as its error tells. What an error says
//! is only read here and never shown: see [`super::Unloaded::of_host`].

use std::sync::LazyLock;

use regex::Regex;

use crate::time::{self, Millis, millis};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Cause {
    /// Until then, where that was said.
    Limited(Option<Millis>),
    /// What has to be installed, where it is known.
    NoProgram(&'static str),
    OldProgram,
    NoRepository,
    /// The project's folder has no remote that fits.
    NoRemote,
    /// No project of the server is a checkout of it.
    NoCheckout,
    /// The server could not read its own list of projects.
    NoProject,
    Network,
    /// Its certificate is not trusted.
    Untrusted,
    /// How one signs in, where it is known: a whole sentence.
    SignedOut(&'static str),
    /// A sign-in is there, and could not be read.
    Locked,
    /// Turned off in the settings.
    Off,
    /// The server was too slow to get its sign-in.
    Busy,
    Forbidden,
    NotFound,
    Silent,
    /// The answer made no sense.
    Unreadable,
    /// It is another one by now than the one that is shown.
    Changed,
    TooLarge,
    Unsupported,
    Unknown,
}

/// The status of an answer, as programs write it: `HTTP 403`, `HTTP/2 403`, `status code: 403`.
static STATUS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\b(?:http(?:/[0-9.]+)?|status(?:[ _]code)?)\s*[:=]?\s*([45][0-9]{2})\b")
        .expect("a pattern of this file")
});

/// Where a token is saved, and a tracker connected.
pub(super) const SETTINGS: &str = "Look in Settings → Source control & issues.";

/// What an error names to sign in with, and how the app says it. Nothing of the error itself is
/// taken over. The first that is there counts.
const SIGN_INS: [(&str, &str); 13] = [
    (
        "az devops login",
        "Run `az devops login` there, then retry.",
    ),
    ("az login", "Run `az login` there, then retry."),
    ("glab auth", "Run `glab auth login` there, then retry."),
    ("origin auth", "Run `origin auth login` there, then retry."),
    ("cafe auth", "Run `cafe auth login` there, then retry."),
    ("src auth", "Run `src auth login --web` there, then retry."),
    ("gh auth", "Run `gh auth login` there, then retry."),
    ("`fj", "Run `fj auth login` there, then retry."),
    (" fj", "Run `fj auth login` there, then retry."),
    ("gt auth", "Run `gt auth login` there, then retry."),
    ("settings", SETTINGS),
    ("is not connected", SETTINGS),
    ("rejected the", SETTINGS),
];

/// What an error names that is missing, and how the app calls it.
const PROGRAMS: [(&str, &str); 7] = [
    (
        "`az`",
        "the Azure CLI (`az`) with its Azure DevOps extension",
    ),
    ("`glab`", "the GitLab CLI (`glab`)"),
    ("`origin`", "the Cursor Origin CLI (`origin`)"),
    ("`fj`", "the Forgejo CLI (`fj`) or the Gitea CLI (`gt`)"),
    ("gitcafe cli", "the GitCafe CLI (`cafe`)"),
    ("src cli", "the TanStack Source CLI (`src`)"),
    ("github cli", "the GitHub CLI (`gh`)"),
];

fn named(text: &str, known: &[(&str, &'static str)]) -> &'static str {
    let mut known = known.iter();
    known
        .find(|(name, _)| text.contains(name))
        .map_or("", |(_, words)| words)
}

/// Phrases that the server, the programs and the servers of the forges use, and what they mean.
/// The surer ones stand first.
#[rustfmt::skip]
const PHRASES: &[(Cause, &[&str])] = &[
    (Cause::Limited(None), &["rate limit", "too many requests"]),
    (Cause::Locked, &["from the secret provider", "stored credential could not be read",
        "saved accounts could not be read"]),
    (Cause::Off, &["is turned off in settings"]),
    (Cause::Busy, &["did not hand over a credential"]),
    // Its words go on about the sign-in that was used.
    (Cause::NotFound, &["credential cannot see it", "this account cannot see it"]),
    (Cause::Untrusted, &["certificate is not trusted", "x509:"]),
    (Cause::Forbidden, &["can't access", "denied access", "is not allowed to do that",
        "does not have access to", "you need write access", "you need triage access"]),
    (Cause::SignedOut(""), &["no github credential", "no gitcafe credential",
        "no tanstack source credential", "no working credential", "no matching forgejo login",
        "not signed in", "not logged in", "is not authenticated", "isn't connected",
        "is not connected on this server", "authentication is unavailable",
        "needs api credentials", "refused the credential", "refused the token",
        "refused the server's credential", "rejected the configured credentials",
        "rejected the api key", "rejected the email or api token",
        "could not hand over a", "could not refresh the", "authenticate this server",
        "authenticate your forgejo", "authenticate again", "could not read fj authentication",
        "`gt auth status` failed", "could not name the signed-in account",
        "signed-in account could not be verified", "returned no login", "returned no username",
        "returned no account name"]),
    (Cause::NoProgram(""), &["command not found", "not installed", "enoent",
        "executable file not found", "not available on path", "`) is required", "extension is required",
        "install forgejo cli", "is not the gitea cli", "cli could not be run"]),
    (Cause::OldProgram, &["unknown command", "unknown flag", "unknown shorthand flag", "is too old"]),
    (Cause::NoRepository, &["not a git repository"]),
    (Cause::NoRemote, &["repository remote", "no longer has a remote", "git remotes",
        "has no cursor origin remote", "could not read the gitcafe remote",
        "this is not a gitcafe repository"]),
    (Cause::NoCheckout, &["no project here is on", "no project in t3 code is on",
        "is not a project here", "is not a project in t3 code"]),
    (Cause::NoProject, &["project list could not be read", "selected project could not be read",
        "tracker binding could not be read", "project bindings could not be read"]),
    (Cause::Network, &["could not reach", "could not be reached", "failed to send the",
        "could not resolve host", "no such host", "enotfound", "econnrefused", "econnreset",
        "connection refused", "connection reset", "network is unreachable", "error connecting to"]),
    (Cause::TooLarge, &["diff exceeded", "too large", "too_large", "output size limit", "output limit",
        "expansion limit", "too many comments", "too many labels"]),
    (Cause::Changed, &["changed the pull request revision", "different revision",
        "different source revision", "session changed", "cursor was not one", "diff cursor",
        "is not part of the change request", "diff does not include", "carried on from where",
        "no usable base and head", "no usable revisions",
        "no diff revisions", "has expired. refresh", "has not reported", "right now"]),
    (Cause::Unsupported, &["cannot be browsed", "not supported", "does not support", "this host cannot",
        "this host does not", "this host has no", "cannot say who", "does not expose", "does not list",
        "cannot show", "cannot list", "cannot read one", "cannot be read one at a time",
        "cannot provide", "is not read by this server", "read one at a time here",
        "show every comment at once", "is binary"]),
];

/// As [`PHRASES`], for what a status says more surely.
#[rustfmt::skip]
const VAGUE: &[(Cause, &[&str])] = &[
    (Cause::SignedOut(""), &["bad credentials", "authentication failed", "unauthorized",
        "unauthenticated", "auth login", "no oauth token", "could not authenticate"]),
    (Cause::Forbidden, &["forbidden", "resource not accessible", "saml", "insufficient scope",
        "could not access the remote repository"]),
    (Cause::Silent, &["timed out", "timeout", "deadline exceeded"]),
    (Cause::NotFound, &["not found", "cannot find", "could not find", "could not resolve to a",
        "no longer exists", "has nothing at that address", "no issue by that", "does not exist"]),
    (Cause::Unreadable, &["unreadable", "invalid response", "invalid json", "or invalid response",
        "returned an invalid", "unexpected body", "could not be read", "this version cannot read",
        "did not return complete", "repeated diff page"]),
];

impl Cause {
    pub(super) fn of(text: &str) -> Self {
        let text = text.to_lowercase();
        let find = |known: &[(Self, &[&str])]| {
            let says = |phrases: &[&str]| phrases.iter().any(|phrase| text.contains(phrase));
            let mut known = known.iter();
            known.find(|(_, phrases)| says(phrases)).map(|one| one.0)
        };
        let status = || {
            let status = STATUS.captures(&text)?;
            Some(match status[1].parse::<u16>().ok()? {
                429 => Self::Limited(None),
                401 => Self::SignedOut(""),
                403 => Self::Forbidden,
                404 | 410 => Self::NotFound,
                408 | 500.. => Self::Silent,
                _ => return None,
            })
        };
        let cause = find(PHRASES).or_else(status).or_else(|| find(VAGUE));
        match cause.unwrap_or(Self::Unknown) {
            Self::Limited(_) => Self::Limited(until(&text)),
            Self::SignedOut(_) => Self::SignedOut(named(&text, &SIGN_INS)),
            Self::NoProgram(_) => Self::NoProgram(named(&text, &PROGRAMS)),
            cause => cause,
        }
    }

    pub(super) fn words(self, host: &str) -> String {
        let words = match self {
            Self::Limited(None) => format!("{host} takes no more requests for now."),
            Self::Limited(Some(at)) => {
                let time = time::clock(at, at);
                format!("{host} takes no more requests until {time}.")
            }
            Self::NoProgram("") => {
                format!("The program that reads {host} is missing on the server.")
            }
            Self::NoProgram(name) => format!("The server needs {name} to read {host}."),
            Self::OldProgram => format!("The program that reads {host} is too old on the server."),
            Self::NoRepository => "Its folder on the server is no git repository.".to_owned(),
            Self::NoRemote => format!("The project's folder has no remote of it at {host}."),
            Self::NoCheckout => "No project of the server has it. Add one that does.".to_owned(),
            Self::NoProject => "The server could not read the project it belongs to.".to_owned(),
            Self::Network => format!("The server cannot reach {host}."),
            Self::Untrusted => format!("The server does not trust the certificate of {host}."),
            Self::SignedOut("") => format!("The server is not signed in to {host}, or no longer."),
            Self::SignedOut(how) => {
                format!("The server is not signed in to {host}, or no longer. {how}")
            }
            Self::Locked => {
                format!("The server could not read its saved sign-in to {host}. {SETTINGS}")
            }
            Self::Off => format!("{host} is turned off on the server. {SETTINGS}"),
            Self::Busy => format!("The server was too slow to get its sign-in to {host}."),
            Self::Forbidden => format!("The server's sign-in to {host} has no access to it."),
            Self::NotFound => {
                format!("{host} does not find it, or the server's sign-in may not see it.")
            }
            Self::Silent => format!("{host} did not answer as it should, or not in time."),
            Self::Unreadable => format!("The answer of {host} could not be read."),
            Self::Changed => {
                "It has changed meanwhile, or is not ready. Refresh the page.".to_owned()
            }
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

#[cfg(test)]
#[path = "sentences.rs"]
mod sentences;
