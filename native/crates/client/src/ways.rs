//! The other ways a message leaves the field: once its files are up, on to a new thread or to the
//! next one, and aside to be taken up again.

use serde_json::Value;

use crate::places::files::{File, Upload};
use crate::quotes;
use crate::thread::{RunStatus, RunTimes};

/// How far the files of a message are on their way to the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Files<'a> {
    Up,
    /// A message sent now waits for them.
    Going,
    /// This one did not arrive, so nothing goes until it is retried or removed.
    Failed(&'a str),
}

#[must_use]
pub fn files(attached: &[File]) -> Files<'_> {
    let mut state = Files::Up;
    for file in attached {
        match file.upload {
            Upload::Done(_) => {}
            Upload::UnderWay => state = Files::Going,
            Upload::Failed(_) => return Files::Failed(&file.name),
        }
    }
    state
}

/// The thread "send and go to the next" opens: the one under it, never round to the top.
#[must_use]
pub fn under<'a>(order: &'a [String], current: &str) -> Option<&'a str> {
    let at = order.iter().position(|id| id == current)?;
    order.get(at + 1).map(String::as_str)
}

/// How many prompts can be put aside.
pub const MOST_STASHED: usize = 100;
const SNIPPET: usize = 90;

/// The one line of a prompt that was put aside: its first words, or what it holds without any.
#[must_use]
pub fn snippet(text: &str, pictures: usize, attached: usize) -> String {
    let words = quotes::labelled(text);
    let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
    if words.is_empty() {
        let count = pictures + attached;
        let what = match (pictures > 0, attached > 0) {
            (true, true) => "attachment",
            (false, true) => "file",
            (true, false) => "image",
            (false, false) => return "(empty)".to_owned(),
        };
        let many = if count == 1 { "" } else { "s" };
        return format!("({count} {what}{many})");
    }
    match words.char_indices().nth(SNIPPET) {
        Some((end, _)) => format!("{}…", words[..end].trim_end()),
        None => words,
    }
}

/// What `orchestration.subscribePromptSuggestion` says: the run and the words the provider thinks
/// a person writes next, or nothing.
#[must_use]
pub fn suggested(value: &Value) -> Option<(String, String)> {
    let run = value["runId"].as_str()?;
    let text = value["text"].as_str()?;
    Some((run.to_owned(), text.to_owned()))
}

/// The suggested words, while their run is the last one that ran and it was completed
/// (`offeredPromptSuggestion`). A run that never started and one that was reverted do not count.
#[must_use]
pub fn offered<'a>(suggestion: &'a (String, String), runs: &[RunTimes]) -> Option<&'a str> {
    let kept = |run: &&RunTimes| !matches!(run.status, RunStatus::Held | RunStatus::RolledBack);
    let last = runs.iter().rev().find(kept)?;
    let (run, text) = suggestion;
    (last.id == *run && last.status == RunStatus::Completed).then_some(text)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_message_waits_for_files_on_their_way_and_not_for_failed_ones() {
        let mut up = File::new(1, "a.txt", b"a".to_vec());
        up.upload = Upload::Done("1".into());
        let mut going = File::new(2, "b.txt", b"b".to_vec());
        going.upload = Upload::UnderWay;
        let mut lost = File::new(3, "c.txt", b"c".to_vec());
        lost.upload = Upload::Failed("no".into());
        assert_eq!(files(&[]), Files::Up);
        assert_eq!(files(&[up.clone()]), Files::Up);
        assert_eq!(files(&[up.clone(), going.clone()]), Files::Going);
        assert_eq!(files(&[going, lost, up]), Files::Failed("c.txt"));
    }

    #[test]
    fn the_next_thread_is_the_one_under_it() {
        let order: Vec<String> = ["a", "b"].map(str::to_owned).to_vec();
        assert_eq!(under(&order, "a"), Some("b"));
        assert_eq!(under(&order, "b"), None);
        assert_eq!(under(&order, "new"), None);
    }

    #[test]
    fn a_stashed_prompt_is_one_line() {
        assert_eq!(snippet("  fix the\n\n lamp ", 0, 0), "fix the lamp");
        assert_eq!(snippet("", 2, 0), "(2 images)");
        assert_eq!(snippet("", 0, 1), "(1 file)");
        assert_eq!(snippet("", 1, 1), "(2 attachments)");
        assert_eq!(snippet("", 0, 0), "(empty)");
        let long = "é".repeat(100);
        assert_eq!(snippet(&long, 0, 0), format!("{}…", "é".repeat(90)));
    }

    #[test]
    fn a_suggestion_is_offered_after_its_own_run_only() {
        let run = |id: &str, status| RunTimes {
            id: id.to_owned(),
            status,
            started: None,
            completed: None,
            stop_asked: false,
            limited: false,
            retry_preparation: false,
            ended: false,
        };
        let next = suggested(&json!({"runId": "two", "text": "Run the tests"})).unwrap();
        let mut runs = vec![
            run("one", RunStatus::Completed),
            run("two", RunStatus::Completed),
        ];
        assert_eq!(offered(&next, &runs), Some("Run the tests"));
        runs.push(run("never", RunStatus::Held));
        runs.push(run("gone", RunStatus::RolledBack));
        assert_eq!(offered(&next, &runs), Some("Run the tests"));
        runs.push(run("three", RunStatus::Failed));
        assert_eq!(offered(&next, &runs), None);
        assert_eq!(offered(&next, &[run("two", RunStatus::Running)]), None);
        assert_eq!(suggested(&Value::Null), None);
    }
}
