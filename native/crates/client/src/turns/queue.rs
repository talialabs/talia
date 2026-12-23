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

/// Gives the message other words. Its files stay: the command leaves them out.
#[must_use]
pub fn edit(command: &str, thread: &str, run: &str, text: &str) -> Value {
    json!({"type": "queued-run.edit", "commandId": command, "threadId": thread, "runId": run,
        "text": text})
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
}
