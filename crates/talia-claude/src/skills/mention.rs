//! `$name` in a message.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use talia_prims::js::{is_js_whitespace, trim, trim_end};

use super::Skills;

#[allow(clippy::expect_used)]
fn regex(source: &str) -> Regex {
    Regex::new(source).expect("a valid pattern")
}

/// `SCRIPT_PUNCTUATION`: the marks of scripts that write no space around them.
static SCRIPT_MARK: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"^[\p{P}\p{S}&&[\x{3000}-\x{303F}\x{FF00}-\x{FFEF}\x{060C}\x{061B}\x{061F}\x{06D4}]]$")
});
static CURRENCY: LazyLock<Regex> = LazyLock::new(|| regex(r"^\p{Sc}$"));
/// `$20k` and `$50-100k` are money.
static AMOUNT: LazyLock<Regex> = LazyLock::new(|| {
    let amount = "[0-9][0-9_]*(?:[kK]|[mMbBtT]n?|[eE][0-9]+)?";
    regex(&format!("^{amount}(?:-{amount})?$"))
});

fn is(pattern: &Regex, character: char) -> bool {
    pattern.is_match(character.encode_utf8(&mut [0; 4]))
}

fn separates(character: char) -> bool {
    is_js_whitespace(character) || is(&SCRIPT_MARK, character)
}

fn in_word(character: char) -> bool {
    character.is_ascii_alphanumeric() || matches!(character, '_' | '-')
}

/// The length of the first `run` characters for which `wanted` holds.
fn run(text: &str, wanted: impl Fn(char) -> bool) -> usize {
    text.find(|character| !wanted(character))
        .unwrap_or(text.len())
}

/// The name at the start of `rest`, the text after a currency sign.
fn name(rest: &str) -> Option<&str> {
    let word = &rest[..run(rest, in_word)];
    let after = &rest[word.len()..];
    let goes_on = |after: &str| {
        after
            .strip_prefix(':')
            .is_some_and(|part| part.starts_with(in_word))
    };
    if AMOUNT.is_match(word) && !goes_on(after) {
        return None;
    }
    let whole = &rest[..run(rest, |c| in_word(c) || c == ':')];
    if !rest.starts_with(|c: char| c.is_ascii_alphanumeric())
        || !whole.contains(|c: char| c.is_ascii_alphabetic())
    {
        return None;
    }
    let mut end = word.len();
    while goes_on(&rest[end..]) {
        end += 1;
        end += run(&rest[end..], in_word);
    }
    let after = &rest[end..];
    let after = &after[run(after, |c| "*~.,;:!?…)]}\"'’”»".contains(c))..];
    after
        .chars()
        .next()
        .is_none_or(separates)
        .then(|| &rest[..end])
}

struct Mention<'a> {
    name: &'a str,
    /// Of the currency sign.
    start: usize,
    end: usize,
}

/// The matches of `SKILL_MENTION_PATTERN`.
fn mentions(text: &str) -> impl Iterator<Item = Mention<'_>> {
    let mut from = 0;
    std::iter::from_fn(move || {
        let candidates = text[from..].char_indices().map(|(at, c)| (from + at, c));
        // At the start of the text nothing has to stand before the sign.
        let first = (from == 0).then_some(0);
        let starts = first.into_iter().chain(
            candidates
                .filter(|(_, c)| separates(*c))
                .map(|(at, c)| at + c.len_utf8()),
        );
        for at in starts {
            let start = at + run(&text[at..], |c| matches!(c, '*' | '~'));
            let Some(sign) = text[start..].chars().next().filter(|c| is(&CURRENCY, *c)) else {
                continue;
            };
            let after = start + sign.len_utf8();
            if let Some(name) = name(&text[after..]) {
                from = after + name.len();
                return Some(Mention {
                    name,
                    start,
                    end: from,
                });
            }
        }
        from = text.len();
        None
    })
}

/// `hasClaudeSkillMention`: something that looks like one, installed or not.
pub fn has_mention(text: &str) -> bool {
    mentions(text).next().is_some()
}

/// The names `text` mentions, each once, in the order they come.
pub fn mentioned(text: &str) -> Vec<&str> {
    let mut seen = HashSet::new();
    let names = mentions(text).map(|mention| mention.name);
    names.filter(|name| seen.insert(*name)).collect()
}

/// `codexSkillMentionText`: any sign before a skill's name becomes a dollar,
/// the only one Codex knows.
pub fn with_dollar_signs(text: &str) -> String {
    let (mut out, mut cursor) = (String::new(), 0);
    for mention in mentions(text) {
        out += &text[cursor..mention.start];
        out += "$";
        out += mention.name;
        cursor = mention.end;
    }
    out + &text[cursor..]
}

/// `rewriteDevinSkillMentions`: the sign before the name of a known skill
/// becomes a slash.
pub fn with_slashes(text: &str, known: impl Fn(&str) -> bool) -> String {
    let (mut out, mut cursor) = (String::new(), 0);
    for mention in mentions(text).filter(|mention| known(mention.name)) {
        out += &text[cursor..mention.start];
        out += "/";
        out += mention.name;
        cursor = mention.end;
    }
    out + &text[cursor..]
}

/// Whether a message can name a skill of this name.
pub(super) fn can_be_named(name: &str) -> bool {
    mentions(&format!("${name}"))
        .next()
        .is_some_and(|mention| mention.name == name)
}

/// `ClaudeSkillDispatch`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dispatch {
    /// The whole prompt with `/name` for each skill, unless one opens it.
    pub leading: Option<String>,
    /// `/name` and the text after it, for the last block of the message.
    pub command: String,
}

/// `planClaudeSkillDispatch`. Claude expands one skill of a message, and only
/// when `/name` starts its last block. Mentions before `from`, a byte offset,
/// are history. `None` when the message names no skill.
pub fn plan(prompt: &str, skills: &Skills, from: usize) -> Option<Dispatch> {
    let named: Vec<_> = mentions(prompt)
        .filter(|mention| mention.start >= from)
        .filter_map(|mention| Some((skills.get(mention.name)?, mention)))
        .collect();
    let (_, last) = named.last()?;
    // Claude's own tool refuses skills that only a person may start, so those
    // before the last one come with their file.
    let mut explained = HashSet::from([last.name]);
    let mut whole = String::new();
    let mut cursor = 0;
    for (skill, mention) in &named {
        whole += &prompt[cursor..mention.start];
        whole += "/";
        whole += mention.name;
        if skill.user_invocation_only && explained.insert(mention.name) {
            whole += &format!(
                " [The user invoked this skill. Follow the instructions at: {}]",
                skill.path
            );
        }
        cursor = mention.end;
    }
    whole += &prompt[cursor..];

    let after = &prompt[last.end..];
    // Claude ends the name of a command at a space.
    let space = if after.is_empty() || after.starts_with(is_js_whitespace) {
        ""
    } else {
        " "
    };
    let opens = trim(&prompt[..last.start]).is_empty();
    Some(Dispatch {
        leading: (!opens).then(|| trim_end(&whole).to_owned()),
        command: trim_end(&format!("/{}{space}{after}", last.name)).to_owned(),
    })
}
