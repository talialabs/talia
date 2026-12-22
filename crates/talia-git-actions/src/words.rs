//! The texts of an action: the typed message, what progress shows and what the
//! closing notice says (`GitManager.ts`).

use std::sync::LazyLock;

use regex::Regex;
use talia_prims::js;
use unicode_segmentation::UnicodeSegmentation as _;

const PROGRESS_UNITS: usize = 500;
const DESCRIPTION_UNITS: usize = 72;

#[allow(clippy::unwrap_used, reason = "the patterns are constants")]
fn pattern(source: &str) -> Regex {
    Regex::new(source).unwrap()
}

/// Node's `stripVTControlCharacters`.
static TERMINAL_CODES: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"(?:\x1B\][\s\S]*?(?:\x07|\x1B\\|\x{9C}))",
        r"|[\x1B\x{9B}][\[\]()#;?]*(?:[0-9]{1,4}(?:[;:][0-9]{0,4})*)?[0-9A-PR-TZcf-nq-uy=><~]",
    ))
});

static LEADING_BLANK_LINES: LazyLock<Regex> = LazyLock::new(|| pattern(r"^(?:[ \t]*\n)+"));
static MARK: LazyLock<Regex> = LazyLock::new(|| pattern(r"^\p{M}"));

/// A commit message as someone typed it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Message {
    pub subject: String,
    pub body: String,
}

/// `parseCustomCommitMessage`.
pub(crate) fn typed_message(raw: &str) -> Option<Message> {
    let normalized = raw.replace("\r\n", "\n");
    let normalized = js::trim(&normalized);
    let (first, rest) = normalized.split_once('\n').unwrap_or((normalized, ""));
    let subject = js::trim(first);
    if subject.is_empty() {
        return None;
    }
    let body = LEADING_BLANK_LINES.replace(rest, "");
    Some(Message {
        subject: subject.to_owned(),
        body: js::trim_end(&body).to_owned(),
    })
}

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The longest run of whole characters as a person reads them that fits in
/// `limit` UTF-16 units (`graphemePrefix`).
fn grapheme_prefix(text: &str, limit: usize) -> &str {
    if units(text) <= limit {
        return text;
    }
    let mut ends = Vec::new();
    let mut used = 0;
    for (start, cluster) in text.grapheme_indices(true) {
        used += units(cluster);
        if used > limit {
            break;
        }
        ends.push(start + cluster.len());
    }
    let mut end = ends.pop().unwrap_or(0);
    // A vowel sign can be a cluster of its own, and belongs with what is before.
    while end > 0 && MARK.is_match(&text[end..]) {
        end = ends.pop().unwrap_or(0);
    }
    &text[..end]
}

/// A line of git or a hook as the progress shows it (`sanitizeProgressText`).
pub(crate) fn progress_line(line: &str) -> Option<String> {
    let plain = TERMINAL_CODES.replace_all(line, "");
    let plain = js::trim(&plain);
    if plain.is_empty() {
        return None;
    }
    if units(plain) <= PROGRESS_UNITS {
        return Some(plain.to_owned());
    }
    Some(js::trim_end(grapheme_prefix(plain, PROGRESS_UNITS)).to_owned())
}

/// `truncateText`; `None` for nothing to say.
pub(crate) fn description(text: &str) -> Option<String> {
    if text.is_empty() {
        return None;
    }
    if units(text) <= DESCRIPTION_UNITS {
        return Some(text.to_owned());
    }
    let start = grapheme_prefix(text, DESCRIPTION_UNITS - 3);
    Some(format!("{}...", js::trim_end(start)))
}

#[cfg(test)]
mod tests {
    use super::{Message, description, grapheme_prefix, progress_line, typed_message};

    #[test]
    fn typed() {
        let message = typed_message("  Subject  \r\n\r\n \t\r\n    code\r\nmore  \r\n");
        let expected = Message {
            subject: "Subject".to_owned(),
            body: "    code\nmore".to_owned(),
        };
        assert_eq!(message, Some(expected));
        assert_eq!(typed_message(" \n "), None);
    }

    #[test]
    fn lines() {
        let coloured = "\u{1b}[31mred\u{1b}[0m \u{1b}]8;;x\u{7}link";
        assert_eq!(progress_line(coloured).as_deref(), Some("red link"));
        assert_eq!(progress_line("\u{1b}[2K  "), None);
    }

    #[test]
    fn cuts_at_whole_characters() {
        assert_eq!(grapheme_prefix("ab👨‍👩‍👧", 5), "ab");
        assert_eq!(grapheme_prefix("e\u{301}x", 1), "");
        let long = "a".repeat(80);
        assert_eq!(description(&long), Some(format!("{}...", "a".repeat(69))));
    }
}
