//! The words a public report may be made of. A name can be any word, so what is
//! private cannot be listed; what is plain can. Every other word is doubtful.

use std::collections::HashSet;
use std::sync::LazyLock;

type Words = LazyLock<HashSet<&'static str>>;

fn lines(file: &'static str) -> HashSet<&'static str> {
    file.lines().filter(|line| !line.is_empty()).collect()
}

/// Plain English and what talia calls its parts, see `data/words.py`. Left out
/// on purpose: words that announce a secret, and those often used as a name.
static WORDS: Words = LazyLock::new(|| lines(include_str!("../data/words.txt")));
/// The names of the tools agents are offered (`talia-mcp` compares them), as
/// they are stored and as an agent here knows them.
static TOOLS: Words = LazyLock::new(|| {
    let mut names = lines(include_str!("../data/tools.txt"));
    names.extend(talia_agent_names::tools().map(|(_, shown)| shown));
    names
});
/// The names of `talia`'s commands (`talia-cli` compares them).
static COMMANDS: Words = LazyLock::new(|| lines(include_str!("../data/commands.txt")));

/// Words written with a capital in the middle of a sentence. The others start
/// one, or are doubtful: a name is written so.
const CAPITAL: &[&str] = &[
    "I",
    "OK",
    "ID",
    "UI",
    "API",
    "URL",
    "HTTP",
    "HTTPS",
    "HTML",
    "CSS",
    "JSON",
    "PDF",
    "SSH",
    "CPU",
    "MCP",
    "RAM",
    "GitHub",
    "Git",
    "Claude",
    "Codex",
    "Cursor",
    "OpenCode",
    "Antigravity",
    "Opus",
    "Sonnet",
    "Haiku",
    "Chrome",
    "Safari",
    "Firefox",
    "Linux",
    "Windows",
    "Mac",
    "macOS",
    "iOS",
    "iPhone",
    "iPad",
    "Android",
    "Markdown",
    "Enter",
    "Escape",
    "Esc",
    "Tab",
    "Space",
    "Shift",
    "Ctrl",
    "Control",
    "Alt",
    "Option",
    "Command",
    "Cmd",
    "Backspace",
    "Approve",
    "Allow",
    "Always",
    "Deny",
    "Stop",
    "Send",
    "Settings",
    "Diff",
    "Files",
    "Terminal",
    "Browser",
    "Preview",
    "Next",
    "Back",
    "Cancel",
    "Save",
    "Delete",
    "Archive",
    "Open",
    "Close",
    "Undo",
    "Retry",
    "Reload",
    "Copy",
    "Paste",
    "New",
];
/// Plain words that are first names too. With a capital they are doubtful at the
/// start of a sentence as well.
const FIRST_NAMES: &[&str] = &[
    "Art", "Bill", "Chase", "Chip", "Dawn", "Dean", "Drew", "Faith", "Frank", "Grace", "Grant",
    "Hope", "Jack", "Joy", "Mark", "Max", "May", "Miles", "Nick", "Pat", "Ray", "Rich", "Rob",
    "Robin", "Rose", "Sandy", "Sky", "Sue", "Summer", "Will",
];
/// What an apostrophe may be followed by.
const ENDINGS: &[&str] = &["s", "t", "re", "ll", "ve", "d", "m"];
/// More digits than these say who or where: a phone, a customer, a port.
const DIGITS: usize = 4;
const UNITS: &[&str] = &["", "%", "ms", "s", "px", "x", "KB", "MB", "GB"];

/// Whether a small word is one of plain English or talia's own.
pub fn is_plain(word: &str) -> bool {
    WORDS.contains(word)
}

/// Whether this names one of talia's tools or commands, with or without `talia`
/// before it.
pub fn is_subject(subject: &str) -> bool {
    let mut words = subject.split(' ').peekable();
    words.next_if_eq(&"talia");
    TOOLS.contains(subject) || (words.peek().is_some() && words.all(|word| COMMANDS.contains(word)))
}

/// The words of `text` that may be private, as it writes them.
pub(crate) fn doubtful(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    // Numbers in a row are a phone, a card or an address, also with a dash or
    // a new line between them.
    let mut after_number = false;
    for line in text.split('\n') {
        let mut starts = true;
        let mut words = line.split(' ').filter(|it| !it.is_empty()).peekable();
        if words.peek().is_some_and(|it| is_step(it)) {
            after_number = false;
        }
        for written in words {
            let word = written.trim_start_matches('(');
            let word = word.trim_end_matches([')', '.', ',', ':', ';', '!', '?']);
            let number = is_number(word);
            let between = word.is_empty() || matches!(word, "-" | "x");
            let fine = match number {
                true => !after_number,
                false if after_number && UNITS.contains(&word) => true,
                false => matches!(word, "" | "-") || is_known(word, starts),
            };
            if !fine {
                found.push(written.to_owned());
            }
            after_number = number || (after_number && between);
            starts = written
                .trim_end_matches(')')
                .ends_with(['.', ':', '!', '?']);
        }
    }
    found
}

/// `3.` at the beginning of a line, as steps are counted.
fn is_step(word: &str) -> bool {
    let number = word.strip_suffix('.').unwrap_or_default();
    (1..=2).contains(&number.len()) && number.bytes().all(|it| it.is_ascii_digit())
}

/// `3`, `2.5`, `40%`, `300ms` or a time of day.
fn is_number(word: &str) -> bool {
    let digits = |part: &str, most: usize| {
        (1..=most).contains(&part.len()) && part.bytes().all(|it| it.is_ascii_digit())
    };
    if word.contains(':') {
        return word.split(':').count() <= 3 && word.split(':').all(|part| digits(part, 2));
    }
    let end = word
        .rfind(|c: char| c.is_ascii_digit())
        .map_or(0, |at| at + 1);
    let (number, unit) = word.split_at(end);
    let (whole, part) = number.split_once('.').unwrap_or((number, "0"));
    UNITS.contains(&unit) && digits(whole, DIGITS) && digits(part, 2)
}

/// A word, or a few with hyphens between them.
fn is_known(word: &str, starts: bool) -> bool {
    if TOOLS.contains(word) {
        return true;
    }
    let mut parts = word.split('-');
    word.split('-').count() <= 3
        && parts.next().is_some_and(|part| is_word(part, starts))
        && parts.all(|part| is_word(part, false))
}

fn is_word(word: &str, starts: bool) -> bool {
    let (word, ending) = word.split_once('\'').unwrap_or((word, "s"));
    if !ENDINGS.contains(&ending) {
        return false;
    }
    // `don't` and its like: what is left of them is no word.
    let word = match (ending, word) {
        ("t", "Can" | "can") => "can",
        ("t", other) => match other.strip_suffix('n') {
            Some("wo" | "Wo") => "will",
            Some(verb) => verb,
            None => return false,
        },
        (_, other) => other,
    };
    if CAPITAL.contains(&word) || is_plain(word) {
        return true;
    }
    if FIRST_NAMES.contains(&word) {
        return false;
    }
    let mut letters = word.chars();
    let capital = letters
        .next()
        .is_some_and(|first| first.is_ascii_uppercase());
    capital && starts && is_plain(&word.to_ascii_lowercase()) && !letters.any(char::is_uppercase)
}
