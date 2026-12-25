//! The report box in each of its states, with made-up reports.

use serde_json::{Value, json};
use talia_native_client::report_box::{Around, prompt};
use talia_native_client::requests::Reply;
use talia_native_client::thread::{RunStatus, Status, ThreadView};

use crate::app::{App, Main};
use crate::scenes::{self, Scene, answer, item, thread_of, user};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("report-button", |app| tools(app, false)),
    ("report-writing", |app| writing(app, false)),
    ("report-writing-dark", |app| writing(app, true)),
    ("report-working", |app| working(app, false)),
    ("report-working-dark", |app| working(app, true)),
    ("report-ready", |app| ready(app, false)),
    ("report-ready-dark", |app| ready(app, true)),
    ("report-blocked", |app| blocked(app, false)),
    ("report-blocked-dark", |app| blocked(app, true)),
    ("report-asks", |app| asks(app, false)),
    ("report-asks-dark", |app| asks(app, true)),
    ("report-filed", |app| filed(app, false)),
    ("report-filed-dark", |app| filed(app, true)),
    ("report-greedy", |app| greedy(app)),
    ("report-failed", |app| failed(app, false)),
    ("report-terminal", |app| under(app, "terminal-split")),
    ("report-beside", |app| under(app, "beside-two")),
    ("report-browser", |app| under(app, "browser")),
];

/// The thread of the report that is ready.
pub const READY: &str = "report-box:1";
const WORDS: &str = "The send button stays grey when I paste a picture and write nothing.";

fn tools(app: &mut App, dark: bool) {
    let name = if dark { "dark" } else { "light" };
    scene(app, name);
}

fn scene(app: &mut App, name: &str) {
    if let Some((_, scene)) = scenes::ALL.iter().find(|(one, _)| *one == name) {
        scene(app);
    }
}

/// What an agent ended with.
#[must_use]
pub fn said(happened: &str) -> String {
    let fields = json!({"kind": "wrong", "place": "Mac app",
        "title": "The send button stays grey after a picture was pasted",
        "happened": format!("{happened}\n\nIt should turn dark, as it does after a word."),
        "steps": "1. Open a thread.\n2. Paste a picture and write nothing.",
        "more": "A thread was in front, beside a terminal.", "same_as": null});
    format!("```json\n{fields}\n```")
}

/// The message that began the thread of a report.
#[must_use]
pub fn asked() -> String {
    let around = Around {
        app: Some("0.1.0-rehearsal.24".into()),
        screen: "a thread".into(),
        source: false,
    };
    let look = json!({"version": "0.1.0-rehearsal.24", "system": "macos aarch64", "issues": []});
    prompt(WORDS, &around, &look)
}

fn report(main: &mut Main, thread: &str, said: Option<&str>, checked: Option<Value>) {
    let mut items = vec![user("ask", "r1", &asked())];
    items.extend(said.map(|said| answer("said", "r1", said)));
    let status = match said {
        Some(_) => RunStatus::Completed,
        None => RunStatus::Running,
    };
    main.show_report_thread_of(thread, thread_of(items, &[("r1", status)]));
    if let Some(checked) = checked {
        main.show_checked(thread, Ok(checked));
    }
}

/// What the server answers about a text.
#[must_use]
pub fn checked(private: &[&str], doubtful: &[&str]) -> Value {
    json!({"private": private, "doubtful": doubtful, "problem": null, "sent": false, "issue": null})
}

/// The thread of a report later on: what was said in which turn, and how each ended.
#[must_use]
pub fn later(said: &[(&str, &str)], runs: &[(&str, RunStatus)]) -> ThreadView {
    let said = { said.iter().enumerate() }.map(|(at, (run, words))| match at {
        // As in the scenes: a line keeps its id.
        0 => answer("said", run, words),
        _ => answer(&format!("said-{at}"), run, words),
    });
    let items = [user("ask", "r1", &asked())].into_iter().chain(said);
    thread_of(items.collect(), runs)
}

fn open(app: &mut App, dark: bool, then: impl FnOnce(&mut Main)) {
    tools(app, dark);
    if let Some(main) = app.main_mut() {
        then(main);
        main.open_report_box();
    }
}

fn writing(app: &mut App, dark: bool) {
    open(app, dark, |main| {
        report(main, "report-box:2", None, None);
        main.write_report(WORDS);
    });
    scenes::attach_picture_to(app, talia_native_client::report_box::WRITING);
}

fn working(app: &mut App, dark: bool) {
    open(app, dark, |main| report(main, READY, None, None));
    if let Some(main) = app.main_mut() {
        main.show_report_of(Some(READY.to_owned()));
    }
}

/// A draft with nothing in the way.
pub fn ready(app: &mut App, dark: bool) {
    let happened = "The send button stays grey after a picture was pasted. The picture shows a \
        message field with one small picture and no words.";
    open(app, dark, |main| {
        report(main, READY, Some(&said(happened)), None)
    });
    looked_at(app, checked(&[], &[]));
}

/// The server has answered about the text that is open.
fn looked_at(app: &mut App, found: Value) {
    if let Some(main) = app.main_mut() {
        main.show_checked(READY, Ok(found));
    }
}

fn blocked(app: &mut App, dark: bool) {
    let happened = "The send button stays grey in the thread of Rocket Launchpad. Zorblatt sees it \
        too, and so does ada@hooli.example.";
    let found = checked(&["Rocket Launchpad", "ada@hooli.example"], &["Zorblatt"]);
    open(app, dark, |main| {
        report(main, READY, Some(&said(happened)), None)
    });
    looked_at(app, found);
}

fn asks(app: &mut App, dark: bool) {
    let said = "```json\n{\"question\": \"Which button stayed grey: the one that sends, or the one \
        that attaches a file?\"}\n```";
    open(app, dark, |main| report(main, READY, Some(said), None));
}

fn filed(app: &mut App, dark: bool) {
    let mut there = checked(&[], &[]);
    there["sent"] = true.into();
    there["issue"] = "https://github.example/talialabs/talia/issues/61".into();
    open(app, dark, |main| {
        report(main, READY, Some(&said("It stays grey.")), Some(there))
    });
    if let Some(main) = app.main_mut() {
        main.show_report_of(Some(READY.to_owned()));
    }
}

/// Its agent wants to run a command.
fn greedy(app: &mut App) {
    tools(app, false);
    let kind = scenes::asks_to(
        "delete",
        "command",
        "gh issue create",
        scenes::waiting(Reply::LiveFeedback),
    );
    let items = vec![
        user("ask", "r1", &asked()),
        item("delete", "r1", Status::Running, kind),
    ];
    if let Some(main) = app.main_mut() {
        main.show_report_thread_of(READY, thread_of(items, &[("r1", RunStatus::Running)]));
    }
}

fn failed(app: &mut App, dark: bool) {
    open(app, dark, |main| {
        main.write_report(WORDS);
        main.show_report_error("Not sent. Writing a report needs Claude on this server.");
    });
}

/// The button, with a draft that waits, over what else can lie in the corner.
fn under(app: &mut App, name: &str) {
    scene(app, name);
    if let Some(main) = app.main_mut() {
        report(
            main,
            READY,
            Some(&said("It stays grey.")),
            Some(checked(&[], &[])),
        );
    }
}
