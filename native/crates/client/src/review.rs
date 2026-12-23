//! A comment on lines of a diff: what it quotes and the record a message carries it in
//! (`reviewCommentContext.ts`, `diffExcerpt.ts`, `reviewCommentContextRecord`).
//! `tests/upstream/review.mjs` records the web app's answers.
//!
//! The record goes beside the words of the message, which point at it with a link that the field
//! shows as a chip.

use std::ops::Range;

use serde::{Deserialize, Serialize};

const LABEL_MAX: usize = 200;
const SECTION_MAX: usize = 255;
const SHORT_MAX: usize = 2_048;
const TEXT_MAX: usize = 16_000;
const DIFF_MAX: usize = 32_000;
const TRUNCATED: &str = "\n… truncated …";
/// `COMPOSER_CONTEXT_MAX_RECORDS`.
pub const RECORDS_MAX: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Context,
    Added,
    Removed,
}

impl Change {
    fn marker(self) -> char {
        match self {
            Self::Context => ' ',
            Self::Added => '+',
            Self::Removed => '-',
        }
    }
}

/// One hunk of a file's patch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Hunk {
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    /// Without their line breaks.
    pub lines: Vec<(Change, String)>,
}

/// A line of the old or of the new file, by its number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    Old(u32),
    New(u32),
}

/// A line of a patch as it is counted here (`DiffExcerptLine`).
struct Row<'a> {
    change: Change,
    old: Option<u32>,
    new: Option<u32>,
    /// Where it sits on each side, also the side it does not take a line of.
    at: (u32, u32),
    content: &'a str,
}

fn rows(hunks: &[Hunk]) -> Vec<Row<'_>> {
    let mut rows = Vec::new();
    for hunk in hunks {
        // A side with no lines names the line before the hunk.
        let mut old = hunk.old_start + u32::from(hunk.old_count == 0);
        let mut new = hunk.new_start + u32::from(hunk.new_count == 0);
        for (change, content) in &hunk.lines {
            let (has_old, has_new) = (*change != Change::Added, *change != Change::Removed);
            rows.push(Row {
                change: *change,
                old: has_old.then_some(old),
                new: has_new.then_some(new),
                at: (old, new),
                content,
            });
            old += u32::from(has_old);
            new += u32::from(has_new);
        }
    }
    rows
}

fn find(rows: &[Row<'_>], spot: Spot) -> Option<usize> {
    rows.iter().position(|row| match spot {
        Spot::Old(line) => row.old == Some(line),
        Spot::New(line) => row.new == Some(line),
    })
}

/// The lines a comment is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Excerpt {
    pub start_index: usize,
    pub end_index: usize,
    /// `+3`, `-2 to -4`, `7 to 9` or `4 lines`.
    pub range_label: String,
    pub diff: String,
    /// Where the lower end is now: the comment is shown under it.
    pub end: Spot,
}

fn point(row: &Row<'_>) -> Option<Spot> {
    match (row.change, row.old, row.new) {
        (Change::Removed, Some(old), _) => Some(Spot::Old(old)),
        (_, _, Some(new)) => Some(Spot::New(new)),
        (_, Some(old), None) => Some(Spot::Old(old)),
        _ => None,
    }
}

fn range_label(rows: &[Row<'_>]) -> String {
    let (Some(first), Some(last)) = (rows.first(), rows.last()) else {
        return "line".to_owned();
    };
    let number = |row: &Row<'_>| row.new.or(row.old);
    let (Some(from), Some(to)) = (number(first), number(last)) else {
        return "line".to_owned();
    };
    if from > to {
        return match rows.len() {
            1 => "line".to_owned(),
            count => format!("{count} lines"),
        };
    }
    let same = rows.iter().all(|row| row.change == first.change);
    let marker = match first.change.marker() {
        ' ' => String::new(),
        marker if same => marker.to_string(),
        _ => String::new(),
    };
    if from == to {
        format!("{marker}{from}")
    } else {
        format!("{marker}{from} to {marker}{to}")
    }
}

/// `formatDiffExcerpt`: the rows as a unified diff, each run of following lines under a header of
/// its own.
fn unified(rows: &[Row<'_>]) -> String {
    let mut runs: Vec<&[Row<'_>]> = Vec::new();
    let mut from = 0;
    for index in 1..=rows.len() {
        let follows = rows.get(index).is_some_and(|row| {
            let before = &rows[index - 1];
            row.at.0 == before.at.0 + u32::from(before.old.is_some())
                && row.at.1 == before.at.1 + u32::from(before.new.is_some())
        });
        if !follows {
            runs.push(&rows[from..index]);
            from = index;
        }
    }
    let mut out = Vec::new();
    for run in runs.into_iter().filter(|run| !run.is_empty()) {
        let range = |count: usize, position: u32| {
            // A side with no lines names the line before the change, as unified diffs do.
            let start = if count == 0 {
                position.saturating_sub(1)
            } else {
                position
            };
            format!("{start},{count}")
        };
        let olds = run.iter().filter(|row| row.old.is_some()).count();
        let news = run.iter().filter(|row| row.new.is_some()).count();
        let (old, new) = (range(olds, run[0].at.0), range(news, run[0].at.1));
        out.push(format!("@@ -{old} +{new} @@"));
        out.extend(
            run.iter()
                .map(|row| format!("{}{}", row.change.marker(), row.content)),
        );
    }
    out.join("\n")
}

fn between(rows: &[Row<'_>], start: usize, end: usize) -> Option<Excerpt> {
    let selected = rows.get(start..=end)?;
    Some(Excerpt {
        start_index: start,
        end_index: end,
        range_label: range_label(selected),
        diff: unified(selected),
        end: point(rows.get(end)?)?,
    })
}

/// What the lines from `from` to `to` are, either way round. None where the patch does not show
/// one of the two.
#[must_use]
pub fn excerpt(hunks: &[Hunk], from: Spot, to: Spot) -> Option<Excerpt> {
    let rows = rows(hunks);
    let (from, to) = (find(&rows, from)?, find(&rows, to)?);
    between(&rows, from.min(to), from.max(to))
}

/// Where the lines `diff` quotes are now, the copy nearest row `near` (`findDiffExcerpt`). None
/// when they are gone.
#[must_use]
pub fn relocate(hunks: &[Hunk], diff: &str, near: usize) -> Option<Excerpt> {
    let rows = rows(hunks);
    let quoted: Vec<&str> = { diff.split('\n') }
        .filter(|line| !line.starts_with("@@"))
        .collect();
    let matches_at = |index: usize| {
        quoted.iter().enumerate().all(|(offset, line)| {
            rows.get(index + offset).is_some_and(|row| {
                let mut letters = line.chars();
                letters.next() == Some(row.change.marker()) && letters.as_str() == row.content
            })
        })
    };
    let found = if quoted.is_empty() {
        None
    } else if matches_at(near) {
        Some(near)
    } else {
        (0..rows.len())
            .filter(|index| matches_at(*index))
            .min_by_key(|index| index.abs_diff(near))
    }?;
    between(&rows, found, found + quoted.len() - 1)
}

/// What JavaScript's `slice(0, max)` keeps, in UTF-16 units, without half a letter.
fn cut(text: &str, max: usize) -> &str {
    let mut units = 0;
    for (at, letter) in text.char_indices() {
        units += letter.len_utf16();
        if units > max {
            return &text[..at];
        }
    }
    text
}

/// `clampReviewCommentText`.
fn clamped(text: &str, max: usize) -> String {
    if text.encode_utf16().count() <= max {
        return text.to_owned();
    }
    let room = max.saturating_sub(TRUNCATED.encode_utf16().count());
    format!("{}{TRUNCATED}", cut(text, room))
}

/// `sanitizeComposerContextLabel`: one line, without what would end a Markdown link's words.
fn one_line(label: &str, otherwise: &str) -> String {
    let plain: String = label
        .chars()
        .map(|c| {
            if matches!(c, '[' | ']' | '\\') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let words: Vec<&str> = plain.split_whitespace().collect();
    let joined = words.join(" ");
    let kept = cut(&joined, LABEL_MAX).trim_end();
    if kept.is_empty() {
        otherwise.to_owned()
    } else {
        kept.to_owned()
    }
}

/// The chip's words: the file's name and its lines (`reviewCommentContextLabel`).
#[must_use]
pub fn label(path: &str, range_label: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    format!("{name} {}", lines_words(range_label))
}

/// `+3 to +9` reads `L3 to L9`, and `-4` reads `L4 (before)`.
fn lines_words(range: &str) -> String {
    let (before, rest) = match range.chars().next() {
        Some('-') => (true, &range[1..]),
        Some('+') => (false, &range[1..]),
        _ => (false, range),
    };
    let sign = &range[..range.len() - rest.len()];
    let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let (start, end) = match rest.split_once(" to ") {
        Some((start, end)) => (start, end.strip_prefix(sign).map(Some)),
        None => (rest, Some(None)),
    };
    let Some(end) = end.filter(|end| number(start) && end.is_none_or(number)) else {
        return range.to_owned();
    };
    let mut words = format!("L{start}");
    if let Some(end) = end {
        words = format!("{words} to L{end}");
    }
    if before {
        words.push_str(" (before)");
    }
    words
}

/// A link of a message's words to a record of its context.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub range: Range<usize>,
    /// As its chip says it.
    pub label: String,
}

const PREFIX: &str = "](t3-context://v1/";

/// `CONTEXT_KIND_PATTERN` and `CONTEXT_ID_PATTERN`.
fn names(kind: &str, id: &str) -> bool {
    let letters = |text: &str, ok: fn(u8) -> bool| text.bytes().all(ok);
    kind.starts_with(|c: char| c.is_ascii_lowercase())
        && kind.len() <= 40
        && letters(kind, |b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'
        })
        && (1..=128).contains(&id.len())
        && letters(id, |b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The links to context records in the words of a message (`collectComposerContextReferences`,
/// without its look for code fences).
#[must_use]
pub fn links(words: &str) -> Vec<Link> {
    let mut found = Vec::new();
    for (middle, _) in words.match_indices(PREFIX) {
        let before = &words[..middle];
        let Some(open) = before
            .rfind(['[', ']', '\n'])
            .filter(|at| before[*at..].starts_with('['))
        else {
            continue;
        };
        let rest = &words[middle + PREFIX.len()..];
        let Some(end) = rest.find(|c: char| c.is_whitespace() || c == ')') else {
            continue;
        };
        let label = &before[open + 1..];
        let named = rest[..end].split_once('/');
        let Some((kind, _)) = named.filter(|(kind, id)| names(kind, id)) else {
            continue;
        };
        if !rest[end..].starts_with(')') || label.encode_utf16().count() > 512 {
            continue;
        }
        // An image is written as one, with `!` before it.
        let start = open - usize::from(words[..open].ends_with('!'));
        found.push(Link {
            range: start..middle + PREFIX.len() + end + 1,
            label: one_line(label, kind),
        });
    }
    found
}

/// A `review-comment` record of a message's `context`, also as a draft keeps it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Record {
    pub version: u32,
    pub context_id: String,
    pub kind: String,
    pub label: String,
    pub section_id: String,
    pub section_title: String,
    pub file_path: String,
    pub start_index: usize,
    pub end_index: usize,
    pub range_label: String,
    pub text: String,
    pub diff: String,
    pub fence_language: String,
}

/// Which changes are shown: `branch`, `unstaged`, `commit:<sha>` or `turn:<run>`, and the words
/// for them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub id: String,
    pub title: String,
}

impl Record {
    /// `id` is one of its own, made of letters, digits, `-` and `_`.
    #[must_use]
    pub fn new(id: &str, section: &Section, path: &str, excerpt: &Excerpt, text: &str) -> Self {
        Self {
            version: 1,
            context_id: format!("review-comment_{id}"),
            kind: "review-comment".to_owned(),
            label: one_line(&label(path, &excerpt.range_label), "review-comment"),
            section_id: cut(&section.id, SECTION_MAX).to_owned(),
            section_title: cut(&section.title, SHORT_MAX).to_owned(),
            file_path: cut(path, SHORT_MAX).to_owned(),
            start_index: excerpt.start_index,
            end_index: excerpt.end_index,
            range_label: cut(&excerpt.range_label, SHORT_MAX).to_owned(),
            text: clamped(text.trim(), TEXT_MAX),
            diff: clamped(&excerpt.diff, DIFF_MAX),
            fence_language: "diff".to_owned(),
        }
    }

    /// Where its link leads (`formatComposerContextHref`).
    #[must_use]
    pub fn href(&self) -> String {
        format!("t3-context://v1/{}/{}", self.kind, self.context_id)
    }

    /// The link that stands for it in the words of a message.
    #[must_use]
    pub fn link(&self) -> String {
        format!("[{}]({})", self.label, self.href())
    }
}

/// The `context` of a message with these words: the records they point at. None when they point
/// at none.
#[must_use]
pub fn context<'a>(
    words: &str,
    records: impl IntoIterator<Item = &'a Record>,
) -> Option<serde_json::Value> {
    let named: Vec<&Record> = { records.into_iter() }
        .filter(|record| words.contains(&format!("]({})", record.href())))
        .take(RECORDS_MAX)
        .collect();
    (!named.is_empty()).then(|| serde_json::json!({"version": 1, "records": named}))
}

/// The comments a sent message took along.
#[must_use]
pub fn sent(context: &serde_json::Value) -> Vec<Record> {
    let records = context["records"].as_array();
    { records.into_iter().flatten() }
        .filter(|record| record["kind"] == "review-comment")
        .filter_map(|record| Record::deserialize(record).ok())
        .collect()
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn expected() -> Value {
        let recorded = include_str!("../tests/upstream/expected/review.json");
        serde_json::from_str(recorded).expect("recorded")
    }

    fn hunks(patch: &Value) -> Vec<Hunk> {
        let number = |value: &Value| value.as_u64().expect("a number") as u32;
        let hunk = |hunk: &Value| Hunk {
            old_start: number(&hunk[0]),
            old_count: number(&hunk[1]),
            new_start: number(&hunk[2]),
            new_count: number(&hunk[3]),
            lines: { hunk[4].as_array().expect("lines").iter() }
                .map(|line| {
                    let change = match line[0].as_str() {
                        Some("+") => Change::Added,
                        Some("-") => Change::Removed,
                        _ => Change::Context,
                    };
                    (change, line[1].as_str().unwrap_or_default().to_owned())
                })
                .collect(),
        };
        patch.as_array().expect("hunks").iter().map(hunk).collect()
    }

    fn spot(value: &Value) -> Spot {
        let line = value[1].as_u64().expect("a line") as u32;
        match value[0].as_str() {
            Some("-") => Spot::Old(line),
            _ => Spot::New(line),
        }
    }

    fn section() -> Section {
        Section {
            id: "unstaged".to_owned(),
            title: "Working tree".to_owned(),
        }
    }

    #[test]
    fn a_comment_quotes_what_the_web_app_quotes() {
        let expected = expected();
        for case in expected["cases"].as_array().expect("cases") {
            let patch = hunks(&expected["patches"][case["patch"].as_str().expect("a patch")]);
            let found =
                excerpt(&patch, spot(&case["from"]), spot(&case["to"])).expect("both lines");
            let record = Record::new("c1", &section(), "src/lamp.rs", &found, " Why? ");
            let written = serde_json::to_value(&record).expect("written");
            assert_eq!(written, case["record"], "{case}");
            assert_eq!(record.link(), case["link"].as_str().expect("a link"));
        }
    }

    #[test]
    fn a_comment_follows_its_lines_as_the_web_app_does() {
        let expected = expected();
        let after = hunks(&expected["patches"]["moved"]);
        for case in expected["moved"].as_array().expect("moved") {
            let near = case["near"].as_u64().expect("near") as usize;
            let found = relocate(&after, case["diff"].as_str().expect("a diff"), near);
            let found = found.map(|found| serde_json::json!([found.start_index, found.end_index]));
            assert_eq!(found.unwrap_or(Value::Null), case["found"], "{case}");
        }
    }

    #[test]
    fn a_message_takes_the_records_its_words_point_at() {
        let patch = vec![Hunk {
            new_start: 1,
            new_count: 1,
            lines: vec![(Change::Added, "one".to_owned())],
            ..Hunk::default()
        }];
        let found = excerpt(&patch, Spot::New(1), Spot::New(1)).expect("the line");
        let record = Record::new("c1", &section(), "a.rs", &found, "Why?");
        let other = Record::new("c10", &section(), "a.rs", &found, "And?");
        let words = format!("Look at {} please", record.link());
        let sent = context(&words, [&record, &other]).expect("one record");
        assert_eq!(sent["records"].as_array().map(Vec::len), Some(1));
        assert_eq!(sent["records"][0]["contextId"], "review-comment_c1");
        assert_eq!(context("Look", [&record]), None);
        assert_eq!(label("a/b.rs", "-4"), "b.rs L4 (before)");
        assert_eq!(label("b.rs", "+3 to +9"), "b.rs L3 to L9");
        assert_eq!(label("b.rs", "4 lines"), "b.rs 4 lines");
    }

    #[test]
    fn links_are_found_where_the_web_app_finds_them() {
        for case in expected()["links"].as_array().expect("cases") {
            let words = case["words"].as_str().expect("words");
            let found: Vec<(&str, String)> = { links(words).into_iter() }
                .map(|link| (&words[link.range.clone()], link.label))
                .collect();
            let webs: Vec<(&str, String)> = { case["links"].as_array().expect("links").iter() }
                .map(|one| {
                    let text = |value: &Value| value.as_str().expect("text").to_owned();
                    (one[0].as_str().expect("a link"), text(&one[1]))
                })
                .collect();
            assert_eq!(found, webs, "{words}");
        }
    }
}
