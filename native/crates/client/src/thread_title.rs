//! What a message's words come to in the title of the thread they start
//! (`threadTitleTextFromPrompt` in `client-runtime/src/operations/threadTitle.ts`): every chip as
//! what it says, never as the link that stands in the message.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;

use crate::{glance::drafts, quotes};

/// The words on one line, and how many pictures stand among them as chips.
pub(crate) fn words(text: &str) -> (String, usize) {
    let mut pictures = HashSet::new();
    let mut named = String::with_capacity(text.len());
    let mut at = 0;
    for link in quotes::context_links(text) {
        named.push_str(&text[at..link.range.start]);
        if link.kind == "image" {
            pictures.insert(link.id);
        } else {
            named.push_str(&link.name());
        }
        at = link.range.end;
    }
    named.push_str(&text[at..]);
    let plain = quotes::plain(&models_as_slugs(&drafts::file_links(&named)));
    let words: Vec<&str> = plain
        .split(quotes::space)
        .filter(|word| !word.is_empty())
        .collect();
    (words.join(" "), pictures.len())
}

/// `MODEL_MENTION_PATTERN` without its look behind.
static MODEL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"model:([a-zA-Z][a-zA-Z0-9_-]*)/([^\s\x{feff},"']+)"#).expect("a fixed pattern")
});

/// `model:claude/opus` as `opus` (`modelMentionsAsSlugs`).
fn models_as_slugs(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let (mut copied, mut from) = (0, 0);
    while let Some(found) = MODEL.captures_at(text, from) {
        let (Some(all), Some(slug)) = (found.get(0), found.get(2)) else {
            break;
        };
        let before = text[..all.start()].chars().next_back();
        let free = before
            .is_none_or(|one| quotes::space(one) || matches!(one, ',' | '(' | '[' | '"' | '\''));
        if !free {
            from = all.start() + "model:".len();
            continue;
        }
        from = all.end();
        let slug = trimmed(slug.as_str());
        if slug.is_empty() {
            continue;
        }
        out.push_str(&text[copied..all.start()]);
        out.push_str(slug);
        copied = all.end() - (found[2].len() - slug.len());
    }
    out.push_str(&text[copied..]);
    out
}

/// A model's name without the brackets and the marks of the sentence around it (`trimModelSlug`).
fn trimmed(slug: &str) -> &str {
    let mut open = Vec::new();
    let mut end = slug.len();
    for (at, letter) in slug.char_indices() {
        match letter {
            '(' | '[' => open.push(letter),
            ')' | ']' if open.pop() != Some(if letter == ')' { '(' } else { '[' }) => {
                end = at;
                break;
            }
            _ => {}
        }
    }
    slug[..end].trim_end_matches(['.', ';', ':', '!', '?'])
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use crate::threads::title;

    /// What the web app's own code answered (`tests/upstream/thread-title.mjs`).
    #[test]
    fn a_title_is_the_web_apps() {
        let kept = include_str!("../tests/upstream/expected/thread-title.json");
        let kept: Vec<Value> = serde_json::from_str(kept).expect("the kept answers");
        assert!(kept.len() > 20);
        for one in kept {
            let (text, pictures) = (
                one["text"].as_str().expect("text"),
                one["pictures"].as_u64(),
            );
            let pictures = usize::try_from(pictures.expect("a number")).expect("a few");
            assert_eq!(title(text, pictures), one["title"], "{text}");
        }
    }
}
