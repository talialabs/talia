//! Reports of faults in talia that an agent (`talia_report`) or a person
//! (`talia report`) files. Each is one JSON file in `<state>/reports`.
//! **Nothing here can send anything**: the crate has no way to the network.
//! `talia-report-sender` sends one when its user presses for that one report.
//!
//! A text goes through [`clean`] before it is kept. That filter is made for
//! what is recognisable; it cannot know every private word. [`issue`] turns it
//! round for a report that is to be public: it lets through plain words only.

mod boxed;
mod build;
mod folder;
mod issue;
mod names;
pub mod scrub;
mod vocabulary;

pub use boxed::{Checked, REPORT_THREAD, check, is_unseen};
pub use build::{running, system, version_in};
pub use folder::{BOXED_PER_DAY, Folder, KEPT, Listed, SENT_PER_DAY, sent_lately};
pub use issue::{Held, Issue, REPOSITORY, issue, page};
pub use names::last_part;
pub use vocabulary::{is_plain, is_subject};

use unicode_normalization::UnicodeNormalization as _;

/// What went wrong, as `t3_feedback` sorts it.
pub const KINDS: &[&str] = &[
    "bug",
    "confusing",
    "missing_capability",
    "wrong_docs",
    "other",
];

/// Where in talia. A fixed list, so that it can be counted and holds no names.
pub const PLACES: &[&str] = &[
    "thread_list",
    "conversation",
    "composer",
    "approvals",
    "questions",
    "diff",
    "files",
    "terminal",
    "browser",
    "pull_requests",
    "issues",
    "settings",
    "notifications",
    "sign_in",
    "updates",
    "agent_tools",
    "command_line",
    "server",
    "other",
];

/// The most characters of `expected` and `actual`, and of `steps`.
pub const FIELD: usize = 300;
pub const STEPS: usize = 600;

/// What the reporter says.
#[derive(Clone, Debug, Default)]
pub struct Draft {
    pub kind: String,
    pub place: String,
    /// The tool or command it is about.
    pub subject: Option<String>,
    pub expected: String,
    pub actual: String,
    pub steps: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FiledBy {
    Agent,
    Person,
}

impl FiledBy {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Agent => "agent",
            Self::Person => "person",
        }
    }
}

/// What is added to a report without asking.
#[derive(Clone, Debug)]
pub struct Circumstances {
    pub id: String,
    pub now: talia_prims::DateTimeUtc,
    pub filed_by: FiledBy,
    /// Which build of talia, see [`version_in`].
    pub version: String,
    /// The operating system and processor, see [`system`].
    pub system: String,
    /// The kind of agent, never the name its user gave it.
    pub agent: Option<String>,
    /// Words no report may hold: names of the project, thread, branch, folder.
    pub private: Vec<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum Refusal {
    #[error("{0}")]
    Invalid(String),
    #[error("The report could not be kept: {0}")]
    Io(#[from] std::io::Error),
}

/// Names that say nothing of a user: talia's own, those of nearly every
/// repository, and the agents'. Whoever works on talia has it among their
/// projects, and a sign-in is called as its agent until its user names it.
const PUBLIC: &[&str] = &[
    "talia",
    "talialabs",
    "t3code",
    "t3 code",
    "main",
    "master",
    "origin",
    "github.com",
    "claude",
];

/// Whether a name says nothing of a user.
fn is_public(name: &str) -> bool {
    let name = name.trim().to_lowercase();
    let mut agents = issue::AGENTS.iter();
    PUBLIC.contains(&name.as_str()) || agents.any(|it| it.eq_ignore_ascii_case(&name))
}

const URL: &str = r"\b[a-z][a-z0-9+.-]*:\/\/[^\s\x60\x22'<>]+|\bwww\.[^\s\x60\x22'<>]+";
const IPV4: &str = r"\b\d{1,3}(?:\.\d{1,3}){3}(?::\d+)?\b";
/// With three colons or an empty part, or a time of day would be one.
const IPV6: &str =
    r"(?<![\w:])(?:(?:[0-9a-f]{1,4}:){3,7}[0-9a-f]{1,4}|[0-9a-f:]*::[0-9a-f:]+)(?![\w:])";
/// A name in the user's network or on the internet, and git's `owner/name`
/// after a host, which has no scheme.
const HOST: &str = r"\b(?:[a-z0-9_-]+@)?(?:[a-z0-9-]+\.)+(?:com|net|org|io|dev|ai|app|co|cloud|me|local|lan|internal|home|ts\.net|test|example|[a-z]{2})\b(?:[:\/][^\s\x60\x22'<>]*)?";
/// What follows a host that is out already: `:owner/name` or a path.
const REST: &str = r"\[redacted\][:\/][^\s\x60\x22'<>]+";
/// A path that starts at no root: two or more folders and a file name.
/// With `\`, one folder is enough: nobody writes `yes\no`.
const RELATIVE_PATH: &str = r"(?<![\w.\/-])(?:[\w.@-]+\/){2,}[\w.@-]*|(?:[\w.@-]+\\)+[\w.@-]+";
/// What is said to be a password or key and has a digit.
const SAID_SECRET: &str = r"\b(?:password|passphrase|pwd|secret|token|bearer|key)\b(?:\s+(?:is|was)\b)?\s*[:=]?\s*(?=\S*\d)\S+";

/// `text` without what looks private. It is not cut: a cut could leave half of
/// something that is no longer recognised.
pub fn clean(text: &str, private: &[String]) -> String {
    // A letter with an accent is one letter or two; names are compared as one.
    let text: String = text.nfc().collect();
    // A path in quotes ends with them; one without takes the rest of its line.
    let Some(text) = scrub::without_quoted_paths(&text) else {
        return scrub::REDACTED.to_owned();
    };
    let mut patterns = [
        scrub::CREDENTIAL_URL,
        scrub::EMAIL,
        scrub::TOKEN_PREFIX,
        scrub::JWT,
        URL,
        HOST,
        IPV4,
        IPV6,
        RELATIVE_PATH,
        SAID_SECRET,
    ]
    .map(str::to_owned)
    .to_vec();
    patterns.push(scrub::path());
    patterns.extend(names::patterns(&text, private));
    // All of them look at the text as it was written, and what any found goes:
    // a name inside an address would else save the rest of it.
    let Some(left) = scrub::redact_all(&text, patterns.iter().map(|it| (it.as_str(), "iu"))) else {
        return scrub::REDACTED.to_owned();
    };
    // Whatever stood right after it belonged to it.
    let Some(left) = scrub::redact_all(&left, [(REST, "iu")]) else {
        return scrub::REDACTED.to_owned();
    };
    let most = left.chars().count().saturating_mul(scrub::REDACTED.len());
    scrub::scrub(&left, &[], most).0.trim().to_owned()
}

/// Every name a report around this may not hold.
pub(crate) fn private_names(around: &Circumstances) -> Vec<String> {
    let mut private = around.private.clone();
    private.extend(scrub::machine());
    private
}

/// The report as it is kept, or why it is none.
pub(crate) fn written(
    draft: &Draft,
    around: &Circumstances,
) -> Result<serde_json::Map<String, serde_json::Value>, Refusal> {
    let one_of = |what: &str, value: &str, list: &[&str]| match list.contains(&value) {
        true => Ok(()),
        false => Err(Refusal::Invalid(format!(
            "{what} must be one of: {}.",
            list.join(", ")
        ))),
    };
    one_of("The kind", &draft.kind, KINDS)?;
    one_of("The place", &draft.place, PLACES)?;
    let subject = draft
        .subject
        .as_deref()
        .map(str::trim)
        .filter(|it| !it.is_empty());
    if subject.is_some_and(|subject| !is_subject(subject)) {
        return Err(Refusal::Invalid(
            "The subject is the name of one of talia's tools or commands, like `delegate_task` or `thread send`. Leave it out for anything else.".to_owned(),
        ));
    }
    let private = private_names(around);
    for (what, text, most) in [
        ("What you expected", &draft.expected, FIELD),
        ("What happened", &draft.actual, FIELD),
        ("The steps", &draft.steps, STEPS),
    ] {
        if text.chars().count() > most {
            return Err(Refusal::Invalid(format!(
                "{what} may have {most} characters at most."
            )));
        }
    }
    let expected = clean(&draft.expected, &private);
    let actual = clean(&draft.actual, &private);
    if expected.is_empty() || actual.is_empty() {
        return Err(Refusal::Invalid(
            "Say what you expected and what happened instead.".to_owned(),
        ));
    }
    let now = around.now.format_iso();
    let report = serde_json::json!({
        "format": 1,
        "id": around.id,
        "state": "open",
        "createdAt": now,
        "lastSeenAt": now,
        "seen": 1,
        "filedBy": around.filed_by.name(),
        "kind": draft.kind,
        "place": draft.place,
        "subject": subject,
        "expected": expected,
        "actual": actual,
        "steps": clean(&draft.steps, &private),
        "version": around.version,
        "system": around.system,
        "agent": around.agent,
    });
    match report {
        serde_json::Value::Object(report) => Ok(report),
        _ => Err(Refusal::Invalid("no report".to_owned())),
    }
}
