//! What a markdown field of a pull request completes, `@login`, `#123` and GitLab's `!123`: the
//! web app's `pullRequestComposerTrigger.ts`. Places in the text are bytes, at the start of a
//! letter.

use std::sync::LazyLock;

use icu_normalizer::ComposingNormalizerBorrowed;
use regex::Regex;
use serde::Deserialize;

use crate::pull_edit::fold;

/// How many suggestions the list holds.
pub const LIMIT: usize = 8;

const SEARCH_UNITS: usize = 100;

/// `SCRIPT_PUNCTUATION`: the marks of scripts that write no space around them.
const SCRIPT: &str =
    r"[\p{P}\p{S}&&[\x{3000}-\x{303F}\x{FF00}-\x{FFEF}\x{060C}\x{061B}\x{061F}\x{06D4}]]";

static SCRIPT_MARK: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(&format!("^{SCRIPT}$")).ok());

static TOKEN: LazyLock<Option<Regex>> = LazyLock::new(|| {
    // Only a mention may open parentheses: `(#12` is as likely a link's anchor as a reference.
    Regex::new(
        r"^(?:(\(*)@([\p{L}\p{N}_][\p{L}\p{M}\p{N}_.-]*)?|([#!])([\p{L}\p{N}_-][\p{L}\p{M}\p{N}_-]*)?)$",
    )
    .ok()
});

/// What the host of a pull request can complete.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Support {
    pub mentions: bool,
    pub sigils: Vec<String>,
}

impl Support {
    /// Whether any sigil opens a list at all.
    #[must_use]
    pub fn completes(&self) -> bool {
        self.mentions || !self.sigils.is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trigger {
    /// `@`, `#` or `!`.
    pub sigil: char,
    pub query: String,
    pub start: usize,
    pub end: usize,
}

impl Trigger {
    #[must_use]
    pub fn mention(&self) -> bool {
        self.sigil == '@'
    }
}

/// White space as JavaScript counts it.
fn space(letter: char) -> bool {
    matches!(
        letter,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

fn script_mark(letter: char) -> bool {
    let mut held = [0; 4];
    (SCRIPT_MARK.as_ref()).is_some_and(|mark| mark.is_match(letter.encode_utf8(&mut held)))
}

fn boundary(letter: char) -> bool {
    space(letter) || script_mark(letter)
}

fn floor(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// The `@login`, `#123` or `!123` being typed at the caret, when the caret is at its end and the
/// host completes that sigil.
#[must_use]
pub fn detect(text: &str, cursor: usize, support: &Support) -> Option<Trigger> {
    let end = floor(text, cursor);
    let next = text[end..].chars().next();
    let closes = next == Some(')');
    if next.is_some_and(|next| !boundary(next)) && !closes {
        return None;
    }
    let start = (text[..end].char_indices().rev())
        .find(|(_, letter)| boundary(*letter))
        .map_or(0, |(at, letter)| at + letter.len_utf8());
    let found = TOKEN.as_ref()?.captures(&text[start..end])?;
    let part = |at| found.get(at).map_or("", |part| part.as_str());
    if let Some(sigil) = part(3).chars().next() {
        let linked = !closes && support.sigils.iter().any(|one| one == part(3));
        return linked.then(|| Trigger {
            sigil,
            query: part(4).to_owned(),
            start,
            end,
        });
    }
    support.mentions.then(|| Trigger {
        sigil: '@',
        query: part(2).to_owned(),
        start: start + part(1).len(),
        end,
    })
}

#[derive(Debug, PartialEq, Eq)]
pub struct Insertion {
    /// What goes over the trigger.
    pub words: String,
    /// Where the caret goes after.
    pub cursor: usize,
    /// The trigger is found again there, so the list is to stay closed until the text changes.
    pub still_triggers: bool,
}

/// Puts `token` in the place of the trigger, with the caret past the space after it. Before `)` or
/// a mark of a script without spaces no space is added.
#[must_use]
pub fn insert(text: &str, trigger: &Trigger, token: &str) -> Insertion {
    let following = text[floor(text, trigger.end)..].chars().next();
    let still_triggers = following.is_some_and(|next| next == ')' || script_mark(next));
    let spaced = matches!(following, Some(' ' | '\t'));
    let words = if still_triggers || spaced {
        token.to_owned()
    } else {
        format!("{token} ")
    };
    let cursor = trigger.start + words.len() + usize::from(spaced);
    Insertion {
        words,
        cursor,
        still_triggers,
    }
}

/// What a rest in the typing is waited for on: the sigil and what the host would be searched for.
#[must_use]
pub fn key(trigger: &Trigger) -> String {
    let mut query = trigger.query.clone();
    if query.encode_utf16().count() > SEARCH_UNITS {
        query = ComposingNormalizerBorrowed::new_nfc()
            .normalize(&query)
            .into_owned();
    }
    let mut units = 0;
    let cut: String = (query.chars())
        .take_while(|letter| {
            units += letter.len_utf16();
            units <= SEARCH_UNITS
        })
        .collect();
    format!("{}{cut}", trigger.sigil)
}

fn number_query(query: &str) -> &str {
    if query.is_empty() || !query.bytes().all(|byte| byte.is_ascii_digit()) {
        return query;
    }
    let trimmed = query.trim_start_matches('0');
    if trimmed.is_empty() {
        &query[query.len() - 1..]
    } else {
        trimmed
    }
}

/// What to search the host for, given the key that last rested. Until one of this sigil has, the
/// host is asked for its list as it is, which narrows here.
#[must_use]
pub fn search(sigil: char, rested: Option<&str>) -> Option<String> {
    let query = rested?.strip_prefix(sigil)?;
    if query.is_empty() {
        return None;
    }
    Some(if sigil == '@' {
        query.to_owned()
    } else {
        number_query(query).to_owned()
    })
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default, rename_all = "camelCase")]
pub struct User {
    pub login: String,
    pub name: Option<String>,
}

/// An issue or change request, with the words the host links.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Reference {
    pub reference: String,
    /// `issue` or `change-request`.
    pub kind: String,
    pub number: u64,
    pub title: String,
    /// `open`, `closed` or `merged`.
    pub state: String,
}

/// What `pullRequests.filterOptions` says of it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Options {
    #[serde(deserialize_with = "crate::lenient::rows")]
    pub authors: Vec<User>,
    #[serde(deserialize_with = "crate::lenient::rows")]
    pub references: Vec<Reference>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Completion {
    Mention(User),
    Reference(Reference),
}

impl Completion {
    /// The words it puts in the field.
    #[must_use]
    pub fn token(&self) -> String {
        match self {
            Self::Mention(user) => format!("@{}", user.login),
            Self::Reference(one) => one.reference.clone(),
        }
    }
}

/// The host's options, narrowed to what is typed now.
#[must_use]
pub fn completions(trigger: &Trigger, options: &Options) -> Vec<Completion> {
    let needle = fold(&trigger.query);
    if trigger.mention() {
        return (options.authors.iter())
            .filter(|user| {
                fold(&user.login).contains(&needle)
                    || (user.name.as_deref()).is_some_and(|name| fold(name).contains(&needle))
            })
            .take(LIMIT)
            .map(|user| Completion::Mention(user.clone()))
            .collect();
    }
    let number = number_query(&needle);
    (options.references.iter())
        .filter(|one| {
            one.reference.starts_with(trigger.sigil)
                && (one.number.to_string().starts_with(number)
                    || fold(&one.title).contains(&needle))
        })
        .take(LIMIT)
        .map(|one| Completion::Reference(one.clone()))
        .collect()
}
