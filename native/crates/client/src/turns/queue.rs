//! The messages that wait for their turn: the commands of the web app's queue.

use serde_json::{Value, json};

/// The web app shows this many, or two and a button for the rest.
pub const VISIBLE_ROWS: usize = 3;

/// Starts a turn with this message, when nothing runs (`queued-run.start`).
#[must_use]
pub fn start(command: &str, thread: &str, run: &str) -> Value {
    json!({"type": "queued-run.start", "commandId": command, "threadId": thread, "runId": run})
}

/// Puts `run` before `before`, or at the end.
#[must_use]
pub fn reorder(command: &str, thread: &str, run: &str, before: Option<&str>) -> Value {
    json!({"type": "queued-run.reorder", "commandId": command, "threadId": thread, "runId": run,
        "beforeRunId": before})
}

/// Gives the message other words. `files`, when its files are to change, is all it carries from
/// now on: left out, the message keeps what it has.
#[must_use]
pub fn edit(command: &str, thread: &str, run: &str, text: &str, files: Option<Value>) -> Value {
    let mut edit = json!({"type": "queued-run.edit", "commandId": command, "threadId": thread,
        "runId": run, "text": text});
    if let Some(files) = files {
        edit["attachments"] = files;
    }
    edit
}

/// Where a move takes the run at `index` of the queue (`queuedRunMoves`): the run it goes before,
/// or `None` for the end. `None` as a whole when it cannot go that way.
#[must_use]
pub fn moved<'a>(queue: &[&'a str], index: usize, down: bool) -> Option<Option<&'a str>> {
    if queue.len() < 2 || index >= queue.len() {
        return None;
    }
    if down {
        (index + 1 < queue.len()).then(|| queue.get(index + 2).copied())
    } else {
        index.checked_sub(1).map(|above| queue.get(above).copied())
    }
}

/// Where the run at `from` goes when it is dropped at place `to`: the run it goes before, or
/// `None` for the end. `None` as a whole when it stays.
#[must_use]
pub fn dropped<'a>(queue: &[&'a str], from: usize, to: usize) -> Option<Option<&'a str>> {
    if from >= queue.len() || to >= queue.len() || from == to {
        return None;
    }
    // Going down, the runs up to `to` each move one place up.
    let before = if to > from { to + 1 } else { to };
    Some(queue.get(before).copied())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_move_names_the_run_it_goes_before() {
        let queue = ["a", "b", "c"];
        assert_eq!(moved(&queue, 0, false), None);
        assert_eq!(moved(&queue, 1, false), Some(Some("a")));
        assert_eq!(moved(&queue, 0, true), Some(Some("c")));
        assert_eq!(moved(&queue, 1, true), Some(None));
        assert_eq!(moved(&queue, 2, true), None);
        assert_eq!(moved(&["a"], 0, true), None);
    }

    #[test]
    fn a_dropped_run_names_the_run_it_goes_before() {
        let queue = ["a", "b", "c", "d"];
        assert_eq!(dropped(&queue, 0, 2), Some(Some("d")));
        assert_eq!(dropped(&queue, 0, 3), Some(None));
        assert_eq!(dropped(&queue, 3, 1), Some(Some("b")));
        assert_eq!(dropped(&queue, 2, 2), None);
        assert_eq!(dropped(&queue, 4, 0), None);
    }
}
