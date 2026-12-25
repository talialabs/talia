//! A report as a public issue: its exact text, or why it stays here. Nothing
//! is guessed: a word that is not known to be plain holds the report back.

use std::fmt::Write as _;

use serde_json::{Map, Value};

use crate::vocabulary::{doubtful, is_subject};
use crate::{KINDS, PLACES, clean, names, scrub};

/// Where faults of talia are filed: the owner and the name.
pub const REPOSITORY: (&str, &str) = ("talialabs", "talia");
/// A title is one whole sentence of the reporter's: this many characters at
/// most, and words at least.
const TITLE: usize = 100;
const TITLE_WORDS: usize = 3;
/// The kinds of agent. An instance's own name is its user's.
pub(crate) const AGENTS: &[&str] = &[
    "codex",
    "claudeAgent",
    "cursor",
    "fx",
    "opencode",
    "antigravity",
    "kiro",
    "pi",
    "muse",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub title: String,
    pub body: String,
}

/// Why a report may not be public.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Held {
    #[error(
        "Something in it is private to this machine or its user, or was taken out. Say it anew without names, paths, addresses and keys."
    )]
    Private,
    #[error(
        "It may hold something private. Say it anew in plain words, without code, quotations, names, paths and long numbers. Not known as plain: {}",
        .0.join(" ")
    )]
    Doubtful(Vec<String>),
    #[error(
        "What happened must begin with one short whole sentence, of {TITLE} characters at most and with a full stop: it becomes the title."
    )]
    Untitled,
    #[error("It was not written by this version of talia.")]
    Foreign,
}

/// The issue that says what `report` says, unless it may hold more than the
/// fault. `private` are the names known now; the report may be older, and any
/// program of the user can have written its file.
pub fn issue(report: &Map<String, Value>, private: &[String]) -> Result<Issue, Held> {
    let text = |key: &str| report.get(key).and_then(Value::as_str).unwrap_or_default();
    let subject = Some(text("subject")).filter(|it| !it.is_empty());
    let listed = KINDS.contains(&text("kind"))
        && PLACES.contains(&text("place"))
        && subject.is_none_or(is_subject)
        && (text("agent").is_empty() || AGENTS.contains(&text("agent")))
        && is_version(text("version"))
        && is_system(text("system"));
    if !listed {
        return Err(Held::Foreign);
    }
    let mut doubts = Vec::new();
    for key in ["expected", "actual", "steps"] {
        let said = text(key);
        let taken_out = said.contains(scrub::REDACTED) || clean(said, private) != said.trim();
        if taken_out || names::one_is_in(said, private) {
            return Err(Held::Private);
        }
        doubts.extend(doubtful(said));
    }
    if !doubts.is_empty() {
        return Err(Held::Doubtful(doubts));
    }
    let sentence = first_sentence(text("actual")).ok_or(Held::Untitled)?;
    let title = format!("{}: {sentence}", text("place"));
    let kind = match text("kind") {
        "missing_capability" => "Something small is missing",
        _ => "Something is wrong",
    };
    // Which app somebody looks at is not known here, so it is not guessed.
    let place = match text("place") {
        "command_line" => "Command line",
        "server" | "agent_tools" => "Server",
        _ => "Something else",
    };
    let happened = format!(
        "{}\n\nWhat should have happened:\n{}",
        text("actual"),
        text("expected")
    );
    let steps = Some(text("steps")).filter(|it| !it.trim().is_empty());
    let mut more = format!("Kind: {}\nPlace: {}", text("kind"), text("place"));
    for (what, value) in [("Tool or command", subject), ("Agent", Some(text("agent")))] {
        if let Some(value) = value.filter(|it| !it.is_empty()) {
            let _ = write!(more, "\n{what}: {value}");
        }
    }
    // The headings and their order are those of the form on GitHub
    // (`.github/ISSUE_TEMPLATE/report.yml`): the agent that repairs issues reads
    // no other. Inside a code block nobody is notified and nothing is a link.
    let body = format!(
        "### Kind\n\n{kind}\n\n### Where\n\n{place}\n\n### Version\n\n{}, {}\n\n\
         ### What happens\n\n```text\n{happened}\n```\n\n\
         ### How to see it\n\n```text\n{}\n```\n\n\
         ### Anything else\n\n```text\n{more}\n```",
        text("version"),
        text("system"),
        steps.unwrap_or("Not known."),
    );
    Ok(Issue { title, body })
}

/// What the text begins with, up to the end of its first sentence. It is never
/// cut: a longer one is no title, and neither is one that does not end.
fn first_sentence(text: &str) -> Option<String> {
    let words = text.split_whitespace().collect::<Vec<_>>();
    // `2.5 s.` has a full stop inside a word, which ends nothing.
    let end = words.iter().position(|it| it.ends_with(['.', '!', '?']))?;
    let sentence = words[..=end].join(" ");
    let sentence = sentence.strip_suffix('.').unwrap_or(&sentence);
    let fits = end + 1 >= TITLE_WORDS && sentence.chars().count() <= TITLE;
    fits.then(|| sentence.to_owned())
}

/// The page on GitHub that has the issue written already, for a person without
/// a sign-in here: nothing is filed until they press the button there.
pub fn page(issue: &Issue) -> String {
    let (owner, name) = REPOSITORY;
    let mut address = format!("https://github.com/{owner}/{name}/issues/new");
    for (field, value) in [("?title", &issue.title), ("&body", &issue.body)] {
        let _ = write!(address, "{field}=");
        for byte in value.bytes() {
            match byte {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' => {
                    address.push(char::from(byte));
                }
                other => {
                    let _ = write!(address, "%{other:02X}");
                }
            }
        }
    }
    address
}

/// The words in the name of a release.
const STAGES: &[&str] = &["rehearsal", "nightly", "alpha", "beta", "rc", "dev"];

/// What `version_in` writes: a release, a commit, or both.
fn is_version(version: &str) -> bool {
    let is_number =
        |part: &str| (1..=8).contains(&part.len()) && part.bytes().all(|it| it.is_ascii_digit());
    let is_release = |text: &str| {
        text.contains('.')
            && text.len() <= 40
            && text
                .split(['.', '-'])
                .all(|part| is_number(part) || STAGES.contains(&part))
    };
    let is_commit = |text: &str| {
        (4..=40).contains(&text.len()) && text.bytes().all(|it| it.is_ascii_hexdigit())
    };
    match version.split_once(" (") {
        Some((release, commit)) => {
            is_release(release) && commit.strip_suffix(')').is_some_and(is_commit)
        }
        None => version == "unknown" || is_release(version) || is_commit(version),
    }
}

fn is_system(system: &str) -> bool {
    let known = |(os, cpu)| {
        matches!(os, "linux" | "macos" | "windows") && matches!(cpu, "x86_64" | "aarch64")
    };
    system.split_once(' ').is_some_and(known)
}
