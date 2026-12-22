//! What the model's answer is held against: the files and hunks of the change
//! (`pullRequestReviewGuideNormalize.ts`). Excerpts are cut to the hunks, and
//! every changed file ends up in some stop.

use std::collections::{HashMap, HashSet};

use serde::de::Error as _;
use serde::{Deserialize, Deserializer};
use serde_json::{Map, Value, json};
use talia_prims::js;

const MAX_EXCERPT_LINES: i64 = 25;
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// Lines `start..=end`.
type Range = (i64, i64);

#[derive(Default)]
struct Hunks {
    new: Vec<Range>,
    old: Vec<Range>,
}

/// The files a change touches, and where.
pub(crate) struct Change {
    files: Vec<String>,
    hunks: HashMap<String, Hunks>,
}

/// The lines of one side of a hunk header, `None` for none.
fn range(written: &str) -> Option<(Range, &str)> {
    let digits = |text: &str| {
        text.find(|c: char| !c.is_ascii_digit())
            .unwrap_or(text.len())
    };
    let end = digits(written);
    let start: i64 = written[..end].parse().ok()?;
    let mut rest = &written[end..];
    let mut lines = 1;
    if let Some(counted) = rest.strip_prefix(',') {
        let end = digits(counted);
        if end > 0 {
            lines = counted[..end].parse().ok()?;
            rest = &counted[end..];
        }
    }
    let last = start.saturating_add(lines).saturating_sub(1);
    Some(((start, if lines == 0 { start - 1 } else { last }), rest))
}

/// The two sides of `@@ -a,b +c,d @@`. A side of no lines is `None`.
fn hunk_header(line: &str) -> Option<(Option<Range>, Option<Range>)> {
    let (old, rest) = range(line.strip_prefix("@@ -")?)?;
    let (new, rest) = range(rest.strip_prefix(" +")?)?;
    rest.starts_with(" @@").then_some(())?;
    let kept = |side: Range| (side.1 >= side.0).then_some(side);
    Some((kept(old), kept(new)))
}

/// The file a `---` or `+++` line names. Git quotes a name holding a tab,
/// quote or backslash, and ends an unquoted name holding a space with a tab.
fn header_path(line: &str, prefix: &str) -> Option<String> {
    let rest = &line[4..];
    let token = rest.split('\t').next().unwrap_or_default();
    let path = match token.starts_with('"') {
        true => talia_git::unquote_patch_path(token).to_string(),
        false => token.to_owned(),
    };
    path.strip_prefix(prefix).map(str::to_owned)
}

/// `names` is `git diff --name-only -z`, `patch` the same change with no
/// context lines.
pub(crate) fn parse_change(names: &str, patch: &str) -> Change {
    let mut hunks: HashMap<String, Hunks> = HashMap::new();
    let mut old_path: Option<String> = None;
    let mut current: Option<String> = None;
    // Inside a file's hunks a `--- ` or `+++ ` line is source, not a header.
    let mut in_hunks = false;
    let mut lines = patch.split('\n').peekable();
    while let Some(mut line) = lines.next() {
        if lines.peek().is_some() {
            line = line.strip_suffix('\r').unwrap_or(line);
        }
        if line.starts_with("diff --git ") {
            old_path = None;
            current = None;
            in_hunks = false;
        } else if !in_hunks && line.starts_with("--- ") {
            old_path = header_path(line, "a/");
        } else if !in_hunks && line.starts_with("+++ ") {
            let path = header_path(line, "b/").or_else(|| old_path.clone());
            if let Some(path) = path {
                hunks.entry(path.clone()).or_default();
                current = Some(path);
            }
        } else if let Some(file) = &current
            && let Some((old, new)) = hunk_header(line)
        {
            in_hunks = true;
            let held = hunks.entry(file.clone()).or_default();
            held.old.extend(old);
            held.new.extend(new);
        }
    }
    let files = names.split('\0').filter(|path| !path.is_empty());
    Change {
        files: files.map(str::to_owned).collect(),
        hunks,
    }
}

/// An integer as `Schema.Int` takes one.
fn integer<'de, D: Deserializer<'de>>(deserializer: D) -> Result<i64, D::Error> {
    let number = f64::deserialize(deserializer)?;
    if number.fract() != 0.0 || number.abs() > MAX_SAFE_INTEGER {
        return Err(D::Error::custom("not an integer"));
    }
    #[expect(clippy::cast_possible_truncation, reason = "a safe integer")]
    let number = number as i64;
    Ok(number)
}

/// A key that must be there, though it may say `null`.
fn stated<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Attention>, D::Error> {
    Option::deserialize(deserializer)
}

/// The model's answer (the output schema of the prompt).
#[derive(Deserialize)]
pub(crate) struct Answer {
    stops: Vec<Stop>,
}

#[derive(Deserialize)]
struct Stop {
    title: String,
    summary: String,
    #[serde(deserialize_with = "stated")]
    attention: Option<Attention>,
    excerpts: Vec<Excerpt>,
    files: Vec<File>,
    notes: Vec<Note>,
    questions: Vec<String>,
}

#[derive(Deserialize)]
struct Attention {
    kind: Kind,
    note: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Kind {
    Tradeoff,
    Contract,
    Product,
    Risk,
    Accessibility,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Tradeoff => "tradeoff",
            Self::Contract => "contract",
            Self::Product => "product",
            Self::Risk => "risk",
            Self::Accessibility => "accessibility",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Side {
    New,
    Old,
}

#[derive(Clone, Deserialize)]
struct Excerpt {
    path: String,
    side: Side,
    #[serde(deserialize_with = "integer")]
    start: i64,
    #[serde(deserialize_with = "integer")]
    end: i64,
    caption: String,
}

#[derive(Deserialize)]
struct File {
    path: String,
    note: String,
}

#[derive(Deserialize)]
struct Note {
    path: String,
    #[serde(deserialize_with = "integer")]
    line: i64,
    title: String,
    body: String,
}

fn said(text: &str) -> bool {
    !js::trim(text).is_empty()
}

/// The parts of `excerpt` that the change shows.
fn clamped(excerpt: &Excerpt, change: &Change) -> Vec<Excerpt> {
    let start = excerpt.start.min(excerpt.end);
    let end = excerpt.start.max(excerpt.end);
    let hunks = change.hunks.get(&excerpt.path);
    let side = hunks.map(|hunks| match excerpt.side {
        Side::New => &hunks.new,
        Side::Old => &hunks.old,
    });
    let touching = side
        .into_iter()
        .flatten()
        .filter(|hunk| hunk.0 <= end && start <= hunk.1);
    touching
        .enumerate()
        .map(|(index, hunk)| Excerpt {
            start: start.max(hunk.0),
            end: end.min(hunk.1),
            caption: match index {
                0 => excerpt.caption.clone(),
                _ => String::new(),
            },
            ..excerpt.clone()
        })
        .collect()
}

/// Excerpts that touch or overlap become one, at the first one's place.
fn merged(excerpts: Vec<Excerpt>) -> Vec<Excerpt> {
    let mut held: Vec<Excerpt> = Vec::new();
    for excerpt in excerpts {
        let touches = |other: &Excerpt| {
            other.path == excerpt.path
                && other.side == excerpt.side
                && other.start <= excerpt.end.saturating_add(1)
                && excerpt.start <= other.end.saturating_add(1)
        };
        let Some(first) = held.iter().position(touches) else {
            held.push(excerpt);
            continue;
        };
        // One excerpt can bridge several earlier ones.
        let group = || held.iter().filter(|other| touches(other));
        let start = group().fold(excerpt.start, |start, other| start.min(other.start));
        let end = group().fold(excerpt.end, |end, other| end.max(other.end));
        let caption = group().find(|other| !other.caption.is_empty());
        let caption = caption.map_or(&excerpt.caption, |other| &other.caption);
        let combined = Excerpt {
            start,
            end,
            caption: caption.clone(),
            ..held[first].clone()
        };
        let mut at = 0;
        held.retain(|other| {
            at += 1;
            at - 1 == first || !touches(other)
        });
        held[first] = combined;
    }
    for excerpt in &mut held {
        excerpt.end = excerpt
            .end
            .min(excerpt.start.saturating_add(MAX_EXCERPT_LINES - 1));
    }
    held
}

fn file_row(path: &str, note: Option<&str>) -> Value {
    let mut row = Map::new();
    row.insert("path".to_owned(), path.into());
    if let Some(note) = note {
        row.insert("note".to_owned(), note.into());
    }
    Value::Object(row)
}

/// The stops as they are kept, against what `change` really holds.
pub(crate) fn normalize(answer: &Answer, change: &Change) -> Vec<Value> {
    let changed: HashSet<&str> = change.files.iter().map(String::as_str).collect();
    let shaped: Vec<(&Stop, Vec<Excerpt>)> = answer
        .stops
        .iter()
        .filter(|stop| said(&stop.title))
        .map(|stop| {
            let shown = stop
                .excerpts
                .iter()
                .filter(|excerpt| changed.contains(excerpt.path.as_str()))
                .flat_map(|excerpt| clamped(excerpt, change))
                .collect();
            (stop, merged(shown))
        })
        .collect();

    let mut placed: HashSet<&str> = HashSet::new();
    for (_, excerpts) in &shaped {
        for excerpt in excerpts {
            if let Some(path) = changed.get(excerpt.path.as_str()) {
                placed.insert(path);
            }
        }
    }
    let mut stops = Vec::new();
    for (stop, excerpts) in &shaped {
        // The paths of this stop in order, each with its note.
        let mut files: Vec<(&str, Option<&str>)> = Vec::new();
        for file in &stop.files {
            let Some(path) = changed.get(file.path.as_str()).copied() else {
                continue;
            };
            let note = said(&file.note).then_some(file.note.as_str());
            match files.iter_mut().find(|(held, _)| *held == path) {
                // A repeat can supply the note the first one had not.
                Some(held) => held.1 = held.1.or(note),
                None => {
                    if placed.insert(path) {
                        files.push((path, note));
                    }
                }
            }
        }
        let attention = stop.attention.as_ref().filter(|it| said(&it.note));
        let shows = |note: &Note| {
            excerpts.iter().any(|excerpt| {
                excerpt.path == note.path && excerpt.start <= note.line && note.line <= excerpt.end
            })
        };
        let excerpt = |excerpt: &Excerpt| {
            json!({
                "path": excerpt.path,
                "side": match excerpt.side { Side::New => "new", Side::Old => "old" },
                "start": excerpt.start,
                "end": excerpt.end,
                "caption": excerpt.caption,
            })
        };
        let note = |note: &Note| json!({ "path": note.path, "line": note.line, "title": note.title, "body": note.body });
        let notes = stop.notes.iter().filter(|it| said(&it.title) && shows(it));
        stops.push(json!({
            "title": stop.title,
            "summary": stop.summary,
            "attention": attention.map(|it| json!({ "kind": it.kind.as_str(), "note": it.note })),
            "excerpts": excerpts.iter().map(excerpt).collect::<Vec<_>>(),
            "files": files.iter().map(|(path, note)| file_row(path, *note)).collect::<Vec<_>>(),
            "notes": notes.map(note).collect::<Vec<_>>(),
            "questions": stop.questions.iter().filter(|it| said(it)).collect::<Vec<_>>(),
        }));
    }
    let unplaced = change.files.iter().map(String::as_str);
    let unplaced: Vec<&str> = unplaced.filter(|path| !placed.contains(path)).collect();
    if !unplaced.is_empty() {
        stops.push(json!({
            "title": "Other files",
            "summary": "Changed files the tour does not otherwise cover.",
            "attention": Value::Null,
            "excerpts": [],
            "files": unplaced.iter().map(|path| file_row(path, None)).collect::<Vec<_>>(),
            "notes": [],
            "questions": [],
        }));
    }
    stops
}
