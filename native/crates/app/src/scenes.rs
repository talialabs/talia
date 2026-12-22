//! Made-up data for pictures: `talia-native --snap out.png --scene tools`. Every screen gets one
//! here before it gets a server.

use std::sync::Arc;

use rune::TextEdit;
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::{ShellView, ThreadRow, ThreadState};
use talia_native_client::thread::{
    Item, Kind, Older, RunStatus, RunTimes, Status, ThreadView, Tool, ToolKind,
};
use talia_native_client::time::Millis;
use talia_native_client::vcs::Changes;
use talia_native_client::wire::ContextUsage;
use talia_native_client::{View, wire};

use crate::app::{App, Main, Pairing, Screen, Server};

/// 2026-12-21 12:00 UTC.
pub const NOW: Millis = 1_797_854_400_000;
const MINUTE: Millis = 60_000;

/// Fills the state of an app that has just started.
pub type Scene = fn(&mut App);

pub const ALL: &[(&str, Scene)] = &[
    ("light", |app| tools(app, false)),
    ("dark", |app| tools(app, true)),
    ("tools", |app| {
        let mut items = work("r1");
        items.push(answer(
            "answer",
            "r1",
            "The signal now starts at once. All 14 tests pass.",
        ));
        show(
            app,
            false,
            thread_of(items, &[("r1", RunStatus::Completed)]),
        );
        open(app, &["fold:first-words", "run-tests", "edit"]);
    }),
    ("streaming", |app| streaming(app, false)),
    ("streaming-dark", |app| streaming(app, true)),
    ("stopped", stopped),
    ("long", |app| long(app, 402)),
    ("very-long", |app| long(app, 5_000)),
    ("offline", |app| {
        tools(app, false);
        if let Some(main) = app.main_mut() {
            main.view.connection = Connection::Waiting {
                failures: 3,
                reason: "http://127.0.0.1:4773 cannot be reached: Connection refused".into(),
            };
            main.draft = TextEdit::new("Then also check the lamp");
            main.notice = Some("Not sent. Not connected.".into());
        }
    }),
    #[cfg(feature = "tooling")]
    ("live", live),
    ("empty", |app| {
        let thread = thread_of(Vec::new(), &[]);
        show(app, false, thread);
    }),
    ("pairing", |app| {
        app.dark = Some(false);
        app.screen = Screen::Pairing(Box::new(Pairing::refused(
            "http://127.0.0.1:4773/pair",
            "There is no code in this link. Paste the whole line after “Pairing URL:”.",
        )));
    }),
];

/// A real server, for the comparison with the web app (`native/looks`): the session of this home
/// folder, the thread `TALIA_LOOKS_THREAD` open, and the time stopped at `TALIA_LOOKS_NOW`
/// (milliseconds). Without that time it does nothing, so that drawing every scene never connects
/// to anyone's server.
#[cfg(feature = "tooling")]
fn live(app: &mut App) {
    let set = |name| std::env::var(name).ok();
    let Some(now) = set("TALIA_LOOKS_NOW").and_then(|now| now.parse().ok()) else {
        return;
    };
    app.stop_time(now);
    app.resume();
    if let (Some(main), Some(thread)) = (app.main_mut(), set("TALIA_LOOKS_THREAD")) {
        main.open_thread(&thread);
    }
}

fn show(app: &mut App, dark: bool, thread: ThreadView) {
    app.dark = Some(dark);
    app.now = NOW;
    let running = { thread.runs.last() }.is_some_and(|run| run.status == RunStatus::Running);
    let mut main = Main::new(Server::Scripted(Vec::new()));
    main.environment = "This machine".into();
    main.open_thread(&thread.id);
    main.show_at_once(View {
        connection: Connection::Connected { failures: 0 },
        shell: Arc::new(shell(running)),
        thread: Some(Arc::new(thread)),
        changes: Some(Changes {
            base: Some("main".into()),
            insertions: 42,
            deletions: 7,
        }),
    });
    app.screen = Screen::Main(Box::new(main));
}

fn open(app: &mut App, keys: &[&str]) {
    if let Some(main) = app.main_mut() {
        for key in keys {
            main.toggle(key);
        }
    }
}

fn shell(running: bool) -> ShellView {
    let row = |id: &str, title: &str, project: &str, state, minutes: Millis| {
        let mut row = ThreadRow::sample(id, title, project, state, NOW - minutes * MINUTE);
        row.branch = Some("feat/fog-signal".into());
        Arc::new(row)
    };
    let first = if running {
        ThreadState::Working
    } else {
        ThreadState::Idle
    };
    let settled = |id: &str, title: &str, project: &str, minutes| {
        let row = row(id, title, project, ThreadState::Idle, minutes);
        Arc::new((*row).clone().settled())
    };
    let project = |id: &str, title: &str| {
        Arc::new(wire::Project {
            id: id.into(),
            title: title.into(),
            workspace_root: String::new(),
        })
    };
    ShellView {
        projects: vec![project("p1", "Lighthouse"), project("p2", "Harbour map")],
        threads: vec![
            row("t1", "Fog signal starts too late", "Lighthouse", first, 0),
            row(
                "t2",
                "Draw the buoys from the new chart",
                "Harbour map",
                ThreadState::Working,
                4,
            ),
            row(
                "t3",
                "May I delete the old tide tables?",
                "Harbour map",
                ThreadState::NeedsApproval,
                12,
            ),
            row(
                "t4",
                "Lamp schedule for the winter",
                "Lighthouse",
                ThreadState::Completed,
                55,
            ),
            row(
                "t5",
                "Update the weather client",
                "Lighthouse",
                ThreadState::Failed,
                60 * 5,
            ),
            settled("t6", "Name the harbour lights", "Harbour map", 60 * 26),
            settled(
                "t7",
                "First sketch of the keeper's log",
                "Keeper log",
                60 * 80,
            ),
        ],
        loaded: true,
    }
}

fn thread_of(items: Vec<Arc<Item>>, runs: &[(&str, RunStatus)]) -> ThreadView {
    ThreadView {
        context: Some(ContextUsage {
            used_tokens: 61_000,
            max_tokens: Some(200_000),
        }),
        id: "t1".into(),
        items: items.into(),
        runs: runs
            .iter()
            .map(|(id, status)| RunTimes {
                id: (*id).into(),
                status: *status,
                started: Some(NOW - 83_000),
                completed: (*status != RunStatus::Running).then_some(NOW - 2_000),
            })
            .collect(),
        older: Older::None,
        loaded: true,
        problem: None,
    }
}

fn item(id: &str, run: &str, status: Status, kind: Kind) -> Arc<Item> {
    Arc::new(Item {
        id: id.into(),
        run: Some(run.into()),
        status,
        started: Some(NOW - 80_000),
        completed: Some(NOW - 10_000),
        kind,
    })
}

fn user(id: &str, run: &str, text: &str) -> Arc<Item> {
    let kind = Kind::User {
        text: text.into(),
        attachments: 0,
    };
    item(id, run, Status::Done, kind)
}

fn answer(id: &str, run: &str, text: &str) -> Arc<Item> {
    let kind = Kind::Assistant {
        text: text.into(),
        streaming: false,
    };
    item(id, run, Status::Done, kind)
}

fn tool(kind: ToolKind, title: &str, subject: &str) -> Tool {
    Tool {
        kind,
        title: title.into(),
        subject: subject.into(),
        output: String::new(),
        lines: None,
        exit_code: None,
    }
}

const FIXED: &str =
    "The signal waited for **two** readings below the limit, one minute apart, so it \
started a minute late. It now starts with the first reading and stops only after two clear ones:

```rust
fn next(self, metres: u32) -> Signal {
    match (self, metres < LIMIT) {
        (_, true) => Signal::Sounding { clear: 0 },
        (Signal::Sounding { clear: 0 }, false) => Signal::Sounding { clear: 1 },
        _ => Signal::Silent,
    }
}
```

What changed:

- `signal.rs` starts at once and keeps sounding through a short gap in the fog.
- The test `fog_that_flickers` now covers a gap of one reading.

| Reading | Before | Now |
| --- | --- | --- |
| 180 m | silent | sounding |
| 175 m | sounding | sounding |
| 900 m | silent | sounding |
| 950 m | silent | silent |

All 14 tests pass. The [manual](https://example.com/fog) asks for a start within 30 seconds, which \
this now meets.";

fn work(run: &str) -> Vec<Arc<Item>> {
    let done = Status::Done;
    let search = tool(ToolKind::Search, "Searched", "LIMIT|Sounding");
    let read = tool(ToolKind::Other, "Read", "src/signal.rs");
    let edit = Tool {
        lines: Some((9, 4)),
        output: "- if self.low_readings >= 2 {\n+ if metres < LIMIT {".into(),
        ..tool(ToolKind::Edit, "Edited", "src/signal.rs")
    };
    let failed = Tool {
        output: "thread 'fog_that_flickers' panicked at tests/signal.rs:41:\nassertion `left == right` failed\n  left: Silent\n right: Sounding { clear: 1 }".into(),
        exit_code: Some(101),
        ..tool(ToolKind::Command, "Ran command", "cargo test signal")
    };
    let passed = Tool {
        output: "running 14 tests\ntest result: ok. 14 passed; 0 failed; finished in 0.21s".into(),
        exit_code: Some(0),
        ..tool(ToolKind::Command, "Ran command", "cargo test")
    };
    vec![
        user(
            "ask",
            run,
            "The fog signal starts a minute too late when the fog comes in quickly. Can you find out why, and fix it?",
        ),
        answer(
            "first-words",
            run,
            "I'll look at how the signal decides when to start.",
        ),
        item(
            "thought",
            run,
            done,
            Kind::Reasoning {
                text: "Two readings are needed before it starts. They come once a minute.".into(),
                streaming: false,
            },
        ),
        item("search", run, done, Kind::Tool(search)),
        item("read", run, done, Kind::Tool(read)),
        item("edit", run, done, Kind::Tool(edit)),
        item("run-tests", run, Status::Failed, Kind::Tool(failed)),
        answer(
            "between",
            run,
            "One test expects a gap in the fog to keep the signal on. I'll keep that.",
        ),
        item("run-again", run, done, Kind::Tool(passed)),
    ]
}

fn tools(app: &mut App, dark: bool) {
    let mut items = work("r1");
    items.push(answer("answer", "r1", FIXED));
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
}

fn streaming(app: &mut App, dark: bool) {
    let mut items = work("r1");
    items.truncate(9);
    let half = FIXED.find("        _ => Signal").unwrap_or(FIXED.len());
    items.push(item(
        "answer",
        "r1",
        Status::Running,
        Kind::Assistant {
            text: FIXED[..half].into(),
            streaming: true,
        },
    ));
    show(app, dark, thread_of(items, &[("r1", RunStatus::Running)]));
}

fn stopped(app: &mut App) {
    let mut items = work("r1");
    items.truncate(6);
    let kind = Kind::Stopped("Stopped by user".into());
    items.push(item("stopped", "r1", Status::Done, kind));
    show(
        app,
        false,
        thread_of(items, &[("r1", RunStatus::Interrupted)]),
    );
}

/// `turns` turns, each a question, some work and one of three answers.
fn long(app: &mut App, turns: usize) {
    let answers = [
        FIXED,
        "Yes. The lamp turns once in ten seconds, and the lens has two panels, so a ship sees a flash every five.",
        "I found three places that read the tide table:\n\n1. `chart.rs` for the depth\n2. `log.rs` for the entry of the day\n3. `quay.rs` for the water at the steps\n\nOnly the last one rounds up.",
    ];
    let ids: Vec<String> = (0..turns).map(|turn| format!("r{turn}")).collect();
    let mut items = Vec::new();
    for (turn, run) in ids.iter().enumerate() {
        let question = format!("Question {} about the lighthouse", turn + 1);
        items.push(user(&format!("ask-{turn}"), run, &question));
        let work = tool(ToolKind::Command, "Ran command", "cargo test");
        items.push(item(
            &format!("work-{turn}"),
            run,
            Status::Done,
            Kind::Tool(work),
        ));
        items.push(answer(
            &format!("answer-{turn}"),
            run,
            answers[turn % answers.len()],
        ));
    }
    let runs: Vec<(&str, RunStatus)> = { ids.iter() }
        .map(|id| (id.as_str(), RunStatus::Completed))
        .collect();
    show(app, false, thread_of(items, &runs));
}
