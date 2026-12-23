//! Broadcast mode (`useBroadcastMode.ts`): which bytes of a text are not shown on screen.
//!
//! The patterns are the web app's, written for another engine: there `\w`, `\d` and `\b` are ASCII,
//! the `i` flag folds ASCII letters only and `\s` is every space of Unicode that JavaScript counts.
//! `tests/upstream/broadcast.mjs` records what the web app's own patterns find.

use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;
use std::sync::LazyLock;

use regex::Regex;

/// What `\s` is in JavaScript.
const SPACE: &str = r"[\t\n\x0B\x0C\r \x{a0}\x{1680}\x{2000}-\x{200a}\x{2028}\x{2029}\x{202f}\x{205f}\x{3000}\x{feff}]";

/// Mail addresses, IPv4 and IPv6 addresses, keys and tokens, amounts of money; in that order,
/// which decides what matches where two could. `{s}` stands for a space.
const PATTERNS: [&str; 6] = [
    r"[0-9A-Za-z_.+%-]{1,64}@[0-9A-Za-z_.-]+\.[A-Za-z]{2,}",
    r"(?-u:\b)(?:[0-9]{1,3}\.){3}[0-9]{1,3}(?-u:\b)",
    r"(?:[0-9A-Fa-f]{0,4}:){3,7}[0-9A-Fa-f]{0,4}|[0-9A-Fa-f]{0,4}::[0-9A-Fa-f]{1,4}(?-u:\b)",
    r"(?-u:\b)(?i-u:sk[-_]|gh[pousr]_|github_pat_|glpat-|xox[baprs]-|AIza|AKIA|npm_|hf_)[0-9A-Za-z_-]{8,}",
    r#"(?-u:\b)(?:(?i-u:bearer){s}+|[0-9A-Za-z_-]{0,64}(?i-u:api[_-]?key|token|password|secret)(?-u:\b)["']?{s}*[:=]{s}*["']?)[0-9A-Za-z_.+/%=~-]{6,}"#,
    r"(?:(?i-u:US)\$|[$€£]){s}?[0-9][0-9,.\x{a0}\x{202f}]*|(?-u:\b)[0-9][0-9,.\x{a0}\x{202f}]{0,32}{s}?(?:(?i-u:US)\$|\$(?i-u:US)(?-u:\b)|[$€£]|(?i-u:USD)(?-u:\b))",
];

static SENSITIVE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    let joined = PATTERNS.join("|").replace("{s}", SPACE);
    Regex::new(&joined).ok()
});

/// The bytes of `text` that are masked, in order.
#[must_use]
pub fn find(text: &str) -> Vec<Range<usize>> {
    match SENSITIVE.as_ref() {
        Some(pattern) => pattern.find_iter(text).map(|found| found.range()).collect(),
        // It is one of the program's own words: should it ever not be read, all is hidden.
        None => std::iter::once(0..text.len()).collect(),
    }
}

/// How many bytes of text are remembered before the older half is let go.
const REMEMBERED: usize = 4 << 20;

/// What was found in the texts drawn lately, so that a frame reads no text twice.
#[derive(Default)]
pub struct Found {
    new: HashMap<Box<str>, Rc<[Range<usize>]>>,
    old: HashMap<Box<str>, Rc<[Range<usize>]>>,
    bytes: usize,
}

impl Found {
    /// [`find`], kept with the text.
    pub fn of(&mut self, text: &str) -> Rc<[Range<usize>]> {
        if let Some(found) = self.new.get(text) {
            return found.clone();
        }
        let found = { self.old.remove(text) }.unwrap_or_else(|| find(text).into());
        if self.bytes > REMEMBERED {
            self.old = std::mem::take(&mut self.new);
            self.bytes = 0;
        }
        self.bytes += text.len() + 64;
        self.new.insert(text.into(), found.clone());
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_patterns_are_read() {
        assert!(SENSITIVE.is_some());
    }

    #[test]
    fn what_was_found_stays_with_the_text() {
        let mut found = Found::default();
        let first = found.of("write to name@example.com");
        assert_eq!(&*first, std::slice::from_ref(&(9..25)));
        assert!(Rc::ptr_eq(&first, &found.of("write to name@example.com")));
    }
}
