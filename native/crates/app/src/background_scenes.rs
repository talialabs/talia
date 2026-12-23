//! Made-up work that goes on beside a thread (`scenes.rs`).

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::json;
use talia_native_client::background::{Halt, Piece, RunState, Task, Work};
use talia_native_client::output::{Detail, Fetch, Styled};
use talia_native_client::thread::{RunStatus, ThreadView};

use crate::app::App;
use crate::scenes::{NOW, answer, show, thread_of, user};

fn command(id: &str, status: &str, command: &str, ago: i64) -> Arc<Piece> {
    Arc::new(Piece {
        id: format!("item-{id}"),
        what: "command_execution".into(),
        status: status.into(),
        run: Some("r1".into()),
        native: Some(id.into()),
        command: Some(command.into()),
        started: Some(NOW - ago),
        ..Piece::default()
    })
}

fn thread(pieces: Vec<Arc<Piece>>, tasks: &[serde_json::Value]) -> ThreadView {
    let items = vec![
        user("ask", "r1", "Serve the logbook and watch the signal."),
        answer(
            "said",
            "r1",
            "Both run now. I will tell you what the log says.",
        ),
    ];
    let mut thread = thread_of(items, &[("r1", RunStatus::Completed)]);
    thread.work = Arc::new(Work {
        pieces,
        agents: vec![(
            "agent".into(),
            tasks
                .iter()
                .filter_map(|raw| Task::read(&serde_json::from_value(raw.clone()).ok()?))
                .collect(),
        )],
        active_agent: None,
        halts: Vec::new(),
        runs: vec![RunState {
            id: "r1".into(),
            ordinal: 1,
            status: "completed".into(),
        }],
    });
    thread
}

/// One command that still runs.
pub(crate) fn one(app: &mut App, dark: bool) {
    let piece = command("serve", "running", "pnpm dev --port 4000", 83_000);
    show(app, dark, thread(vec![piece], &[]));
}

/// A command that prints, and a monitor the agent reports.
fn two_work() -> ThreadView {
    let pieces = vec![
        command("serve", "running", "pnpm dev --port 4000", 83_000),
        command("watch", "completed", "tail -F signal.log", 41_000),
    ];
    let monitor = json!({"taskId": "watch", "kind": "monitor", "itemId": "item-watch",
        "description": "Watch the signal log", "command": "tail -F signal.log"});
    thread(pieces, &[monitor])
}

pub(crate) fn two(app: &mut App, dark: bool) {
    show(app, dark, two_work());
}

/// With their details open and the command's output there.
pub(crate) fn open(app: &mut App, dark: bool) {
    two(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let output = Styled {
        text: "> logbook@1.0.0 dev\nReady on http://localhost:4000\nGET /entries 200".into(),
        runs: Vec::new(),
    };
    let detail = Detail {
        fetch: Fetch::Ready,
        running: true,
        output,
        ..Detail::default()
    };
    main.view.details = Arc::new(HashMap::from([("item-serve".to_owned(), Arc::new(detail))]));
    main.toggle_background(false);
}

/// "Stop" was pressed and the server has not answered.
pub(crate) fn stopping(app: &mut App) {
    two(app, false);
    if let Some(main) = app.main_mut() {
        main.stop_background(NOW);
    }
}

/// A Stop the agent does not answer.
pub(crate) fn unanswered(app: &mut App) {
    let piece = command("serve", "running", "pnpm dev --port 4000", 83_000);
    let mut view = thread(vec![piece], &[]);
    let work = Arc::make_mut(&mut view.work);
    "running".clone_into(&mut work.runs[0].status);
    work.halts = vec![Halt {
        run: Some("r1".into()),
        unresponsive: true,
        asked: Some(NOW - 12_000),
        ..Halt::default()
    }];
    show(app, false, view);
}
