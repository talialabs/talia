//! Made-up threads for the pill over the message field (`scenes.rs`).

use std::sync::Arc;

use talia_native_client::details_card::tasks::{Progress, Step};
use talia_native_client::thread::task_line::TaskLine;
use talia_native_client::thread::{Item, Kind, RunStatus, Status, ToolKind};

use crate::app::App;
use crate::app::pill::About;
use crate::app::right::Surface;
use crate::scenes::{NOW, Scene, item, tool};
use crate::subagent_scenes;

pub const ALL: &[(&str, Scene)] = &[
    ("pill-work", |app| work(app, false, false)),
    ("pill-work-open", |app| work(app, false, true)),
    ("pill-work-open-dark", |app| work(app, true, true)),
    ("pill-changed", |app| changed(app)),
];

/// A turn at work with a command, a list of tasks, changed files and subagents.
fn work(app: &mut App, dark: bool, open: bool) {
    subagent_scenes::panel(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.close_surface(&Surface::Subagents.id());
    let mut view = main.view.clone();
    if let Some(thread) = &mut view.thread {
        let thread = Arc::make_mut(thread);
        let mut edit = tool(ToolKind::Edit, "Edited", "/work/lighthouse/src/lamp.rs");
        edit.lines = Some((22, 4));
        let mut items: Vec<Arc<Item>> = thread.items.to_vec();
        items.push(item("edit", "r1", Status::Done, Kind::Tool(edit)));
        let command = "cargo test --package lamp -- --nocapture turning";
        let command = tool(ToolKind::Command, "Ran command", command);
        items.push(item("command", "r1", Status::Running, Kind::Tool(command)));
        thread.items = items.into();
        let steps = [
            ("Read the logbook", Progress::Completed),
            ("Paint the door", Progress::Running),
            ("Trim the wick", Progress::Pending),
        ];
        let steps = steps.into_iter().zip(1..).map(|((text, status), at)| Step {
            id: format!("s{at}"),
            text: text.into(),
            status,
            duration_ms: None,
        });
        thread.task_line = Some(TaskLine {
            plan: "plan-1".into(),
            steps: steps.collect::<Vec<_>>().into(),
            settled: false,
        });
    }
    main.show_at_once(view);
    if open {
        main.turn_pill(About::Work);
    }
}

/// That turn has just ended.
fn changed(app: &mut App) {
    work(app, false, false);
    let Some(main) = app.main_mut() else {
        return;
    };
    let mut view = main.view.clone();
    if let Some(thread) = &mut view.thread {
        let thread = Arc::make_mut(thread);
        let mut runs = thread.runs.to_vec();
        for run in &mut runs {
            run.status = RunStatus::Completed;
            run.completed = Some(NOW - 1_000);
        }
        thread.runs = runs.into();
    }
    main.show_at_once(view);
}
