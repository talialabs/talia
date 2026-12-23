//! Pictures of subagents' rows, and of the thread of one that takes no messages.

use std::sync::Arc;

use talia_native_client::shell::Asking;
use talia_native_client::shell::Section;
use talia_native_client::thread::agent::{Agent, State};
use talia_native_client::thread::{Item, Kind, RunStatus, Status};

use crate::app::App;
use crate::scenes::{answer, item, show, thread_of, user};

fn agent(id: &str, title: &str, state: State, said: &str) -> Arc<Item> {
    let over = !state.is_live();
    let kind = Kind::Agent(Box::new(Agent {
        id: id.into(),
        thread: Some(format!("{id}-thread")),
        title: title.into(),
        result: if over { said.into() } else { String::new() },
        progress: if over { String::new() } else { said.into() },
        instance: "claudeAgent".into(),
        driver: "claudeAgent".into(),
        model: "claude-sonnet-5-5".into(),
        selection: None,
        turn: Some("turn".into()),
        state,
        interrupted: false,
    }));
    let status = match state {
        State::Failed => Status::Failed,
        _ if over => Status::Done,
        _ => Status::Running,
    };
    item(id, "r1", status, kind)
}

/// A turn that handed its work to five subagents, of which three are listed.
pub(crate) fn rows(app: &mut App, dark: bool) {
    let items = vec![
        user(
            "ask",
            "r1",
            "Check the lighthouse before the night: the lamp, the oil, the wick, the glass and the log.",
        ),
        answer(
            "first-words",
            "r1",
            "I'll have five of them looked at side by side.",
        ),
        agent(
            "lamp",
            "Check the lamp",
            State::Completed,
            "The lamp is **lit** and turns once in ten seconds.",
        ),
        agent(
            "oil",
            "Measure the oil",
            State::Running,
            "Reading the gauge of the tank",
        ),
        agent(
            "wick",
            "Trim the wick",
            State::Running,
            "Looking for the scissors",
        ),
        agent(
            "glass",
            "Wipe the glass",
            State::Failed,
            "The ladder to the gallery is gone.",
        ),
        agent(
            "log",
            "Read the log",
            State::Completed,
            "Nothing since Sunday.",
        ),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Running)]));
}

/// A subagent of the turn waits for an approval: the line over the message field says so.
pub(crate) fn asking(app: &mut App, dark: bool) {
    rows(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let shell = Arc::make_mut(&mut main.view.shell);
    if let Some(row) = shell.threads.iter_mut().find(|row| row.id == "t1") {
        Arc::make_mut(row).asking = Some(Asking {
            thread: "oil-thread".into(),
            title: "Measure the oil".into(),
            approval: true,
        });
    }
}

/// The thread of a subagent that the agent's own program runs.
pub(crate) fn child(app: &mut App, dark: bool) {
    let items = vec![
        user(
            "task",
            "r1",
            "Measure the oil in the tank and say how many nights it lasts.",
        ),
        answer(
            "said",
            "r1",
            "The tank holds 41 litres. At two litres a night that is twenty nights.",
        ),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    let Some(main) = app.main_mut() else {
        return;
    };
    let shell = Arc::make_mut(&mut main.view.shell);
    if let Some(row) = shell.threads.iter_mut().find(|row| row.id == "t1") {
        let row = Arc::make_mut(row);
        row.title = "Measure the oil".into();
        row.runs_under = Some("t2".into());
        row.listed = false;
        row.section = Section::Unlisted;
    }
}
