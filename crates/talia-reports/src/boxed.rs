//! An issue that a person reads and changes in the app's report box before it
//! is filed. Nothing is held back for being doubtful: a person looks at it, so
//! what may be private is named for them. What surely is keeps it from being
//! filed until it is changed.

use std::sync::LazyLock;

use regress::Regex;

use crate::{Issue, clean, names, scrub, vocabulary};

/// What the id of a thread begins with that writes such an issue. Its agent is
/// offered none of this server's tools, and its title is no private name.
pub const REPORT_THREAD: &str = "report-box:";

/// The headings, kinds and places of the form (`autofix/form.py`), which the
/// agent that repairs issues reads, and the most letters of a field.
const HEADINGS: [&str; 6] = [
    "Kind",
    "Where",
    "Version",
    "What happens",
    "How to see it",
    "Anything else",
];
const KINDS: &[&str] = &["Something is wrong", "Something small is missing"];
const PLACES: &[&str] = &[
    "Mac app",
    "Linux app",
    "Server",
    "Web app",
    "Command line",
    "Something else",
];
const MOST: [usize; 3] = [3000, 3000, 2000];
const WHOLE: usize = 12_000;
const TITLE: usize = 100;
/// Names of a few words are looked for in as many.
const WINDOW: usize = 4;

/// `@name` tells somebody on GitHub of the issue.
static MENTION: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?<![\w@.])@[A-Za-z0-9][\w\/-]*").ok());
/// Comments and tags, which nobody who reads the issue sees.
static UNSEEN: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"<!--[\s\S]*?(?:-->|$)|<[^>\n]*>").ok());

/// `0.1.0` in a version is no address; four numbers are one.
static NUMBERS: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?<![\d.])\d+\.\d+\.\d+(?!\.?\d)").ok());
/// The title of the project that has the threads without one, which this
/// server gives it. As a name it would hold back whoever writes these words.
const NO_PROJECT: &str = "no project";

/// Characters that no reader sees and an agent does: `HIDDEN` of
/// `autofix/form.py`.
pub fn is_unseen(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{34f}'
            | '\u{61c}'
            | '\u{115f}'..='\u{1160}'
            | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180e}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{3164}'
            | '\u{fe00}'..='\u{fe0f}'
            | '\u{feff}'
            | '\u{ffa0}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{e0000}'..='\u{e0fff}'
    )
}

fn is_shown(c: char) -> bool {
    !is_unseen(c) && (!c.is_control() || matches!(c, '\n' | '\t'))
}

/// What there is to say of an issue before it is filed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Checked {
    /// As the text has it. The issue is not filed with one of these.
    pub private: Vec<String>,
    /// Words that may be a name. A person decides.
    pub doubtful: Vec<String>,
    /// Why it is not the form.
    pub problem: Option<String>,
}

impl Checked {
    /// Why it may not be filed.
    pub fn stops(&self) -> Option<String> {
        if !self.private.is_empty() {
            return Some("Something in it is private. Change what is marked first.".to_owned());
        }
        self.problem.clone()
    }
}

/// Looks at the exact text that would be filed. `private` are the names known
/// now.
pub fn check(issue: &Issue, private: &[String]) -> Checked {
    let mut checked = Checked::default();
    // What cannot be seen must not part a name or a key in two.
    let shown = |text: &str| -> String { text.chars().filter(|c| is_shown(*c)).collect() };
    let (title, body) = (shown(&issue.title), shown(&issue.body));
    let title = title.trim();
    let private = { private.iter() }.filter(|it| !it.trim().eq_ignore_ascii_case(NO_PROJECT));
    let private = names::that_may_be_in(&format!("{title}\n{body}"), private);
    let private = private.as_slice();
    let mut texts = vec![title];
    match fields(&body) {
        Ok((version, found)) => {
            let bare = { NUMBERS.as_ref() }.map(|numbers| numbers.replace_all(version, ""));
            checked
                .private
                .extend(private_in(bare.as_deref().unwrap_or(version), private));
            texts.extend(found);
        }
        Err(problem) => {
            checked.problem = Some(problem);
            // What is wrong with the headings hides nothing.
            texts.push(&body);
        }
    }
    if title.is_empty() || title.contains('\n') {
        checked.problem = Some("The title is empty.".to_owned());
    } else if title.chars().count() > TITLE {
        checked.problem = Some(format!("The title is longer than {TITLE} letters."));
    }
    let mut written = issue.title.chars().chain(issue.body.chars());
    if !written.all(is_shown) {
        checked.problem = Some("There are characters in it that nobody can see.".to_owned());
    }
    for text in texts {
        checked.private.extend(private_in(text, private));
        checked.doubtful.extend(vocabulary::doubtful(text));
    }
    let Checked {
        private, doubtful, ..
    } = &mut checked;
    for list in [&mut *private, &mut *doubtful] {
        let mut seen = std::collections::HashSet::new();
        list.retain(|one| seen.insert(one.clone()));
    }
    doubtful.retain(|word| !private.iter().any(|one| one.contains(word.as_str())));
    checked
}

/// The version, and what a person wrote; or why the form's reader takes nothing
/// of it.
fn fields(body: &str) -> Result<(&str, Vec<&str>), String> {
    if body.chars().count() > WHOLE {
        return Err("The text is too long.".to_owned());
    }
    let mut found = Vec::new();
    let mut rest = body.trim();
    for (at, heading) in HEADINGS.iter().enumerate() {
        let missing = |heading: &str| format!("The heading \u{201c}{heading}\u{201d} is missing.");
        let start = format!("### {heading}\n");
        // The last field may be empty, and then its line has no end.
        let begins = rest.strip_prefix(&start).or_else(|| {
            let bare = start.trim_end();
            rest.strip_prefix(bare).filter(|rest| rest.is_empty())
        });
        rest = begins.ok_or_else(|| missing(heading))?;
        let value = match HEADINGS.get(at + 1) {
            None => rest,
            Some(next) => {
                let end = rest.find(&format!("\n### {next}\n"));
                let end = end.or_else(|| {
                    let bare = format!("\n### {next}");
                    rest.ends_with(&bare).then(|| rest.len() - bare.len())
                });
                let end = end.ok_or_else(|| missing(next))?;
                let value = &rest[..end];
                rest = &rest[end + 1..];
                value
            }
        };
        found.push(value.trim());
    }
    let not_listed = |heading: &str| format!("\u{201c}{heading}\u{201d} is none of the list.");
    if !KINDS.contains(&found[0]) {
        return Err(not_listed(HEADINGS[0]));
    }
    if !PLACES.contains(&found[1]) {
        return Err(not_listed(HEADINGS[1]));
    }
    let is_plain = |c: char| c.is_ascii_alphanumeric() || ".,+() _-".contains(c);
    if !(1..=100).contains(&found[2].len()) || !found[2].chars().all(is_plain) {
        return Err("The version is none.".to_owned());
    }
    for (at, most) in MOST.iter().enumerate() {
        let (heading, value) = (HEADINGS[at + 3], found[at + 3]);
        if value.chars().count() > *most {
            return Err(format!("\u{201c}{heading}\u{201d} is too long."));
        }
        let says = |text: &str| text.chars().any(char::is_alphanumeric);
        if at < 2 && !says(&seen(value)) {
            return Err(format!("\u{201c}{heading}\u{201d} is empty."));
        }
    }
    Ok((found[2], found.split_off(3)))
}

/// What a reader of the issue sees of it.
fn seen(text: &str) -> String {
    let none = scrub::REDACTED;
    let left = { UNSEEN.as_ref() }.map(|unseen| unseen.replace_all(text, ""));
    left.unwrap_or_default()
        .replace(none, "")
        .replace("_No response_", "")
}

/// The parts of `text` that [`clean`] takes out, as they are written there, the
/// names it knows in any other writing, and whom the text would call.
fn private_in(text: &str, private: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    // Line by line: what cannot be told apart is a line at most.
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        found.extend(taken_out(line, &clean(line, private)));
        found.extend(
            { MENTION.iter() }
                .flat_map(|it| it.find_iter(line).map(|one| line[one.range()].to_owned())),
        );
    }
    // A key may go over lines.
    let whole = clean(text, private);
    if found.is_empty() && whole.contains(scrub::REDACTED) {
        found.extend(taken_out(text, &whole));
    }
    let left = found
        .iter()
        .fold(text.to_owned(), |left, one| left.replace(one, " "));
    if names::one_is_in(&left, private) {
        found.push(narrowed(&left, private));
    }
    found
}

/// What stands in `text` where `cleaned` says that something was taken out.
fn taken_out(text: &str, cleaned: &str) -> Vec<String> {
    let mut kept = cleaned.split(scrub::REDACTED);
    let first = kept.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return vec![text.to_owned()];
    };
    let mut found = Vec::new();
    let mut kept = kept.peekable();
    while let Some(after) = kept.next() {
        let end = match (after, kept.peek()) {
            ("", None) => Some(rest.len()),
            (after, None) => rest.ends_with(after).then(|| rest.len() - after.len()),
            // Two in a row are one.
            ("", Some(_)) => continue,
            (after, Some(_)) => rest.find(after),
        };
        // It was written otherwise before it was cleaned: the whole goes.
        let Some(end) = end else {
            return vec![text.to_owned()];
        };
        found.push(rest[..end].trim().to_owned());
        rest = &rest[end + after.len()..];
    }
    found.retain(|one| !one.is_empty());
    found
}

/// The fewest words of `text` that have one of the names.
fn narrowed(text: &str, private: &[String]) -> String {
    let words: Vec<&str> = text.split_whitespace().collect();
    let found = (1..=WINDOW).find_map(|size| {
        let mut windows = words.windows(size);
        windows.find(|some| names::one_is_in(&some.join(" "), private))
    });
    found.map_or_else(|| text.trim().to_owned(), |some| some.join(" "))
}
