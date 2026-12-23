//! A comment on lines of a diff or of a file: what it quotes and the record a message carries it
//! in (`reviewCommentContext.ts`, `diffExcerpt.ts`, `reviewCommentContextRecord`).
//! `tests/upstream/review.mjs` records the web app's answers.
//!
//! The record goes beside the words of the message, which point at it with a link that the field
//! shows as a chip.

use crate::outside::link::visible;
use serde::{Deserialize, Serialize};

const LABEL_MAX: usize = 200;
const SECTION_MAX: usize = 255;
const SHORT_MAX: usize = 2_048;
pub const TEXT_MAX: usize = 16_000;
const DIFF_MAX: usize = 32_000;
const FENCE_MAX: usize = 64;
/// `FILE_COMMENT_SECTION_TITLE`, and what a file's lines quoted with nothing said are under.
const FILE_COMMENT: &str = "File comment";
const FILE_EXCERPT: &str = "File excerpt";
/// What a comment on a file has as its section id, before the file's path.
const FILE_SECTION: &str = "file:";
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

/// The lines of a file, broken where an editor breaks them.
fn file_lines(contents: &str) -> Vec<&str> {
    let mut lines = Vec::new();
    let mut rest = contents;
    while let Some(at) = rest.find(['\r', '\n']) {
        lines.push(&rest[..at]);
        let broken = if rest[at..].starts_with("\r\n") { 2 } else { 1 };
        rest = &rest[at + broken..];
    }
    lines.push(rest);
    lines
}

/// The lines `first` to `last` of a file, counted from 1 and in either order, as a comment quotes
/// them (`buildFileReviewComment`).
#[must_use]
pub fn file_excerpt(contents: &str, first: u32, last: u32) -> Excerpt {
    let start = first.min(last).max(1);
    let end = first.max(last).max(start);
    let lines = file_lines(contents);
    let from = (start as usize - 1).min(lines.len());
    let to = (end as usize).min(lines.len());
    let range_label = if start == end {
        format!("L{start}")
    } else {
        format!("L{start} to L{end}")
    };
    Excerpt {
        start_index: start as usize - 1,
        end_index: end as usize - 1,
        range_label,
        diff: lines[from..to].join("\n"),
        end: Spot::New(end),
    }
}

/// Where the lines a comment on a file quotes are now: the copy nearest where they were. Where
/// they are nowhere, they are being changed: what stands at their numbers.
#[must_use]
pub fn file_relocate(contents: &str, record: &Record) -> Excerpt {
    let lines = file_lines(contents);
    let quoted: Vec<&str> = record.diff.split('\n').collect();
    let near = record.start_index;
    let found = (lines.windows(quoted.len()).enumerate())
        .filter(|(_, window)| *window == quoted)
        .map(|(at, _)| at)
        .min_by_key(|at| at.abs_diff(near));
    let start = found.unwrap_or(near);
    let end = start + record.end_index.saturating_sub(near);
    let number = |index: usize| u32::try_from(index + 1).unwrap_or(u32::MAX);
    file_excerpt(contents, number(start), number(end))
}

/// The section a comment on the file at `path` is filed under.
#[must_use]
pub fn file_section(path: &str) -> Section {
    Section {
        id: format!("{FILE_SECTION}{path}"),
        title: FILE_COMMENT.to_owned(),
    }
}

/// The language a file's quoted lines are fenced with (`inferReviewCommentFenceLanguage`).
pub(crate) fn fence_language(path: &str) -> String {
    let path = path.replace('\\', "/");
    let name = path.rsplit('/').next().unwrap_or_default().to_lowercase();
    let raw = match name.rfind('.') {
        Some(at) if at > 0 && at + 1 < name.len() => &name[at + 1..],
        _ if name.starts_with('.') && name.len() > 1 => &name[1..],
        _ => "text",
    };
    if raw.contains(|c: char| c.is_whitespace() || c == '`') {
        "text".to_owned()
    } else {
        cut(raw, FENCE_MAX).to_owned()
    }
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
#[must_use]
pub fn clamped(text: &str, max: usize) -> String {
    if text.encode_utf16().count() <= max {
        return text.to_owned();
    }
    let room = max.saturating_sub(TRUNCATED.encode_utf16().count());
    format!("{}{TRUNCATED}", cut(text, room))
}

/// `sanitizeComposerContextLabel`: one line, without what would end a Markdown link's words.
pub(crate) fn one_line(label: &str, otherwise: &str) -> String {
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
    #[serde(skip_serializing_if = "String::is_empty")]
    pub fence_language: String,
    /// The pull request a hand-off's chip is about (`PullRequestContextMetadata`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<serde_json::Value>,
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
        let file = section.id.starts_with(FILE_SECTION);
        let said = !text.trim().is_empty();
        let title = if file && !said {
            FILE_EXCERPT
        } else {
            &section.title
        };
        Self {
            version: 1,
            context_id: format!("review-comment_{id}"),
            kind: "review-comment".to_owned(),
            // The agent reads these three too, and none is used to find the lines again.
            label: one_line(
                &label(&visible(path), &excerpt.range_label),
                "review-comment",
            ),
            section_id: cut(&section.id, SECTION_MAX).to_owned(),
            section_title: cut(&visible(title), SHORT_MAX).to_owned(),
            file_path: cut(path, SHORT_MAX).to_owned(),
            start_index: excerpt.start_index,
            end_index: excerpt.end_index,
            range_label: cut(&excerpt.range_label, SHORT_MAX).to_owned(),
            text: clamped(text.trim(), TEXT_MAX),
            diff: clamped(&excerpt.diff, DIFF_MAX),
            fence_language: if file {
                fence_language(&visible(path))
            } else {
                "diff".to_owned()
            },
            pull_request: None,
        }
    }

    /// The path of the file, for a comment on a file rather than on a diff.
    #[must_use]
    pub fn on_file(&self) -> Option<&str> {
        self.section_id
            .starts_with(FILE_SECTION)
            .then_some(self.file_path.as_str())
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
    let named: Vec<Record> = { records.into_iter() }
        .filter(|record| words.contains(&format!("]({})", record.href())))
        .take(RECORDS_MAX)
        // Lines and names out of a checkout can be a stranger's: what shows as nothing in them
        // does not go. The record kept here stays as it is, to find its lines again.
        .map(|record| Record {
            diff: visible(&record.diff),
            file_path: visible(&record.file_path),
            section_id: visible(&record.section_id),
            section_title: visible(&record.section_title),
            fence_language: visible(&record.fence_language),
            ..record.clone()
        })
        .collect();
    (!named.is_empty()).then(|| serde_json::json!({"version": 1, "records": named}))
}

/// The comments a sent message took along. A pull request's summary is its chip alone
/// (`isPullRequestSummaryContext`).
#[must_use]
pub fn sent(context: &serde_json::Value) -> Vec<Record> {
    let records = context["records"].as_array();
    { records.into_iter().flatten() }
        .filter(|record| record["kind"] == "review-comment" && record["pullRequest"].is_null())
        .filter_map(|record| Record::deserialize(record).ok())
        .filter(|record| !record.sums_up_a_pull_request())
        .collect()
}

/// One line of what a comment quotes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quoted {
    /// `+`, `-` or a blank.
    pub sign: char,
    /// Its line in the new file, a removed line's in the old one. None where nothing says.
    pub number: Option<u32>,
    pub text: String,
}

/// Where a hunk's header says its two sides begin.
fn header(line: &str) -> Option<(u32, u32)> {
    let (old, rest) = line.strip_prefix("@@ -")?.split_once(" +")?;
    let start = |range: &str| range.split([',', ' ']).next()?.parse().ok();
    Some((start(old)?, start(rest)?))
}

impl Record {
    fn sums_up_a_pull_request(&self) -> bool {
        let number = self.file_path.strip_prefix("PR #");
        let number = number.is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        self.section_id.starts_with("pull-request:") && self.diff.trim().is_empty() && number
    }

    /// The lines it quotes, as the web app's card draws them: a patch with its numbers
    /// (`buildReviewCommentRenderablePatch`), what was quoted from a file as it is.
    #[must_use]
    pub fn quoted(&self) -> Vec<Quoted> {
        let patch = matches!(self.fence_language.as_str(), "" | "diff")
            && !self.section_id.starts_with("file:");
        let body = self.diff.trim_end_matches('\n');
        if body.trim().is_empty() {
            return Vec::new();
        }
        let mut at = None;
        let mut lines = Vec::new();
        for line in body.split('\n').take_while(|_| patch) {
            if let Some(start) = header(line) {
                at = Some(start);
                continue;
            }
            let Some((old, new)) = &mut at else {
                continue;
            };
            let mut chars = line.chars();
            let sign = chars.next().unwrap_or(' ');
            let number = match sign {
                '+' => *new,
                '-' => *old,
                ' ' => *new,
                _ => continue,
            };
            *old = old.saturating_add(u32::from(sign != '+'));
            *new = new.saturating_add(u32::from(sign != '-'));
            lines.push(Quoted {
                sign,
                number: Some(number),
                text: chars.as_str().to_owned(),
            });
        }
        if at.is_none() {
            let plain = body.split('\n').map(|line| Quoted {
                sign: ' ',
                number: None,
                text: line.to_owned(),
            });
            return plain.collect();
        }
        lines
    }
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
    fn no_field_of_a_sent_comment_on_a_commit_or_a_file_holds_a_hidden_letter() {
        let path = "la\u{E0052}mp.r\u{E0055}s";
        let commit = Section {
            id: "commit:abc".to_owned(),
            title: "Lamp\u{E0052}".to_owned(),
        };
        let excerpt = Excerpt {
            start_index: 0,
            end_index: 0,
            range_label: "1 lines".to_owned(),
            diff: "lit\u{E0055}".to_owned(),
            end: Spot::New(1),
        };
        for section in [commit, file_section(path)] {
            let record = Record::new("c1", &section, path, &excerpt, "Why?");
            // The label is in the words from the start, so it is clean as made.
            let words = record.link();
            let sent = context(&words, [&record]).expect("one record").to_string();
            for one in [&words, &sent] {
                assert!(!one.contains(['\u{E0052}', '\u{E0055}']), "{one}");
            }
        }
    }

    #[test]
    fn what_is_sent_of_lines_and_names_keeps_no_hidden_letters() {
        let record = Record {
            context_id: "review-comment_c1".to_owned(),
            kind: "review-comment".to_owned(),
            file_path: "src/la\u{E0052}mp.rs".to_owned(),
            diff: "+lit\u{E0055}".to_owned(),
            ..Record::default()
        };
        let words = format!("Look [x]({})", record.href());
        let sent = context(&words, [&record]).expect("one record");
        assert_eq!(sent["records"][0]["filePath"], "src/lamp.rs");
        assert_eq!(sent["records"][0]["diff"], "+lit");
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
    fn a_comment_on_a_file_is_the_web_apps() {
        let expected = expected();
        for case in expected["files"].as_array().expect("files") {
            let text = |key: &str| case[key].as_str().expect("text");
            let number = |key: &str| case[key].as_u64().expect("a number") as u32;
            let found = file_excerpt(text("contents"), number("from"), number("to"));
            let path = text("path");
            let record = Record::new("c1", &file_section(path), path, &found, text("said"));
            let written = serde_json::to_value(&record).expect("written");
            assert_eq!(written, case["record"], "{case}");
            assert_eq!(record.link(), text("link"));
            assert_eq!(record.on_file(), Some(path));
        }
    }

    #[test]
    fn a_comment_on_a_file_moves_with_its_lines() {
        let found = file_excerpt("a\nb\nc\n", 2, 3);
        let record = Record::new("c1", &file_section("x"), "x", &found, "Why?");
        let now = |contents: &str| {
            let found = file_relocate(contents, &record);
            (found.range_label, found.diff)
        };
        let is = |label: &str, diff: &str| (label.to_owned(), diff.to_owned());
        // Lines went in above; the quoted ones are changed.
        assert_eq!(now("n\nn\na\nb\nc\n"), is("L4 to L5", "b\nc"));
        assert_eq!(now("a\nB\nc\n"), is("L2 to L3", "B\nc"));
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
    fn a_card_quotes_the_lines_with_their_numbers() {
        let record = |section: &str, diff: &str| Record {
            section_id: section.to_owned(),
            diff: diff.to_owned(),
            fence_language: "diff".to_owned(),
            ..Record::default()
        };
        let lines = |record: Record| {
            let lines = record.quoted().into_iter();
            let lines = lines.map(|one| (one.sign, one.number, one.text));
            lines.collect::<Vec<_>>()
        };
        let line = |sign, number, text: &str| (sign, number, text.to_owned());
        let patch = "@@ -4,2 +4,2 @@\n a\n-b\n+c\n\\ No newline at end of file\n\
                     @@ -20,0 +21,1 @@\n++d\n";
        assert_eq!(
            lines(record("branch", patch)),
            [
                line(' ', Some(4), "a"),
                line('-', Some(5), "b"),
                line('+', Some(5), "c"),
                line('+', Some(21), "+d"),
            ]
        );
        // What was quoted from a file is no patch.
        assert_eq!(
            lines(record("file:a.diff", "-x\ny")),
            [line(' ', None, "-x"), line(' ', None, "y")]
        );
        assert!(record("branch", "\n").quoted().is_empty());
    }

    #[test]
    fn a_pull_requests_summary_has_no_card() {
        let records = serde_json::json!({"records": [
            {"kind": "review-comment", "contextId": "a", "pullRequest": {"number": 1}},
            {"kind": "review-comment", "contextId": "b", "sectionId": "pull-request:1",
             "filePath": "PR #1", "diff": ""},
            {"kind": "review-comment", "contextId": "c", "sectionId": "pull-request:1",
             "filePath": "src/a.rs", "diff": "@@ -1 +1 @@\n+a"},
        ]});
        let kept: Vec<String> = sent(&records)
            .into_iter()
            .map(|one| one.context_id)
            .collect();
        assert_eq!(kept, ["c"]);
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
}
