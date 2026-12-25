//! What a call is headed with, worded as in the web app: by how far it got.

use std::borrow::Cow;

use crate::thread::{Status, Tool, ToolKind};

/// No row is so wide that it shows more of a command.
const LONGEST: usize = 1_024;

/// How far a call got, as the web app tells the states apart.
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Running,
    Completed,
    Failed,
    Declined,
    Stopped,
}

fn state(tool: &Tool, status: Status) -> State {
    match status {
        Status::Running => State::Running,
        Status::Cancelled if tool.declined => State::Declined,
        Status::Cancelled => State::Stopped,
        Status::Failed => State::Failed,
        Status::Done if tool.exit_code.is_some_and(|code| code != 0) => State::Failed,
        Status::Done => State::Completed,
    }
}

/// The lines of a command after each other, as a web page shows them on one line. The open row has
/// them as they are, and all of them.
fn one_line(command: &str) -> Cow<'_, str> {
    let command = command.trim();
    if command.len() <= LONGEST && !command.contains(['\n', '\r', '\t']) {
        return command.into();
    }
    let start = &command[..command.floor_char_boundary(LONGEST)];
    let words: Vec<&str> = start.split_whitespace().collect();
    words.join(" ").into()
}

/// The words of a call's row and what stands after them. A call that waits for approval still runs:
/// it must not read as if it had run.
#[must_use]
pub fn heading(tool: &Tool, status: Status) -> (Cow<'_, str>, Cow<'_, str>) {
    let state = state(tool, status);
    let subject = match tool.kind {
        ToolKind::Command => one_line(&tool.subject),
        _ => tool.subject.lines().next().unwrap_or_default().into(),
    };
    match tool.kind {
        ToolKind::Command if !tool.description.is_empty() => {
            let what = &tool.description;
            let words = match state {
                State::Running => format!("Running · {what}").into(),
                State::Completed => Cow::Borrowed(what.as_str()),
                State::Failed => format!("Failed · {what}").into(),
                State::Declined => format!("Declined · {what}").into(),
                State::Stopped => format!("Stopped · {what}").into(),
            };
            (words, "".into())
        }
        ToolKind::Command => {
            let words = match state {
                State::Running => "Running command",
                State::Completed => "Ran command",
                State::Failed => "Failed command",
                State::Declined => "Declined command",
                State::Stopped => "Stopped command",
            };
            (words.into(), subject)
        }
        ToolKind::Edit => {
            let words = match state {
                State::Running => "Editing",
                State::Completed => "Edited",
                State::Failed => "Failed to edit",
                State::Declined => "Declined ·",
                State::Stopped => "Stopped ·",
            };
            (words.into(), subject)
        }
        _ => (Cow::Borrowed(tool.title.as_str()), subject),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(description: &str) -> Tool {
        Tool {
            kind: ToolKind::Command,
            title: "Ran command".into(),
            subject: "rm -r old\necho gone".into(),
            output: String::new(),
            lines: None,
            exit_code: None,
            args: Vec::new(),
            omitted: true,
            description: description.into(),
            declined: false,
            pictures: 0,
            viewed: None,
            changes: Vec::new(),
            found: Vec::new(),
            own: None,
            other: None,
        }
    }

    fn words(tool: &Tool, status: Status) -> (String, String) {
        let (words, subject) = heading(tool, status);
        (words.into_owned(), subject.into_owned())
    }

    #[test]
    fn a_command_is_said_to_have_run_only_once_it_did() {
        let mut tool = command("");
        let said = |tool: &Tool, status| words(tool, status).0;
        assert_eq!(said(&tool, Status::Running), "Running command");
        assert_eq!(said(&tool, Status::Cancelled), "Stopped command");
        assert_eq!(said(&tool, Status::Done), "Ran command");
        assert_eq!(words(&tool, Status::Done).1, "rm -r old echo gone");
        tool.declined = true;
        assert_eq!(said(&tool, Status::Cancelled), "Declined command");
        tool.exit_code = Some(1);
        assert_eq!(said(&tool, Status::Done), "Failed command");
    }

    #[test]
    fn a_description_stands_for_the_command() {
        let tool = command("Remove the old files");
        assert_eq!(
            words(&tool, Status::Running),
            ("Running · Remove the old files".into(), String::new())
        );
        assert_eq!(words(&tool, Status::Done).0, "Remove the old files");
    }
}
