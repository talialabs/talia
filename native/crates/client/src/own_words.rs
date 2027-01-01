//! The server and the agents' drivers call the running program "T3 Code" or only "T3", as upstream
//! does: the unmodified web app gets the same words. This app is talia, and shows its name there.
//!
//! Only whole sentences of the table (`own_words.txt`) are changed, and only where the server's
//! own words come in: errors, notices, states. What a person or an agent wrote is never given to
//! this module. The words are changed as they are read, so what is shown, copied, found in the
//! thread, read aloud and notified is one text.

use std::borrow::Cow;
use std::sync::LazyLock;

use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::thread::agent::Record;
use crate::wire::TurnItem;

/// Whether a text has the other name as a word, with "Code" or without.
fn names_theirs(text: &str) -> bool {
    text.match_indices("T3").any(|(at, name)| {
        let (before, after) = (&text[..at], &text[at + name.len()..]);
        !before.ends_with(char::is_alphanumeric)
            && (after.starts_with(' ') || after.starts_with("'s"))
    })
}

/// Each sentence as the words between its holes.
static SENTENCES: LazyLock<Vec<Vec<&'static str>>> = LazyLock::new(|| lines().map(parts).collect());

fn lines() -> impl Iterator<Item = &'static str> {
    include_str!("own_words.txt")
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
}

/// The words between the holes: always one more than there are holes. Other words before or after
/// the sentence are a hole too.
fn parts(line: &'static str) -> Vec<&'static str> {
    let (before, line) = match line.strip_prefix('…') {
        Some(line) => (true, line),
        None => (false, line),
    };
    let (after, mut line) = match line.strip_suffix('…') {
        Some(line) => (true, line),
        None => (false, line),
    };
    let mut parts = Vec::new();
    if before {
        parts.push("");
    }
    while let Some((words, rest)) = line.split_once('{') {
        let Some((_, rest)) = rest.split_once('}') else {
            break;
        };
        parts.push(words);
        line = rest;
    }
    parts.push(line);
    if after {
        parts.push("");
    }
    parts
}

/// What a text has in the holes of a sentence, when it is that sentence.
fn holes<'a>(text: &'a str, parts: &[&str]) -> Option<Vec<&'a str>> {
    let (first, rest) = parts.split_first()?;
    let mut text = text.strip_prefix(first)?;
    let Some((last, middle)) = rest.split_last() else {
        return text.is_empty().then(Vec::new);
    };
    let mut holes = Vec::with_capacity(rest.len());
    for words in middle {
        let (hole, after) = text.split_once(words)?;
        holes.push(hole);
        text = after;
    }
    holes.push(text.strip_suffix(last)?);
    // What is open at an end could take a whole other sentence with it, which would then keep the
    // other name beside this one: better the whole text as it came.
    let open = |words: &str| !words.contains(char::is_alphanumeric);
    let more = |hole: Option<&&str>| hole.is_some_and(|hole| names_theirs(hole));
    let mixed = open(first) && more(holes.first()) || open(last) && more(holes.last());
    (!mixed).then_some(holes)
}

/// The sentence's own words with this app's name.
fn ours(words: &str) -> String {
    /// The app on GitHub is called so whoever signs in with it.
    const ON_GITHUB: &str = "T3 Code for GitHub";
    const ON_A_MAC: &str = "allow talia (or T3 Code) under";
    let words: Vec<String> = words
        .split(ON_GITHUB)
        .map(|words| {
            words
                // A Mac lists the app there that started the server, and the words do not say which.
                .replace("allow T3 Code under", ON_A_MAC)
                .split(ON_A_MAC)
                .map(|words| {
                    words
                        .replace("T3 Connect", "Talia Connect")
                        .replace("T3 Code", "talia")
                        .replace("T3 ", "talia ")
                        .replace("T3's", "talia's")
                        .replace("(~/.t3 by default)", "(~/.talia by default)")
                        // talia's server does not read the variable.
                        .replace("T3CODE_HOME (or --base-dir)", "--base-dir")
                })
                .collect::<Vec<_>>()
                .join(ON_A_MAC)
        })
        .collect();
    words.join(ON_GITHUB)
}

/// A text of the server as this app shows it: a sentence of the table names talia, anything else
/// stays as it is, and so does what the server filled in, unless that is such a sentence too.
#[must_use]
pub fn said(text: &str) -> Cow<'_, str> {
    if !names_theirs(text) {
        return Cow::Borrowed(text);
    }
    let known = { SENTENCES.iter() }.find_map(|parts| Some((parts, holes(text, parts)?)));
    let Some((parts, holes)) = known else {
        return Cow::Borrowed(text);
    };
    let mut out = String::with_capacity(text.len());
    let mut holes = holes.into_iter();
    for words in parts {
        out.push_str(&ours(words));
        // One sentence can hold another as its reason, which is the server's too.
        out.push_str(&said(holes.next().unwrap_or_default()));
    }
    Cow::Owned(out)
}

fn rename(text: &mut String) {
    let new = match said(text) {
        Cow::Owned(new) => new,
        Cow::Borrowed(_) => return,
    };
    *text = new;
}

/// The same for a value of the server's, in the members that hold its own words.
pub(crate) fn rename_in(value: &mut Value) {
    const OWN: &[&str] = &["message", "detail", "reason", "error", "hostStatusDetail"];
    match value {
        Value::Array(all) => all.iter_mut().for_each(rename_in),
        Value::Object(members) => {
            for (key, value) in members {
                match value {
                    Value::String(text) if OWN.contains(&key.as_str()) => rename(text),
                    value => rename_in(value),
                }
            }
        }
        _ => {}
    }
}

/// [`rename_in`] of a copy.
pub(crate) fn renamed(value: &Value) -> Value {
    let mut value = value.clone();
    rename_in(&mut value);
    value
}

/// A member that holds the server's own words.
pub(crate) fn read<'de, D: Deserializer<'de>>(from: D) -> Result<Option<String>, D::Error> {
    let mut text = Option::<String>::deserialize(from)?;
    if let Some(text) = &mut text {
        rename(text);
    }
    Ok(text)
}

/// The same for an item of a thread, if it is of a kind that the server itself words.
pub(crate) fn rename_in_item(item: &mut TurnItem) {
    let texts: Vec<&mut Option<String>> = match item.kind.as_str() {
        "error" => vec![&mut item.title],
        "system_notice" => vec![&mut item.title, &mut item.message],
        "run_interrupt_result" => vec![&mut item.message],
        "notification" | "compaction" => vec![&mut item.summary],
        // The result of one that ended well is what the agent wrote.
        "subagent" if item.status != "completed" => vec![&mut item.result],
        _ => return,
    };
    for text in texts.into_iter().flatten() {
        rename(text);
    }
    rename_in(&mut item.failure);
    if let Value::String(detail) = &mut item.detail {
        rename(detail);
    }
}

/// The same for what the server records about a subagent beside its item: as there, the result of
/// one that ended well is what the agent wrote.
pub(crate) fn rename_in_record(record: &mut Record) {
    if let Some(result) = &mut record.result
        && record.status != "completed"
    {
        rename(result);
    }
}

#[cfg(test)]
mod tests;
