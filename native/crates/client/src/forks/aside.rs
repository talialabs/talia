//! A thread as a chip of a message, which is how a side chat's result is brought back: the link that
//! stands in the words and the record that goes with them (`composerContextReferences.ts`). The
//! server gives the agent what the record names.

use serde_json::{Value, json};

use crate::quotes::context_links;

const HREF: &str = "](t3-context://v1/thread/";
/// `COMPOSER_CONTEXT_LABEL_MAX_CHARS`, in UTF-16 units.
const LONGEST: usize = 200;

/// `toKindScopedComposerContextId("thread", ..)`.
#[must_use]
pub fn context_id(thread: &str) -> String {
    scoped_id("thread", thread)
}

/// Whether this is the [`context_id`] of the thread. Makes no words for the ids that servers give.
#[must_use]
pub fn names(id: &str, thread: &str) -> bool {
    const KIND: &str = "thread_";
    if KIND.len() + thread.len() <= 128 && thread.chars().all(fits) {
        return id.strip_prefix(KIND) == Some(thread);
    }
    context_id(thread) == id
}

fn fits(letter: char) -> bool {
    letter.is_ascii_alphanumeric() || letter == '_' || letter == '-'
}

/// `toKindScopedComposerContextId`.
#[must_use]
pub fn scoped_id(kind: &str, producer: &str) -> String {
    let id = format!("{kind}_{producer}");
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
    label_or(title, "thread")
}

/// `sanitizeComposerContextLabel`: the kind stands where nothing is left.
pub(crate) fn label_or(title: &str, kind: &str) -> String {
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
        kind.to_owned()
    } else {
        label
    }
}

/// The link that stands in a message for the thread.
#[must_use]
pub fn link(title: &str, thread: &str) -> String {
    format!("[{}{HREF}{})", label(title), context_id(thread))
}

/// The [`context_id`] in a chip's link, if it is a thread's.
#[must_use]
pub fn linked(link: &str) -> Option<&str> {
    let (_, id) = link.split_once(HREF)?;
    id.strip_suffix(')')
}

/// A machine as a chip (`environmentContextRecord`): the link, and the record that goes with it.
#[must_use]
pub fn machine(environment: &str, name: &str) -> (String, Value) {
    let id = scoped_id("environment", environment);
    let label = label_or(name, "environment");
    let link = format!("[{label}](t3-context://v1/environment/{id})");
    let record = json!({
        "version": 1, "kind": "environment", "contextId": id, "label": label,
        "environmentId": environment,
    });
    (link, record)
}

/// The record of a thread's chip (`threadContextRecord`): the thread and the machine it is on.
#[must_use]
pub fn thread(environment: &str, thread: &str, title: &str) -> Value {
    let label = label(title);
    json!({
        "version": 1, "kind": "thread", "contextId": context_id(thread), "label": label,
        "environmentId": environment, "threadId": thread, "title": label,
    })
}

/// The `context` of a message whose words link to threads that `known` names by their ids.
#[must_use]
pub fn context<'a>(
    words: &str,
    environment: &str,
    known: impl Iterator<Item = &'a str> + Clone,
) -> Option<Value> {
    let mut records: Vec<Value> = Vec::new();
    for one in context_links(words) {
        if one.kind != "thread" {
            continue;
        }
        if records.iter().any(|record| record["contextId"] == one.id) {
            continue;
        }
        let Some(found) = known.clone().find(|found| context_id(found) == one.id) else {
            continue;
        };
        records.push(thread(environment, found, one.label));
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
            assert!(names(said("contextId"), thread), "{thread}");
            assert!(!names(said("contextId"), "another"), "{thread}");
            assert_eq!(label(title), said("label"), "{title}");
            assert_eq!(link(title, thread), said("link"), "{title}");
            assert_eq!(linked(said("link")), Some(said("contextId")), "{title}");
            let words = format!("See {} now", said("link"));
            let found = context(&words, "environment-1", std::iter::once(thread));
            assert_eq!(found.expect("a record")["records"][0], case["record"]);
        }
        assert!(cases.len() > 5, "{}", cases.len());
    }

    #[test]
    fn a_machines_chip_is_what_the_web_apps_own_code_writes() {
        let cases: Vec<Value> = serde_json::from_str(include_str!(
            "../../tests/upstream/expected/aside-machines.json"
        ))
        .expect("the file the script writes");
        for case in &cases {
            let said = |name: &str| case[name].as_str().expect(name);
            let (link, record) = machine(said("environment"), said("name"));
            assert_eq!(link, said("link"));
            assert_eq!(record, case["record"]);
        }
        assert!(cases.len() > 3, "{}", cases.len());
    }

    #[test]
    fn what_is_no_link_of_a_thread_stays() {
        for words in [
            "[x](t3-context://v1/diff/abc)",
            "x](t3-context://v1/thread/abc)",
            "[x](t3-context://v1/thread/)",
            "[x](t3-context://v1/thread/a b)",
        ] {
            let known = ["abc"].into_iter();
            assert_eq!(context(words, "e", known), None, "{words}");
        }
        assert_eq!(
            context("[x](t3-context://v1/thread/gone)", "e", [].into_iter()),
            None
        );
    }
}
