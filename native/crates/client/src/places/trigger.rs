//! What the word before the caret asks the message field to suggest, as `composerTrigger.ts` of
//! the web app decides it. Offsets are bytes.

use std::sync::LazyLock;

use regex::Regex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// `@`: files and folders.
    Path,
    /// `#`: pull requests and threads.
    Pull,
    /// `/`: commands.
    Slash,
    /// `$`: skills.
    Skill,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Trigger {
    pub kind: Kind,
    pub query: String,
    /// Of the word that is replaced.
    pub start: usize,
    pub end: usize,
}

/// Full-width and Arabic punctuation, after which a new mention may start without a space.
pub(crate) fn is_script_punctuation(c: char) -> bool {
    let wide = matches!(c, '\u{3000}'..='\u{303f}' | '\u{ff00}'..='\u{ffef}');
    let arabic = matches!(c, '\u{060c}' | '\u{061b}' | '\u{061f}' | '\u{06d4}');
    (wide || arabic) && !c.is_alphanumeric() && !c.is_whitespace() && !is_currency(c)
        || matches!(c, '＄' | '￠' | '￡' | '￥' | '￦')
}

/// The Unicode currency symbols.
pub(crate) fn is_currency(c: char) -> bool {
    matches!(
        c,
        '$' | '¢'..='¥'
            | '\u{058f}'
            | '\u{060b}'
            | '\u{07fe}'
            | '\u{07ff}'
            | '\u{09f2}'
            | '\u{09f3}'
            | '\u{09fb}'
            | '\u{0af1}'
            | '\u{0bf9}'
            | '\u{0e3f}'
            | '\u{17db}'
            | '\u{20a0}'..='\u{20c0}'
            | '\u{a838}'
            | '\u{fdfc}'
            | '\u{fe69}'
            | '\u{ff04}'
            | '\u{ffe0}'
            | '\u{ffe1}'
            | '\u{ffe5}'
            | '\u{ffe6}'
    )
}

fn is_space(c: char) -> bool {
    c.is_whitespace() || c == '\u{feff}'
}

/// What may stand behind `#`.
static WORD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[\p{L}\p{N}][\p{L}\p{M}\p{N}_-]*$").expect("a fixed pattern"));
static OPENING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\p{Ps}$").expect("a fixed pattern"));

/// Where the `#` of a reference is in the word, and what was typed behind it: at the word's
/// start, or behind an opening bracket or such punctuation. A mention or an amount is none.
fn reference(token: &str) -> Option<(usize, &str)> {
    if token.starts_with(|c: char| c == '@' || is_currency(c)) {
        return None;
    }
    let at = token.rfind('#')?;
    let (before, query) = (&token[..at], &token[at + 1..]);
    let opens = before
        .chars()
        .next_back()
        .is_none_or(|c| is_script_punctuation(c) || OPENING.is_match(before));
    (opens && (query.is_empty() || WORD.is_match(query))).then_some((at, query))
}

/// The trigger at the caret.
#[must_use]
pub fn detect(text: &str, cursor: usize) -> Option<Trigger> {
    let mut cursor = cursor.min(text.len());
    while !text.is_char_boundary(cursor) {
        cursor -= 1;
    }
    let start = text[..cursor]
        .char_indices()
        .rev()
        .find(|(_, c)| is_space(*c))
        .map_or(0, |(at, c)| at + c.len_utf8());
    let token = &text[start..cursor];
    let found = |kind, query: &str, from: usize| Trigger {
        kind,
        query: query.to_owned(),
        start: start + from,
        end: cursor,
    };
    if let Some(rest) = token.strip_prefix('/') {
        // A second slash makes the whole word a path, even with the caret before it.
        let word = text[start + 1..].split(is_space).next().unwrap_or_default();
        return (!word.contains(['/', '\\'])).then(|| found(Kind::Slash, rest, 0));
    }
    if let Some((at, query)) = reference(token) {
        return Some(found(Kind::Pull, query, at));
    }
    // Where a mention may start: the word's start, or behind such punctuation.
    let mut behind = true;
    let mut skill = None;
    let mut path = None;
    for (at, c) in token.char_indices() {
        let rest = &token[at + c.len_utf8()..];
        if behind && skill.is_none() && is_currency(c) && !rest.contains(is_script_punctuation) {
            skill = Some((at, rest));
        }
        if behind && path.is_none() && c == '@' && !has_mention_after_punctuation(rest) {
            path = Some((at, rest));
        }
        behind = is_script_punctuation(c);
    }
    // `:name` expands a skill's file into the message, which this app cannot read yet.
    if let Some((at, query)) = skill {
        return (!is_amount(query)).then(|| found(Kind::Skill, query, at));
    }
    let (at, query) = path?;
    (!is_line_reference(query)).then(|| found(Kind::Path, query, at))
}

fn has_mention_after_punctuation(rest: &str) -> bool {
    let mut behind = false;
    rest.chars().any(|c| {
        let found = behind && c == '@';
        behind = is_script_punctuation(c);
        found
    })
}

/// Sending trims the message, so a trigger after only spaces still starts it.
#[must_use]
pub fn at_prompt_start(text: &str, trigger: &Trigger) -> bool {
    { text.get(..trigger.start) }
        .unwrap_or_default()
        .chars()
        .all(is_space)
}

/// Puts `replacement` where the trigger is. A replacement that ends in a space takes one that
/// follows. Returns the text and where the caret goes.
#[must_use]
pub fn replace(text: &str, trigger: &Trigger, replacement: &str) -> (String, usize) {
    let start = trigger.start.min(text.len());
    let mut end = trigger.end.clamp(start, text.len());
    if replacement.ends_with(' ') && text[end..].starts_with(' ') {
        end += 1;
    }
    let next = format!("{}{replacement}{}", &text[..start], &text[end..]);
    (next, start + replacement.len())
}

struct Scan<'a>(&'a str);

impl Scan<'_> {
    fn eat(&mut self, accept: impl Fn(char) -> bool) -> bool {
        match self.0.chars().next() {
            Some(c) if accept(c) => {
                self.0 = &self.0[c.len_utf8()..];
                true
            }
            _ => false,
        }
    }

    fn many(&mut self, accept: impl Fn(char) -> bool + Copy) -> bool {
        let mut some = false;
        while self.eat(accept) {
            some = true;
        }
        some
    }

    /// `[0-9][0-9,._]*` with what news writes behind it.
    fn amount(&mut self) -> bool {
        if !self.eat(|c| c.is_ascii_digit()) {
            return false;
        }
        self.many(|c| c.is_ascii_digit() || matches!(c, ',' | '.' | '_'));
        if self.eat(|c| matches!(c, 'm' | 'M' | 'b' | 'B' | 't' | 'T')) {
            self.eat(|c| c == 'n');
        } else if !self.eat(|c| matches!(c, 'k' | 'K')) {
            let before = self.0;
            if !(self.eat(|c| matches!(c, 'e' | 'E')) && self.many(|c| c.is_ascii_digit())) {
                self.0 = before;
            }
        }
        true
    }
}

/// `$5`, `$10k` and `$20/month` are money, not skills.
fn is_amount(query: &str) -> bool {
    let mut scan = Scan(query);
    scan.eat(|c| c == '.');
    if !scan.amount() {
        return false;
    }
    if scan.eat(|c| matches!(c, '-' | '–')) {
        scan.eat(is_currency);
        scan.amount();
    }
    if scan.eat(|c| c == '+') {
        scan.many(|c| c.is_ascii_alphabetic());
    } else {
        scan.eat(|c| c == '%');
    }
    while scan.eat(|c| c == '/') {
        if scan.many(|c| c.is_ascii_digit()) && scan.eat(|c| c == '.') {
            scan.many(|c| c.is_ascii_digit());
        }
        scan.many(|c| c.is_ascii_alphabetic());
    }
    // Closing brackets and quotes, as prose puts them after an amount.
    scan.many(|c| ".,;:!?*~\"'«“‘‹’”»›…)]}）］｝」』】〉》".contains(c));
    scan.0.is_empty()
}

/// `@table.tsx:266-271` already names lines, so there is no file to search for.
fn is_line_reference(query: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '/' | '\\');
    query.match_indices(':').any(|(at, _)| {
        if !query[..at].chars().next_back().is_some_and(|c| c != ':') {
            return false;
        }
        let mut scan = Scan(&query[at + 1..]);
        if !scan.many(|c| c.is_ascii_digit()) {
            return false;
        }
        // `-\d+` is optional, and `-` alone is what may follow anyway.
        let before = scan.0;
        if !(scan.eat(|c| c == '-') && scan.many(|c| c.is_ascii_digit())) {
            scan.0 = before;
        }
        !scan.0.contains(word)
    })
}
