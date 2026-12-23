//! A pull request's review guide: a tour of the change in stops, written by an agent on the
//! server (`PullRequestGuideTab`, `reviewGuideTour`, `PullRequestGuideRunCoordinator`).

use std::ops::Range;

use serde::Deserialize;

use crate::commits::pulls::Detail;
use crate::review::{self, Change, Hunk, Record, Section, Spot};
use crate::time::Millis;
use crate::{pull_ask, pullwork};

pub const READ: &str = "pullRequests.reviewGuide";
pub const WRITE: &str = "pullRequests.generateReviewGuide";

/// A run that was asked for and never seen is given up after this.
const UNSEEN: Millis = 60_000;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Answer {
    pub guide: Option<Guide>,
    pub run: Option<Run>,
    pub current_head_sha: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Guide {
    pub head_sha: String,
    pub generated_at: String,
    pub stops: Vec<Stop>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Stop {
    pub title: String,
    pub summary: String,
    pub attention: Option<Attention>,
    pub excerpts: Vec<Excerpt>,
    pub files: Vec<File>,
    pub notes: Vec<Note>,
    pub questions: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Attention {
    pub kind: String,
    pub note: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Excerpt {
    pub path: String,
    /// `new` or `old`.
    pub side: String,
    pub start: u64,
    pub end: u64,
    pub caption: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct File {
    pub path: String,
    pub note: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Note {
    pub path: String,
    pub line: u64,
    pub title: String,
    pub body: String,
}

/// The run that writes one, or the last that failed to.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Run {
    #[serde(rename = "_tag")]
    pub tag: String,
    pub head_sha: String,
    pub failed_at: Option<String>,
    pub detail: Option<String>,
}

impl Answer {
    #[must_use]
    pub fn running(&self) -> bool {
        self.run.as_ref().is_some_and(|run| run.tag == "Running")
    }

    /// The guide was written before the latest push.
    #[must_use]
    pub fn stale(&self) -> bool {
        match (&self.guide, &self.current_head_sha) {
            (Some(guide), Some(head)) => *head != guide.head_sha,
            _ => false,
        }
    }

    /// Why the last run for what is there now did not finish.
    #[must_use]
    pub fn failure(&self) -> Option<&str> {
        let run = self.run.as_ref()?;
        let current = self.current_head_sha.as_deref() == Some(run.head_sha.as_str());
        (run.tag == "Failed" && current).then_some(run.detail.as_deref().unwrap_or_default())
    }

    fn written(&self) -> Option<&str> {
        self.guide.as_ref().map(|guide| guide.generated_at.as_str())
    }
}

/// A run that is waited for, so that its end can be said.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Watch {
    /// The guide and the failure there were when it was asked for.
    pub previous_written: Option<String>,
    pub previous_failed: Option<String>,
    pub since: Millis,
    pub saw_running: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Settled {
    /// Ask again.
    Waiting,
    Ready,
    Failed(String),
    /// Nothing to say: it is over, or it never began.
    Gone,
}

impl Watch {
    /// What an answer says of the run (`watchGuideRun`).
    pub fn heard(&mut self, answer: &Answer, now: Millis) -> Settled {
        if answer.running() {
            self.saw_running = true;
            return Settled::Waiting;
        }
        let failure = answer
            .run
            .as_ref()
            .filter(|run| run.tag == "Failed" && run.failed_at != self.previous_failed);
        if let Some(run) = failure {
            return Settled::Failed(run.detail.clone().unwrap_or_default());
        }
        let written = answer.written();
        if written.is_some() && written != self.previous_written.as_deref() {
            return Settled::Ready;
        }
        if self.saw_running || now - self.since > UNSEEN {
            Settled::Gone
        } else {
            Settled::Waiting
        }
    }
}

/// `stepTourPosition`.
#[must_use]
pub fn step(current: usize, forward: bool, stops: usize) -> usize {
    let next = if forward {
        current.saturating_add(1)
    } else {
        current.saturating_sub(1)
    };
    next.min(stops.saturating_sub(1))
}

/// The files a stop is about, those of its excerpts first (`stopFilePaths`).
#[must_use]
pub fn paths(stop: &Stop) -> Vec<&str> {
    let mut paths: Vec<&str> = Vec::new();
    let quoted = stop.excerpts.iter().map(|one| one.path.as_str());
    for path in quoted.chain(stop.files.iter().map(|one| one.path.as_str())) {
        if !paths.contains(&path) {
            paths.push(path);
        }
    }
    paths
}

/// The files of a stop that no excerpt shows.
pub fn other_files(stop: &Stop) -> impl Iterator<Item = &File> {
    { stop.files.iter() }.filter(|file| stop.excerpts.iter().all(|one| one.path != file.path))
}

/// `stopSubline`.
#[must_use]
pub fn subline(stop: &Stop) -> String {
    match paths(stop).len() {
        0 => "Context, no code".to_owned(),
        1 => "1 file".to_owned(),
        count => format!("{count} files"),
    }
}

/// `ATTENTION_LABELS`.
#[must_use]
pub fn attention_words(kind: &str) -> &'static str {
    match kind {
        "tradeoff" => "A tradeoff to weigh",
        "contract" => "A contract to check",
        "product" => "A product call",
        "accessibility" => "An accessibility call",
        _ => "A risk to judge",
    }
}

/// A line of a file's diff, as far as an excerpt needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub old: Option<u64>,
    pub new: Option<u64>,
    pub hunk: usize,
}

/// The rows an excerpt shows: those of its lines, with the other side of a change that begins
/// or ends them (`excerptRows`). Empty when the diff has none of its lines.
#[must_use]
pub fn excerpt_rows(rows: &[Row], excerpt: &Excerpt) -> Range<usize> {
    let new = excerpt.side != "old";
    let inside = |row: &Row| {
        let line = if new { row.new } else { row.old };
        line.is_some_and(|line| (excerpt.start..=excerpt.end).contains(&line))
    };
    let (Some(mut first), Some(mut last)) =
        (rows.iter().position(inside), rows.iter().rposition(inside))
    else {
        return 0..0;
    };
    let same = |one: &Row, other: usize| one.hunk == rows[other].hunk;
    let added = |row: &Row| row.old.is_none();
    let removed = |row: &Row| row.new.is_none();
    if new && added(&rows[first]) {
        while first > 0 && removed(&rows[first - 1]) && same(&rows[first - 1], first) {
            first -= 1;
        }
    }
    if !new && removed(&rows[last]) {
        while last + 1 < rows.len() && added(&rows[last + 1]) && same(&rows[last + 1], last) {
            last += 1;
        }
    }
    first..last + 1
}

/// The letter a note of a stop goes by (`noteMarker`).
#[must_use]
pub fn marker(index: usize) -> String {
    match u8::try_from(index) {
        Ok(at) if at < 26 => char::from(b'A' + at).to_string(),
        _ => (index + 1).to_string(),
    }
}

/// The letters of the notes that are about this line of an excerpt (`letterStopNotes`).
#[must_use]
pub fn markers(stop: &Stop, excerpt: &Excerpt, row: &Row) -> Vec<String> {
    let new = excerpt.side != "old";
    let Some(line) = (if new { row.new } else { row.old }) else {
        return Vec::new();
    };
    if !(excerpt.start..=excerpt.end).contains(&line) {
        return Vec::new();
    }
    { stop.notes.iter().enumerate() }
        .filter(|(_, note)| note.path == excerpt.path && note.line == line)
        .map(|(index, _)| marker(index))
        .collect()
}

/// A run of an excerpt's lines within one hunk of the file, and what its own header says of it
/// (`rowsToPatch`). A side with no lines names the line before the hunk, as git does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    pub hunk: usize,
    /// Within the lines of that hunk.
    pub lines: Range<usize>,
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
}

/// The pieces of a file's `hunks` that hold the lines `shown`, counted through all of them.
#[must_use]
pub fn pieces(hunks: &[Hunk], shown: &Range<usize>) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut before = 0;
    for (hunk, one) in hunks.iter().enumerate() {
        let from = shown.start.saturating_sub(before).min(one.lines.len());
        let to = shown.end.saturating_sub(before).min(one.lines.len());
        before += one.lines.len();
        if from >= to {
            continue;
        }
        let count = |lines: &[(Change, String)], without: Change| {
            let has = lines.iter().filter(|(change, _)| *change != without);
            u32::try_from(has.count()).unwrap_or(u32::MAX)
        };
        // Where the first shown line stands on each side.
        let old_at = one.old_start + u32::from(one.old_count == 0);
        let old_at = old_at + count(&one.lines[..from], Change::Added);
        let new_at = one.new_start + u32::from(one.new_count == 0);
        let new_at = new_at + count(&one.lines[..from], Change::Removed);
        let old_count = count(&one.lines[from..to], Change::Added);
        let new_count = count(&one.lines[from..to], Change::Removed);
        let named = |at: u32, count: u32| if count == 0 { at.saturating_sub(1) } else { at };
        pieces.push(Piece {
            hunk,
            lines: from..to,
            old_start: named(old_at, old_count),
            old_count,
            new_start: named(new_at, new_count),
            new_count,
        });
    }
    pieces
}

/// A question about lines of an excerpt: the words, the pull request's chip and one that quotes
/// the lines (`GuideCommentDraft`'s `askAgent` and `buildAddSelectionToAgentHandoff`). `from` and
/// `to` are the ends as they were chosen.
#[must_use]
pub fn lines_asked(
    detail: &Detail,
    number: u64,
    path: &str,
    excerpt: &review::Excerpt,
    (from, to): (Spot, Spot),
    asked: &str,
) -> (String, [Record; 2]) {
    let end = |spot| match spot {
        Spot::Old(line) => format!("deletions:{line}"),
        Spot::New(line) => format!("additions:{line}"),
    };
    // A file's name and its lines are a stranger's: what shows as nothing in them does not go.
    let shown = &crate::outside::link::visible(path);
    // Out before the lines are cut to length, so that they take no room.
    let excerpt = &review::Excerpt {
        diff: crate::outside::link::visible(&excerpt.diff),
        ..excerpt.clone()
    };
    let section = Section {
        id: format!("pull-request-guide:{shown}"),
        title: format!("Review guide ({})", pullwork::field(&detail.url)),
    };
    let mut record = Record::new("", &section, shown, excerpt, "");
    record.context_id = pullwork::scoped_id(&format!(
        "pull-request-selection:{}:pull-request-guide:{path}:{}:{}",
        detail.url,
        end(from),
        end(to)
    ));
    let about = pull_ask::reference(detail, number);
    (pullwork::bounded(asked), [about, record])
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn the_tour_steps_and_counts_as_the_web_app_does() {
        let expected: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/pull_guide.json"))
                .expect("the recorded answers");
        for one in expected["stops"].as_array().expect("cases") {
            let stop: Stop = serde_json::from_value(one["stop"].clone()).expect("a stop");
            assert_eq!(json!(paths(&stop)), one["paths"], "{one}");
            assert_eq!(subline(&stop), one["subline"], "{one}");
        }
        for one in expected["steps"].as_array().expect("cases") {
            let number =
                |key: &str| usize::try_from(one[key].as_u64().unwrap_or_default()).expect("small");
            assert_eq!(
                step(number("at"), one["delta"] == 1, number("count")),
                number("to"),
                "{one}"
            );
        }
    }

    #[test]
    fn a_question_of_a_stop_is_handed_over_as_the_web_app_does() {
        let expected: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/pull_guide.json"))
                .expect("the recorded answers");
        let pull = &expected["pull"];
        let detail: crate::commits::pulls::Detail =
            serde_json::from_value(pull.clone()).expect("a pull request");
        for one in expected["asks"].as_array().expect("cases") {
            let mut stop = one["stop"].clone();
            if let Some(note) = stop["attention"].as_str().map(str::to_owned) {
                stop["attention"] = json!({"kind": "risk", "note": note});
            }
            let index = usize::try_from(stop["index"].as_u64().unwrap_or_default()).expect("small");
            let stop: Stop = serde_json::from_value(stop).expect("a stop");
            let asked = one["question"].as_str().expect("words");
            let (prompt, [about, record]) =
                crate::pull_ask::guide_stop(&detail, 52, &stop, index, asked);
            let web = &one["handoff"];
            assert_eq!(json!(prompt), web["prompt"]);
            assert_eq!(json!(about.text), web["reviewComments"][0]["text"]);
            let said = &web["reviewComments"][1];
            let ours = serde_json::to_value(&record).expect("a record");
            for key in [
                "sectionId",
                "sectionTitle",
                "filePath",
                "rangeLabel",
                "text",
                "diff",
            ] {
                assert_eq!(ours[key], said[key], "{key}");
            }
            let id = said["id"].as_str().expect("an id");
            assert_eq!(record.context_id, crate::pullwork::scoped_id(id));
            assert!(
                record.label.starts_with("#52 Guide stop "),
                "{}",
                record.label
            );
        }
    }

    #[test]
    fn an_excerpt_is_cut_and_asked_about_as_the_web_app_does() {
        let expected: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/pull_guide.json"))
                .expect("the recorded answers");
        let number =
            |value: &Value| u32::try_from(value.as_u64().unwrap_or_default()).expect("small");
        let hunks: Vec<Hunk> = { expected["hunks"].as_array().expect("hunks").iter() }
            .map(|one| Hunk {
                old_start: number(&one["oldStart"]),
                old_count: number(&one["oldCount"]),
                new_start: number(&one["newStart"]),
                new_count: number(&one["newCount"]),
                lines: { one["lines"].as_array().expect("lines").iter() }
                    .map(|kind| match kind.as_str() {
                        Some("addition") => (Change::Added, "x".to_owned()),
                        Some("deletion") => (Change::Removed, "x".to_owned()),
                        _ => (Change::Context, "x".to_owned()),
                    })
                    .collect(),
            })
            .collect();
        for one in expected["excerpts"].as_array().expect("cases") {
            let start = usize::try_from(number(&one["shown"][0])).expect("small");
            let count = usize::try_from(number(&one["shown"][1])).expect("small");
            let headers: Vec<String> = pieces(&hunks, &(start..start + count))
                .iter()
                .map(|at| {
                    format!(
                        "@@ -{},{} +{},{} @@",
                        at.old_start, at.old_count, at.new_start, at.new_count
                    )
                })
                .collect();
            assert_eq!(json!(headers), one["headers"], "{one}");
        }
        let pull = &expected["pull"];
        let detail: Detail = serde_json::from_value(pull.clone()).expect("a pull request");
        for one in expected["selections"].as_array().expect("cases") {
            let range = &one["range"];
            let spot = |side: &str, line: &str| {
                if range[side] == "deletions" {
                    Spot::Old(number(&range[line]))
                } else {
                    Spot::New(number(&range[line]))
                }
            };
            let excerpt = review::Excerpt {
                start_index: 1,
                end_index: 2,
                range_label: "+12".to_owned(),
                diff: "@@ -0,0 +12,1 @@\n+x".to_owned(),
                end: Spot::New(12),
            };
            let (prompt, [about, record]) = lines_asked(
                &detail,
                52,
                one["path"].as_str().expect("a path"),
                &excerpt,
                (spot("side", "start"), spot("endSide", "end")),
                one["request"].as_str().expect("words"),
            );
            let web = &one["handoff"];
            assert_eq!(json!(prompt), web["prompt"]);
            assert_eq!(json!(about.text), web["reviewComments"][0]["text"]);
            let said = &web["reviewComments"][1];
            let ours = serde_json::to_value(&record).expect("a record");
            for key in [
                "sectionId",
                "sectionTitle",
                "filePath",
                "startIndex",
                "endIndex",
                "rangeLabel",
                "text",
                "diff",
            ] {
                assert_eq!(ours[key], said[key], "{key}");
            }
            let id = said["id"].as_str().expect("an id");
            assert_eq!(record.context_id, crate::pullwork::scoped_id(id));
        }
    }

    fn answer(value: Value) -> Answer {
        serde_json::from_value(value).expect("an answer")
    }

    #[test]
    fn an_excerpt_shows_the_lines_and_letters_the_web_app_shows() {
        let expected: Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/pull_guide.json"))
                .expect("the recorded answers");
        let rows: Vec<Row> = { expected["rows"].as_array().expect("rows").iter() }
            .map(|row| Row {
                old: row["oldLine"].as_u64(),
                new: row["newLine"].as_u64(),
                hunk: usize::try_from(row["hunk"].as_u64().unwrap_or_default()).expect("small"),
            })
            .collect();
        for one in expected["excerpts"].as_array().expect("cases") {
            let excerpt: Excerpt = serde_json::from_value(one["excerpt"].clone()).expect("one");
            let shown = excerpt_rows(&rows, &excerpt);
            assert_eq!(json!([shown.start, shown.len()]), one["shown"], "{one}");
        }
        let stop: Stop =
            serde_json::from_value(expected["lettered"]["stop"].clone()).expect("a stop");
        let marked = &expected["lettered"]["marked"];
        for (excerpt, lines) in stop.excerpts.iter().zip(marked.as_array().expect("lines")) {
            for row in &rows {
                let line = if excerpt.side == "old" {
                    row.old
                } else {
                    row.new
                };
                let Some(line) = line else { continue };
                let web = { lines.as_array().expect("marks").iter() }
                    .find(|one| one["line"] == line)
                    .map_or(json!([]), |one| one["markers"].clone());
                assert_eq!(json!(markers(&stop, excerpt, row)), web, "{line}");
            }
        }
    }

    #[test]
    fn a_watched_run_ends_with_a_guide_a_failure_or_nothing() {
        let mut watch = Watch {
            previous_written: Some("a".to_owned()),
            previous_failed: Some("x".to_owned()),
            since: 0,
            saw_running: false,
        };
        let old = answer(json!({"guide": {"generatedAt": "a"},
            "run": {"_tag": "Failed", "failedAt": "x", "detail": "old"}}));
        assert_eq!(watch.heard(&old, 1), Settled::Waiting);
        assert_eq!(watch.heard(&old, UNSEEN + 1), Settled::Gone);
        let running = answer(json!({"run": {"_tag": "Running", "headSha": "h"}}));
        assert_eq!(watch.heard(&running, 2), Settled::Waiting);
        assert_eq!(watch.heard(&old, 3), Settled::Gone);
        let new = answer(json!({"guide": {"generatedAt": "b"}}));
        assert_eq!(watch.heard(&new, 3), Settled::Ready);
        let failed = answer(json!({"run": {"_tag": "Failed", "failedAt": "y", "detail": "no"}}));
        assert_eq!(watch.heard(&failed, 3), Settled::Failed("no".to_owned()));
    }
}
