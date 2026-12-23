//! A thread as a chip of a message, which is how a side chat's result is brought back: the link that
//! stands in the words and the record that goes with them (`composerContextReferences.ts`). The
//! server gives the agent what the record names.

use std::borrow::Cow;
use std::ops::Range;

use serde_json::{Value, json};

const HREF: &str = "](t3-context://v1/thread/";
/// `COMPOSER_CONTEXT_LABEL_MAX_CHARS`, in UTF-16 units.
const LONGEST: usize = 200;

/// A thread's link in some words, at these bytes.
#[derive(Debug, PartialEq, Eq)]
pub struct Link<'a> {
    pub range: Range<usize>,
    pub label: &'a str,
    pub id: &'a str,
}

/// `toKindScopedComposerContextId("thread", ..)`.
#[must_use]
pub fn context_id(thread: &str) -> String {
    let id = format!("thread_{thread}");
    let fits = |letter: char| letter.is_ascii_alphanumeric() || letter == '_' || letter == '-';
    if id.len() <= 128 && id.chars().all(fits) {
        return id;
    }
    let mut slug = String::new();
    let mut gap = false;
    for letter in id.chars() {
        if fits(letter) {
            slug.push(letter);
            gap = false;
        } else if !gap {
            slug.push('-');
            gap = true;
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(48).collect();
    let slug = if slug.is_empty() { "ctx" } else { &slug };
    format!("{slug}-{}", hash(&id))
}

/// Upstream's `fnv1a64`: two halves of 32 bits, one read from each end.
fn hash(words: &str) -> String {
    let units: Vec<u16> = words.encode_utf16().collect();
    let step = |hash: u32, unit: &u16| (hash ^ u32::from(*unit)).wrapping_mul(0x0100_0193);
    let forward = units.iter().fold(0x811c_9dc5, step);
    let reverse = units.iter().rev().fold(0x9dc5_811c, step);
    format!("{forward:08x}{reverse:08x}")
}

/// `sanitizeComposerContextLabel` of a thread's title.
#[must_use]
pub fn label(title: &str) -> String {
    let plain = |letter: char| matches!(letter, '[' | ']' | '\\') || crate::quotes::space(letter);
    let words: Vec<&str> = title.split(plain).filter(|word| !word.is_empty()).collect();
    let mut units = 0;
    let mut label: String = (words.join(" ").chars())
        .take_while(|letter| {
            units += letter.len_utf16();
            units <= LONGEST
        })
        .collect();
    label.truncate(label.trim_end().len());
    if label.is_empty() {
        "thread".to_owned()
    } else {
        label
    }
}

/// The link that stands in a message for the thread.
#[must_use]
pub fn link(title: &str, thread: &str) -> String {
    format!("[{}{HREF}{})", label(title), context_id(thread))
}

/// The thread links in `words`.
#[must_use]
pub fn links(words: &str) -> Vec<Link<'_>> {
    let mut found = Vec::new();
    for (middle, _) in words.match_indices(HREF) {
        let before = &words[..middle];
        let Some(open) = before.rfind(['[', ']', '\n']) else {
            continue;
        };
        let after = &words[middle + HREF.len()..];
        let id = after.find(|letter: char| {
            !(letter.is_ascii_alphanumeric() || letter == '_' || letter == '-')
        });
        let Some(end) = id.filter(|end| *end > 0 && after[*end..].starts_with(')')) else {
            continue;
        };
        if words.as_bytes()[open] == b'[' {
            found.push(Link {
                range: open..middle + HREF.len() + end + 1,
                label: &words[open + 1..middle],
                id: &after[..end],
            });
        }
    }
    found
}

/// `words` with each thread's link as its title, for where they are read.
#[must_use]
pub fn shown(words: &str) -> Cow<'_, str> {
    let found = links(words);
    if found.is_empty() {
        return Cow::Borrowed(words);
    }
    let mut out = String::with_capacity(words.len());
    let mut at = 0;
    for one in found {
        out.push_str(&words[at..one.range.start]);
        out.push_str(one.label);
        at = one.range.end;
    }
    out.push_str(&words[at..]);
    Cow::Owned(out)
}

/// The `context` of a message whose words link to threads that `known` names by their ids.
#[must_use]
pub fn context<'a>(
    words: &str,
    environment: &str,
    known: impl Iterator<Item = &'a str> + Clone,
) -> Option<Value> {
    let mut records: Vec<Value> = Vec::new();
    for one in links(words) {
        if records.iter().any(|record| record["contextId"] == one.id) {
            continue;
        }
        let Some(thread) = known.clone().find(|thread| context_id(thread) == one.id) else {
            continue;
        };
        let label = label(one.label);
        records.push(json!({
            "version": 1, "kind": "thread", "contextId": one.id, "label": label,
            "environmentId": environment, "threadId": thread, "title": label,
        }));
    }
    (!records.is_empty()).then(|| json!({"version": 1, "records": records}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_are_what_the_web_apps_own_code_writes() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/upstream/expected/aside.json"))
                .expect("the file the script writes");
        for case in &cases {
            let said = |name: &str| case[name].as_str().expect(name);
            let (thread, title) = (said("thread"), said("title"));
            assert_eq!(context_id(thread), said("contextId"), "{thread}");
            assert_eq!(label(title), said("label"), "{title}");
            assert_eq!(link(title, thread), said("link"), "{title}");
            let words = format!("See {} now", said("link"));
            let found = context(&words, "environment-1", std::iter::once(thread));
            assert_eq!(found.expect("a record")["records"][0], case["record"]);
            assert_eq!(shown(&words), format!("See {} now", said("label")));
        }
        assert!(cases.len() > 5, "{}", cases.len());
    }

    #[test]
    fn what_is_no_link_of_a_thread_stays() {
        for words in [
            "[x](t3-context://v1/diff/abc)",
            "x](t3-context://v1/thread/abc)",
            "[x](t3-context://v1/thread/)",
            "[x](t3-context://v1/thread/a b)",
        ] {
            assert!(links(words).is_empty(), "{words}");
        }
        assert_eq!(
            context("[x](t3-context://v1/thread/gone)", "e", [].into_iter()),
            None
        );
    }
}
