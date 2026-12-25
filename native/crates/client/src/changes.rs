//! Changed files, their diffs, commits and pull requests: the requests, and what their answers mean.
//! What the turns of a thread changed comes from its checkpoints: upstream's
//! `deriveThreadCheckpointSummaries` and `changedFileTotals`.

pub mod base;
pub mod commits;
pub mod repositories;
pub mod tool;
pub mod tree;

use std::cmp::Ordering;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::time::{Millis, optional};

/// `CHECKPOINT_DIFF_TRUNCATED_MARKER`: the server ends a patch it has cut with this.
const TRUNCATED: &str = "\n\n[truncated]";

/// What the server says of one snapshot of the files, of which only the counts are read.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Checkpoint {
    pub id: String,
    pub run_id: Option<String>,
    /// Which turn of the thread it follows.
    pub app_run_ordinal: Option<u32>,
    pub scope_id: String,
    pub ordinal_within_scope: u32,
    pub conversation_only: Option<bool>,
    /// `ready`, `missing`, `error` or `stale`.
    pub status: String,
    /// Only the first ones when `files_total` is there.
    pub files: Vec<CheckpointFile>,
    pub files_total: Option<Totals>,
    pub captured_at: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct CheckpointFile {
    pub path: String,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Totals {
    pub count: u64,
    pub additions: u64,
    pub deletions: u64,
}

/// What a turn left behind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Turn {
    pub run: String,
    /// The `checkpointTurnCount` that a diff of this turn is asked with.
    pub ordinal: u32,
    /// Only then there is a diff to read.
    pub ready: bool,
    pub totals: Totals,
    pub completed: Option<Millis>,
    /// The paths it changed; only the first ones when `cut`.
    pub files: Vec<String>,
    pub cut: bool,
}

/// The turns with a checkpoint, in the order the server has them. A revert keeps the checkpoints of
/// the turns it discarded, marked stale.
#[must_use]
pub fn turns(checkpoints: &[Checkpoint]) -> Vec<Turn> {
    let turn = |checkpoint: &Checkpoint| {
        if checkpoint.status == "stale" {
            return None;
        }
        Some(Turn {
            run: checkpoint.run_id.clone()?,
            ordinal: checkpoint.app_run_ordinal?,
            ready: checkpoint.status == "ready",
            totals: checkpoint.files_total.unwrap_or_else(|| {
                let files = &checkpoint.files;
                Totals {
                    count: files.len() as u64,
                    additions: files.iter().map(|file| file.additions).sum(),
                    deletions: files.iter().map(|file| file.deletions).sum(),
                }
            }),
            completed: optional(checkpoint.captured_at.as_ref()),
            files: checkpoint
                .files
                .iter()
                .map(|file| file.path.clone())
                .collect(),
            cut: checkpoint.files_total.is_some(),
        })
    };
    checkpoints.iter().filter_map(turn).collect()
}

/// The newest turn that changed the file a link names, and its path there
/// (`findLatestTurnChangingFile`). A bare name stands for the one changed file that ends with it; an
/// unclear or cut list ends the search.
#[must_use]
pub fn latest_changing<'a>(turns: &'a [Turn], written: &str) -> Option<(&'a Turn, &'a str)> {
    let mut path = written;
    while let Some(rest) = path.strip_prefix("./") {
        path = rest.trim_start_matches("./");
    }
    let trimmed = path.trim();
    let bare = !matches!(trimmed, "" | "." | "..") && !trimmed.contains(['/', '\\']);
    let suffix = format!("/{path}");
    for turn in turns.iter().rev() {
        let mut found: Vec<&str> = { turn.files.iter() }
            .map(String::as_str)
            .filter(|changed| *changed == path)
            .take(1)
            .collect();
        if found.is_empty() && bare {
            found = { turn.files.iter() }
                .map(String::as_str)
                .filter(|changed| changed.ends_with(&suffix))
                .collect();
            found.sort_unstable();
            found.dedup();
        }
        match found.as_slice() {
            [one] if *one == path || !turn.cut => return Some((turn, one)),
            [] if !turn.cut => {}
            _ => return None,
        }
    }
    None
}

/// The lines a turn changed, as its fold says them (`sumCheckpointLineStat`): of the last ready
/// checkpoint of the run, if that lists any file.
#[must_use]
pub fn lines(turns: &[Turn], run: &str) -> Option<(u64, u64)> {
    let turn = { turns.iter() }
        .rfind(|turn| turn.ready && turn.run == run)
        .filter(|turn| turn.totals.count > 0)?;
    Some((turn.totals.additions, turn.totals.deletions))
}

/// Which changes of a checkout a diff is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Against {
    /// The branch against the one it started from, with what is not committed.
    Base,
    /// What is not committed.
    Head,
    /// One commit against the one before it.
    Commit,
}

impl Against {
    fn kind(self) -> &'static str {
        match self {
            Self::Base => "branch-range",
            Self::Head => "working-tree",
            Self::Commit => "commit",
        }
    }
}

/// The files a diff lists, without their patches.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Preview {
    /// What it is counted against.
    pub base: Option<String>,
    /// The branch that is counted, where the server names it.
    pub head: Option<String>,
    /// The subject of the commit, where one commit is shown.
    pub subject: Option<String>,
    /// Where the branch left the base.
    pub merge_base: Option<String>,
    /// In the order the web app lists them.
    pub files: Vec<Changed>,
    /// Some of it is left out.
    pub truncated: bool,
    /// The server has nothing to read here: the folder is gone, or no repository any more.
    pub absent: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Changed {
    pub path: String,
    pub previous_path: Option<String>,
    /// `change`, `rename-pure`, `rename-changed`, `new` or `deleted`.
    pub change_type: Option<String>,
    pub additions: u64,
    pub deletions: u64,
}

/// `review.getDiffPreview` of a folder, for the list of its files. A [`Against::Commit`] is named by
/// its `commitSha`, which the caller adds.
#[must_use]
pub fn preview(cwd: &str, against: Against, ignore_whitespace: bool) -> Value {
    let mut payload = json!({
        "cwd": cwd, "ignoreWhitespace": ignore_whitespace, "metadataOnly": true,
    });
    if against != Against::Commit {
        payload["sourceKind"] = json!(against.kind());
    }
    payload
}

#[must_use]
pub fn read_preview(answer: &Value, against: Against) -> Option<Preview> {
    let sources = answer.get("sources")?.as_array()?;
    if sources.is_empty() {
        return Some(Preview {
            absent: true,
            ..Preview::default()
        });
    }
    let source = { sources.iter() }.find(|source| source["kind"] == against.kind())?;
    let text = |key: &str| source[key].as_str().map(str::to_owned);
    let mut files: Vec<Changed> = serde_json::from_value(source.get("files")?.clone()).ok()?;
    files.sort_by(|a, b| by_path(&a.path, &b.path));
    Some(Preview {
        base: text("baseRef"),
        head: text("headRef"),
        subject: text("commitSubject"),
        merge_base: text("mergeBase"),
        files,
        truncated: source["truncated"] == true,
        absent: false,
    })
}

/// `review.getDiffPreview` of one file of a [`preview`], for its patch.
#[must_use]
pub fn file(
    cwd: &str,
    against: Against,
    of: &Preview,
    file: &Changed,
    ignore_whitespace: bool,
) -> Value {
    let mut one = json!({
        "path": file.path, "previousPath": file.previous_path, "sourceKind": against.kind(),
    });
    if let Some(change) = &file.change_type {
        one["changeType"] = json!(change);
    }
    let mut payload = json!({"cwd": cwd, "ignoreWhitespace": ignore_whitespace, "file": one});
    // Of a commit the list's head is the commit itself, and its base is the one before it.
    if against == Against::Commit {
        payload["commitSha"] = json!(of.head);
        return payload;
    }
    if let Some(base) = &of.base {
        payload["baseRef"] = json!(base);
    }
    if let Some(base) = &of.merge_base {
        payload["mergeBase"] = json!(base);
    }
    payload
}

pub const CONTENTS: &str = "review.getDiffFileContents";

/// What [`CONTENTS`] is asked with, for both texts of a file of a [`preview`]: how it changed, and
/// its old and its new path.
#[must_use]
pub fn contents(
    cwd: &str,
    against: Against,
    of: &Preview,
    (change, old, new): (&str, &str, &str),
) -> Value {
    json!({
        "cwd": cwd, "sourceKind": against.kind(), "changeType": change,
        "baseRef": of.base, "headRef": of.head, "oldPath": old, "newPath": new,
    })
}

/// The patch a [`file`] was answered with, as git writes one. Every kind of source is answered,
/// and the one asked for has it.
#[must_use]
pub fn read_file(answer: &Value, against: Against) -> Option<&str> {
    let sources = answer.get("sources")?.as_array()?;
    let source = { sources.iter() }.find(|source| source["kind"] == against.kind())?;
    source["diff"].as_str()
}

/// Whether the server cut that patch short, at a mebibyte.
#[must_use]
pub fn file_is_cut(answer: &Value, against: Against) -> bool {
    let sources = answer["sources"].as_array();
    let source = sources
        .and_then(|sources| { sources.iter() }.find(|source| source["kind"] == against.kind()));
    source.is_some_and(|source| source["truncated"] == true)
}

/// `orchestration.getTurnDiff` of what one turn changed.
#[must_use]
pub fn turn(thread: &str, ordinal: u32, ignore_whitespace: bool) -> Value {
    json!({
        "threadId": thread, "fromTurnCount": ordinal.saturating_sub(1), "toTurnCount": ordinal,
        "ignoreWhitespace": ignore_whitespace,
    })
}

/// The patch of all files the turn changed, and whether the server cut it short.
#[must_use]
pub fn read_turn(answer: &Value) -> Option<(&str, bool)> {
    let patch = answer.get("diff")?.as_str()?;
    let whole = patch.strip_suffix(TRUNCATED);
    Some((whole.unwrap_or(patch), whole.is_some()))
}

/// Paths as the web app orders them: numbers by their value, letters without regard to case.
#[must_use]
pub fn by_path(a: &str, b: &str) -> Ordering {
    let (mut left, mut right) = (a.chars().peekable(), b.chars().peekable());
    loop {
        let (Some(&x), Some(&y)) = (left.peek(), right.peek()) else {
            return left.peek().cmp(&right.peek()).then_with(|| a.cmp(b));
        };
        let order = if x.is_ascii_digit() && y.is_ascii_digit() {
            let number = |chars: &mut std::iter::Peekable<std::str::Chars<'_>>| {
                let mut digits = String::new();
                while let Some(digit) = chars.next_if(char::is_ascii_digit) {
                    digits.push(digit);
                }
                let digits = digits.trim_start_matches('0').to_owned();
                (digits.len(), digits)
            };
            number(&mut left).cmp(&number(&mut right))
        } else {
            left.next();
            right.next();
            x.to_lowercase().cmp(y.to_lowercase())
        };
        if order != Ordering::Equal {
            return order;
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn read(value: serde_json::Value) -> Vec<Turn> {
        turns(&serde_json::from_value::<Vec<Checkpoint>>(value).unwrap())
    }

    #[test]
    fn a_turn_counts_the_lines_of_its_last_ready_checkpoint() {
        let turns = read(json!([
            {"id": "base", "runId": null, "appRunOrdinal": null, "status": "ready", "files": []},
            {"id": "a", "runId": "one", "appRunOrdinal": 1, "status": "ready",
             "files": [{"path": "a", "kind": "update", "additions": 2, "deletions": 1},
                       {"path": "b", "kind": "add", "additions": 5, "deletions": 0}]},
            // Only some files are listed; the totals say what there is.
            {"id": "b", "runId": "two", "appRunOrdinal": 2, "status": "ready", "files": [],
             "filesTotal": {"count": 900, "additions": 9_000, "deletions": 12}},
            {"id": "c", "runId": "three", "appRunOrdinal": 3, "status": "stale",
             "files": [{"additions": 4, "deletions": 4}]},
            {"id": "d", "runId": "four", "appRunOrdinal": 4, "status": "missing",
             "files": [{"additions": 4, "deletions": 4}]},
            {"id": "e", "runId": "five", "appRunOrdinal": 5, "status": "ready", "files": []},
        ]));
        assert_eq!(lines(&turns, "one"), Some((7, 1)));
        assert_eq!(lines(&turns, "two"), Some((9_000, 12)));
        for none in ["three", "four", "five", "six"] {
            assert_eq!(lines(&turns, none), None, "{none}");
        }
        // A turn without a diff to read is still one of the list.
        assert_eq!(turns.len(), 4);
    }

    #[test]
    fn a_diff_is_listed_first_and_each_file_asked_for_by_itself() {
        let answer = json!({"sources": [
            {"kind": "working-tree", "baseRef": "HEAD", "files": []},
            {"kind": "branch-range", "baseRef": "main", "mergeBase": "abc", "truncated": false,
             "diff": "", "files": [
                {"path": "src/b10.rs", "previousPath": null, "changeType": "new",
                 "additions": 9, "deletions": 0},
                {"path": "src/B2.rs", "previousPath": "old.rs", "changeType": "rename-changed",
                 "additions": 1, "deletions": 1},
            ]},
        ]});
        let listed = read_preview(&answer, Against::Base).unwrap();
        let paths: Vec<&str> = listed.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["src/B2.rs", "src/b10.rs"]);
        assert_eq!(
            preview("/p", Against::Head, true),
            json!({"cwd": "/p", "ignoreWhitespace": true, "metadataOnly": true,
                   "sourceKind": "working-tree"})
        );
        assert_eq!(
            file("/p", Against::Base, &listed, &listed.files[0], false),
            json!({"cwd": "/p", "ignoreWhitespace": false, "baseRef": "main", "mergeBase": "abc",
                   "file": {"path": "src/B2.rs", "previousPath": "old.rs",
                            "sourceKind": "branch-range", "changeType": "rename-changed"}})
        );
        assert_eq!(
            read_file(
                &json!({"sources": [{"kind": "working-tree", "diff": ""},
                                    {"kind": "branch-range", "diff": "patch"}]}),
                Against::Base
            ),
            Some("patch")
        );
    }

    #[test]
    fn a_turn_is_asked_for_from_the_one_before_it() {
        assert_eq!(
            turn("t", 3, true),
            json!({"threadId": "t", "fromTurnCount": 2, "toTurnCount": 3, "ignoreWhitespace": true})
        );
        assert_eq!(read_turn(&json!({"diff": "patch"})), Some(("patch", false)));
        let cut = json!({"diff": "patch\n\n[truncated]"});
        assert_eq!(read_turn(&cut), Some(("patch", true)));
    }

    #[test]
    fn the_turn_of_a_linked_file_is_the_web_apps() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../tests/upstream/expected/turn_files.json"))
                .unwrap_or_default();
        let cases = cases.as_array().map(Vec::as_slice).unwrap_or_default();
        assert!(cases.len() > 50);
        for case in cases {
            let turns: Vec<Turn> = (case["turns"].as_array().into_iter().flatten())
                .enumerate()
                .map(|(index, turn)| Turn {
                    run: format!("r{index}"),
                    ordinal: u32::try_from(index).unwrap_or_default(),
                    ready: true,
                    totals: Totals::default(),
                    completed: None,
                    files: (turn["paths"].as_array().into_iter().flatten())
                        .filter_map(|path| path.as_str().map(str::to_owned))
                        .collect(),
                    cut: turn["cut"].as_bool().unwrap_or_default(),
                })
                .collect();
            let found = latest_changing(&turns, case["path"].as_str().unwrap_or_default());
            let found = found.map(|(turn, path)| serde_json::json!([turn.ordinal, path]));
            assert_eq!(found.unwrap_or_default(), case["found"], "{case}");
        }
    }
}
