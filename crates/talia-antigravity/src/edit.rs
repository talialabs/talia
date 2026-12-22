//! The patch of an edit `agy` reports as bare old and new text
//! (`AntigravityEditLocation.ts`).

use std::path::Path;

use serde_json::Value;
use talia_acp::diff;
use talia_acp::js::Object;
use talia_prims::js::utf16_len;

const FILE_LIMIT: u64 = 1024 * 1024;
const DIFF_BUDGET: usize = 1_000;
const TEXT_BUDGET: usize = 256 * 1024;
const SNIPPET: &str = " snippet, line unknown";

#[derive(Debug, PartialEq, Eq)]
pub enum Patch {
    Text(String),
    /// No chunk was found in the file.
    Snippet(String),
    /// Too large, or a line cannot be told.
    Omitted,
}

/// Small files only; an edit of another stays without line numbers.
pub fn read_small(path: &str) -> Option<String> {
    let info = std::fs::metadata(path).ok()?;
    if !info.is_file() || info.len() > FILE_LIMIT {
        return None;
    }
    let bytes = std::fs::read(Path::new(path)).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// A field in either spelling the agent uses; the first wins unless it is null.
fn field<'a>(record: &'a Object, pascal: &str, snake: &str) -> Option<&'a Value> {
    match record.get(pascal) {
        Some(value) if !value.is_null() => Some(value),
        other => record.get(snake).or(other),
    }
}

fn line_of(value: Option<&Value>) -> Option<usize> {
    let line = value?;
    let line = line.as_u64().or_else(|| {
        let line = line
            .as_f64()
            .filter(|line| line.fract() == 0.0 && *line > 0.0)?;
        format!("{line:.0}").parse().ok()
    })?;
    usize::try_from(line).ok().filter(|line| *line > 0)
}

struct Chunk<'a> {
    old: &'a str,
    new: &'a str,
    start: Option<usize>,
    end: Option<usize>,
}

fn chunk(value: &Object) -> Option<Chunk<'_>> {
    Some(Chunk {
        old: field(value, "TargetContent", "target_content")?.as_str()?,
        new: field(value, "ReplacementContent", "replacement_content")?.as_str()?,
        start: line_of(field(value, "StartLine", "start_line")),
        end: line_of(field(value, "EndLine", "end_line")),
    })
}

fn chunks(input: &Object) -> Option<Vec<Chunk<'_>>> {
    let listed = field(input, "ReplacementChunks", "replacement_chunks").and_then(Value::as_array);
    let listed: Option<Vec<_>> = listed.filter(|list| !list.is_empty()).and_then(|list| {
        list.iter()
            .map(|entry| entry.as_object().and_then(chunk))
            .collect()
    });
    listed.or_else(|| chunk(input).map(|one| vec![one]))
}

/// The line of the snippet's only match that starts within `from..=to`, if it
/// takes up whole lines.
fn unique_line(text: &str, snippet: &str, from: usize, to: usize) -> Option<usize> {
    if snippet.is_empty() {
        return None;
    }
    let mut found: Option<(usize, bool)> = None;
    let (mut line, mut line_start, mut search) = (1, 0, 0);
    while let Some(at) = text.get(search..).and_then(|rest| rest.find(snippet)) {
        let index = search + at;
        while let Some(next) = text[line_start..index].find('\n') {
            line += 1;
            line_start += next + 1;
        }
        search = index + text[index..].chars().next().map_or(1, char::len_utf8);
        if line > to {
            break;
        }
        if line < from {
            continue;
        }
        if found.is_some() {
            return None;
        }
        let end = index + snippet.len();
        let ends = end == text.len() || snippet.ends_with('\n') || text[end..].starts_with('\n');
        found = Some((line, index == line_start && ends));
    }
    found.filter(|(_, whole)| *whole).map(|(line, _)| line)
}

fn is_change(line: &&str) -> bool {
    line.starts_with(['+', '-'])
}

/// Moves the numbers of a hunk's first line.
fn moved(line: &str, old: i64, new: i64) -> Option<String> {
    let (left, right) = line
        .strip_prefix("@@ -")?
        .strip_suffix(" @@")?
        .split_once(" +")?;
    let by = |side: &str, by: i64| {
        let (start, count) = side.split_once(',')?;
        Some(format!("{},{count}", start.parse::<i64>().ok()? + by))
    };
    Some(format!("@@ -{} +{} @@", by(left, old)?, by(right, new)?))
}

/// The text of a file, if it can be read.
pub type ReadFile<'a> = &'a dyn Fn(&str) -> Option<String>;

/// `read_file` is given only while the file still holds the old text.
pub fn patch(
    path: &str,
    raw_input: Option<&Value>,
    locations: Option<&Value>,
    read_file: Option<ReadFile<'_>>,
) -> Option<Patch> {
    let mut chunks = chunks(raw_input?.as_object()?)?;
    if let [one] = &mut chunks[..] {
        let announced = locations.and_then(|locations| line_of(locations.get(0)?.get("line")));
        one.start = one.start.or(announced);
    }
    let size = |chunk: &Chunk<'_>| utf16_len(chunk.old) + utf16_len(chunk.new);
    if chunks.iter().map(size).sum::<usize>() > TEXT_BUDGET {
        return Some(Patch::Omitted);
    }
    let file = read_file
        .and_then(|read| read(path))
        .map(|text| text.replace("\r\n", "\n"));
    let mut budget = DIFF_BUDGET;
    let mut placed: Vec<(usize, String)> = Vec::new();
    let mut snippets = String::new();
    for chunk in &chunks {
        // What a changed end of line does depends on what follows it. Only
        // the removal of whole lines is certain.
        let ends_line = chunk.old.ends_with('\n');
        let certain = if chunk.new.is_empty() {
            ends_line
        } else {
            ends_line == chunk.new.ends_with('\n')
        };
        if !certain {
            return Some(Patch::Omitted);
        }
        let old = chunk.old.replace("\r\n", "\n");
        let eol = if old.ends_with('\n') { "" } else { "\n" };
        let new = format!("{}{eol}", chunk.new.replace("\r\n", "\n"));
        let hunks = diff::hunks(&format!("{old}{eol}"), &new, budget).unwrap_or_default();
        if hunks.is_empty() && chunk.old != chunk.new {
            return Some(Patch::Omitted);
        }
        let changed = hunks.lines().filter(is_change).count();
        if changed > budget {
            return Some(Patch::Omitted);
        }
        budget -= changed;
        let start = file.as_deref().and_then(|file| {
            unique_line(
                file,
                &old,
                chunk.start.unwrap_or(1),
                chunk.end.unwrap_or(usize::MAX),
            )
        });
        match start {
            Some(start) => placed.push((start, hunks)),
            None => snippets.push_str(&hunks),
        }
    }
    if !placed.is_empty() && !snippets.is_empty() {
        return Some(Patch::Omitted);
    }
    placed.sort_by_key(|(start, _)| *start);
    let snippet = placed.is_empty();
    let mut body = String::new();
    let mut shift = 0;
    for (start, hunks) in &placed {
        let by = i64::try_from(*start).unwrap_or(i64::MAX) - 1;
        for line in hunks.split_inclusive('\n') {
            match moved(line.trim_end_matches('\n'), by, by + shift) {
                Some(line) => body.push_str(&format!("{line}\n")),
                None => body.push_str(line),
            }
        }
        let count = |mark: char| hunks.lines().filter(|line| line.starts_with(mark)).count();
        let grown = |count: usize| i64::try_from(count).unwrap_or(0);
        shift += grown(count('+')) - grown(count('-'));
    }
    if snippet {
        for line in snippets.split_inclusive('\n') {
            let bare = line.trim_end_matches('\n');
            if moved(bare, 0, 0).is_some() {
                body.push_str(&format!("{bare}{SNIPPET}\n"));
            } else {
                body.push_str(line);
            }
        }
    }
    if body.is_empty() {
        return None;
    }
    let text = format!("--- {path}\n+++ {path}\n{body}");
    Some(if snippet {
        Patch::Snippet(text)
    } else {
        Patch::Text(text)
    })
}
