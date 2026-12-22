//! Changed files, their diffs, commits and pull requests: the requests, and what their answers mean.
//! What the turns of a thread changed comes from its checkpoints: upstream's
//! `deriveThreadCheckpointSummaries` and `changedFileTotals`.

use serde::Deserialize;

use crate::time::{Millis, optional};

/// What the server says of one snapshot of the files, of which only the counts are read.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Checkpoint {
    pub id: String,
    pub run_id: Option<String>,
    /// Which turn of the thread it follows.
    pub app_run_ordinal: Option<u32>,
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
        })
    };
    checkpoints.iter().filter_map(turn).collect()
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
}
