//! A key pasted into the message field (the web app's `secretRequest.ts`): how one is
//! recognised, how it is saved on the server, and what the message carries in its place.
//!
//! The value of a key goes into one request, [`store`], and nowhere else: a [`Call`] that is
//! private does not print what it carries, and nothing here prints a value.

use std::fmt;
use std::ops::Range;
use std::sync::LazyLock;

use regress::{Flags, Regex};
use serde_json::{Value, json};

use crate::Call;

/// Saves a key; the answer names the file it is in.
pub const STORE: &str = "secrets.storePasted";
/// The most the server takes, in UTF-16 units.
pub const LONGEST: usize = 4096;
/// What is said under a key that waits, and in the window that adds one.
pub const PRIVACY: &str =
    "Kept out of chat, in a private file this agent's commands can read for 24 hours";
/// What the confirmation of "Paste as is" says.
pub const AS_IS: &str = "The full key will appear in your draft and chat history if you send it.";

/// A recognised key.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret {
    pub value: String,
    /// What it is offered to be called: the assigned variable's name, or its provider's.
    pub name: String,
}

impl fmt::Debug for Secret {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = &self.name;
        write!(out, "Secret {{ name: {name:?}, value: [private] }}")
    }
}

/// A key and the line it was pasted as, which "Paste as is" writes back.
#[derive(Clone, PartialEq, Eq)]
pub struct Line {
    pub secret: Secret,
    pub text: String,
}

impl fmt::Debug for Line {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.secret.fmt(out)
    }
}

/// A paste with keys in it.
#[derive(Clone, PartialEq, Eq)]
pub struct Paste {
    pub lines: Vec<Line>,
    /// What stays in the message once the keys are out.
    pub rest: String,
}

/// Not the rest of the paste: what stays in the message is the person's own.
impl fmt::Debug for Paste {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut paste = out.debug_struct("Paste");
        paste.field("lines", &self.lines).finish_non_exhaustive()
    }
}

/// The shape of one provider's keys.
struct Shape {
    name: &'static str,
    value: Regex,
    /// What the random part must be drawn from, for the shapes that name has no other check of.
    random: Option<Alphabet>,
}

#[derive(Clone, Copy, PartialEq)]
enum Alphabet {
    Alphanumeric,
    Letters,
}

fn regex(pattern: &str, flags: &str) -> Regex {
    match Regex::with_flags(pattern, Flags::from(flags)) {
        Ok(regex) => regex,
        Err(error) => unreachable!("the pattern is part of the program: {error}"),
    }
}

// A prefix alone says too little: the whole value has the shape its provider issues. The first
// group is that prefix and a second one the random part.
static SHAPES: LazyLock<Vec<Shape>> = LazyLock::new(|| {
    use Alphabet::{Alphanumeric, Letters};
    let shapes: &[(&str, &str, Option<Alphabet>)] = &[
        ("OPENROUTER_API_KEY", r"^(sk-or-v1-)[0-9a-f]{64}$", None),
        (
            "ANTHROPIC_API_KEY",
            r"^(sk-ant-(?:api03|admin01)-)([A-Za-z0-9_-]{93})AA$",
            Some(Alphanumeric),
        ),
        (
            "CLAUDE_CODE_OAUTH_TOKEN",
            r"^(sk-ant-oat01-)[A-Za-z0-9_-]{80,120}$",
            Some(Alphanumeric),
        ),
        (
            "OPENAI_API_KEY",
            r"^(sk-(?:proj|svcacct|admin)-)(?:[A-Za-z0-9_-]{74}|[A-Za-z0-9_-]{58})T3BlbkFJ(?:[A-Za-z0-9_-]{74}|[A-Za-z0-9_-]{58})$",
            Some(Alphanumeric),
        ),
        (
            "OPENAI_API_KEY",
            r"^(sk-)[A-Za-z0-9]{20}T3BlbkFJ[A-Za-z0-9]{20}$",
            Some(Alphanumeric),
        ),
        ("GITHUB_TOKEN", r"^(gh[pousr]_)[A-Za-z0-9]{36}$", Some(Alphanumeric)),
        (
            "GITHUB_TOKEN",
            r"^(github_pat_)[A-Za-z0-9]{22}_[A-Za-z0-9]{59}$",
            Some(Alphanumeric),
        ),
        ("GOOGLE_API_KEY", r"^(AIza)[0-9A-Za-z_-]{35}$", Some(Alphanumeric)),
        ("GROQ_API_KEY", r"^(gsk_)[A-Za-z0-9]{52}$", Some(Alphanumeric)),
        ("XAI_API_KEY", r"^(xai-)[A-Za-z0-9]{80}$", Some(Alphanumeric)),
        ("HF_TOKEN", r"^(hf_)[A-Za-z]{34}$", Some(Letters)),
        ("PERPLEXITY_API_KEY", r"^(pplx-)[A-Za-z0-9]{48}$", Some(Alphanumeric)),
        ("REPLICATE_API_TOKEN", r"^(r8_)[A-Za-z0-9]{37}$", Some(Alphanumeric)),
        (
            "STRIPE_SECRET_KEY",
            r"^((?:sk|rk)_(?:live|test)_)[A-Za-z0-9]{24,247}$",
            Some(Alphanumeric),
        ),
        ("NPM_TOKEN", r"^(npm_)[A-Za-z0-9]{36}$", Some(Alphanumeric)),
        ("LINEAR_API_KEY", r"^(lin_api_)[A-Za-z0-9]{40}$", Some(Alphanumeric)),
        (
            "SENDGRID_API_KEY",
            r"^(SG\.)[A-Za-z0-9_-]{22}\.[A-Za-z0-9_-]{43}$",
            Some(Alphanumeric),
        ),
        (
            "SLACK_TOKEN",
            r"^(xox[bp]-)\d{6,}-\d{6,}(?:-\d{6,})?-[A-Za-z0-9]{24,64}$",
            None,
        ),
    ];
    let shapes = shapes.iter().map(|&(name, value, random)| Shape {
        name,
        value: regex(value, ""),
        random,
    });
    shapes.collect()
});

// These names are inlined into client bundles, so their values are published on purpose.
const PUBLIC_PREFIXES: [&str; 9] = [
    "NEXT_PUBLIC_",
    "NUXT_PUBLIC_",
    "EXPO_PUBLIC_",
    "PUBLIC_",
    "VITE_",
    "REACT_APP_",
    "VUE_APP_",
    "GATSBY_",
    "STORYBOOK_",
];

static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r#"^(?:export[ \t]+)?([A-Za-z_][A-Za-z0-9_]{0,63})[ \t]*=[ \t]*(["']?)([^\s"'#]+)\2(?:[ \t]*#.*)?$"#,
        "",
    )
});

static NAME: LazyLock<Regex> = LazyLock::new(|| regex(r"^[A-Za-z_][A-Za-z0-9_]{0,63}$", ""));

static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"\b([A-Za-z_][A-Za-z0-9_]{0,63}) \(saved in `([^`\r\n]+[\\/]secrets[\\/]files[\\/][0-9a-f]{32})`; read it inside commands and never print it\)",
        "",
    )
});

/// What JavaScript takes for white space: `trim` and `\s`.
fn space(c: char) -> bool {
    c.is_whitespace() && c != '\u{85}' || c == '\u{feff}'
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Real keys are random. An identifier that only shares a prefix (`gsk_the_name_of_something`)
/// has no digits or no run of capitals.
fn looks_random(body: &str, alphabet: Alphabet) -> bool {
    let mut bytes = body.bytes();
    let lower = bytes.any(|one| one.is_ascii_lowercase());
    let capitals = body.as_bytes().windows(2);
    let capitals = { capitals }.any(|two| two.iter().all(u8::is_ascii_uppercase));
    let digit = || body.bytes().any(|one| one.is_ascii_digit());
    lower && capitals && (alphabet == Alphabet::Letters || digit())
}

fn shape(value: &str) -> Option<&'static str> {
    for shape in SHAPES.iter() {
        let Some(found) = shape.value.find(value) else {
            continue;
        };
        if let Some(alphabet) = shape.random {
            let prefix = found.group(1).map_or(0, |range| range.len());
            let body = found.group(2).unwrap_or(prefix..value.len());
            if !looks_random(&value[body], alphabet) {
                return None;
            }
        }
        return Some(shape.name);
    }
    None
}

/// A paste that is one provider key, or one line assigning a value to a variable.
#[must_use]
pub fn detect(text: &str) -> Option<Secret> {
    let trimmed = text.trim_matches(space);
    if trimmed.is_empty() || units(trimmed) > 512 {
        return None;
    }
    let assigned = ASSIGNMENT.find(trimmed);
    let group = |index| {
        let range = assigned.as_ref()?.group(index)?;
        Some(&trimmed[range])
    };
    let variable = group(1);
    let upper = variable.map(str::to_ascii_uppercase);
    if let Some(upper) = upper
        && PUBLIC_PREFIXES
            .iter()
            .any(|prefix| upper.starts_with(prefix))
    {
        return None;
    }
    let value = group(3).unwrap_or(trimmed);
    // An assignment of anything else is just a line of text.
    let provider = shape(value)?;
    Some(Secret {
        value: value.to_owned(),
        name: variable.unwrap_or(provider).to_owned(),
    })
}

/// The lines of a text, each with what ends it.
fn lines(text: &str) -> impl Iterator<Item = (&str, &str)> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let end = rest.find(['\r', '\n']).unwrap_or(rest.len());
        let (line, after) = rest.split_at(end);
        let ending = if after.starts_with("\r\n") {
            2
        } else {
            usize::from(!after.is_empty())
        };
        let (ending, after) = after.split_at(ending);
        rest = after;
        Some((line, ending))
    })
}

/// The keys of a paste, each on a line of its own, and what stays of it. `None` when it has
/// none: it is then pasted as it is. A value that `left` says was left in on purpose stays.
#[must_use]
pub fn detect_lines(text: &str, left: impl Fn(&str) -> bool) -> Option<Paste> {
    let mut found = Vec::new();
    let mut rest = String::new();
    for (line, ending) in lines(text) {
        match detect(line).filter(|secret| !left(&secret.value)) {
            Some(secret) => found.push(Line {
                secret,
                text: line.to_owned(),
            }),
            None => {
                rest.push_str(line);
                rest.push_str(ending);
            }
        }
    }
    if found.is_empty() {
        return None;
    }
    if rest.trim_matches(space).is_empty() {
        rest.clear();
    }
    Some(Paste { lines: found, rest })
}

/// The shortest recognised key is longer than this, so typing never pays for detection.
const MIN_INSERT: usize = 20;

/// The keys one change of a text put into it, for what arrives other than by a paste: a drop, or
/// a drag. The range is that of the inserted words in `next`.
#[must_use]
pub fn in_edit(
    previous: &str,
    next: &str,
    left: impl Fn(&str) -> bool,
) -> Option<(Range<usize>, Paste)> {
    if units(next) < MIN_INSERT {
        return None;
    }
    let same = previous.chars().zip(next.chars());
    let prefix: usize = same
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    let same = previous[prefix..].chars().rev();
    let same = same.zip(next[prefix..].chars().rev());
    let suffix: usize = same
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a.len_utf8())
        .sum();
    // A replaced selection counts what was inserted, not how much the text grew.
    if units(&next[prefix..next.len() - suffix]) < MIN_INSERT {
        return None;
    }
    // Keys are whole tokens; an insert sharing letters with its neighbours must not lose them.
    let mut start = prefix;
    let mut end = next.len() - suffix;
    let word = |c: Option<char>| c.is_some_and(|c| !space(c));
    if word(next[start..].chars().next()) {
        while let Some(before) = next[..start].chars().next_back().filter(|&c| !space(c)) {
            start -= before.len_utf8();
        }
    }
    if word(next[..end].chars().next_back()) {
        while let Some(after) = next[end..].chars().next().filter(|&c| !space(c)) {
            end += after.len_utf8();
        }
    }
    let paste = detect_lines(&next[start..end], left)?;
    Some((start..end, paste))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameProblem {
    Invalid,
    Taken,
}

impl NameProblem {
    /// What the window that adds a key says of it.
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Taken => "This message already has a key with that name.",
            Self::Invalid => {
                "Use letters, digits and underscores, starting with a letter or underscore."
            }
        }
    }
}

/// Why a typed name cannot label a key; a name that reads as a key is not one either.
#[must_use]
pub fn name_problem<'a>(
    name: &str,
    taken: impl IntoIterator<Item = &'a str>,
) -> Option<NameProblem> {
    if NAME.find(name).is_none() || detect(name).is_some() {
        return Some(NameProblem::Invalid);
    }
    let taken = taken.into_iter().any(|one| one == name);
    taken.then_some(NameProblem::Taken)
}

/// What the message carries in place of a stored key; the file path is all the agent needs.
#[must_use]
pub fn reference(name: &str, file: &str) -> String {
    format!("{name} (saved in `{file}`; read it inside commands and never print it)")
}

/// A saved key's place in a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference<'a> {
    pub name: &'a str,
    pub file: &'a str,
    pub range: Range<usize>,
}

#[must_use]
pub fn references(text: &str) -> Vec<Reference<'_>> {
    if !text.contains("never print it)") {
        return Vec::new();
    }
    let found = REFERENCE.find_iter(text).filter_map(|found| {
        Some(Reference {
            name: &text[found.group(1)?],
            file: &text[found.group(2)?],
            range: found.range(),
        })
    });
    found.collect()
}

/// The words with each saved key as its name, for showing a sent message.
#[must_use]
pub fn named(text: &str) -> std::borrow::Cow<'_, str> {
    let found = references(text);
    if found.is_empty() {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    for one in found {
        out.push_str(&text[at..one.range.start]);
        out.push_str(one.name);
        at = one.range.end;
    }
    out.push_str(&text[at..]);
    out.into()
}

/// Saves one key for a thread. It is never sent a second time by itself.
#[must_use]
pub fn store(thread: &str, value: &str) -> Call {
    Call::change(STORE, json!({ "threadId": thread, "value": value })).private()
}

/// The file of [`store`]'s answer.
#[must_use]
pub fn stored(answer: &Value) -> Option<String> {
    let file = answer["file"].as_str().filter(|file| !file.is_empty());
    file.map(str::to_owned)
}

#[cfg(test)]
mod tests;
