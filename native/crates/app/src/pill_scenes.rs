//! Made-up threads for the pill over the message field (`scenes.rs`).

use std::sync::Arc;

use serde_json::json;
use talia_native_client::changes;
use talia_native_client::details_card::tasks::{Progress, Step};
use talia_native_client::requests::Decision;
use talia_native_client::thread::task_line::TaskLine;
use talia_native_client::thread::{Item, Kind, RunStatus, Status, ToolKind};
use talia_native_client::wire::ApprovalOption;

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
    ("pill-question-below", |app| question_below(app, false)),
    ("pill-question-below-dark", |app| question_below(app, true)),
    ("pill-approval-others", others),
    ("approval-warning", |app| warned(app, false)),
    ("approval-warning-dark", |app| warned(app, true)),
    ("approval-warning-card", |app| warned_on_a_card(app, false)),
    ("approval-warning-card-dark", |app| {
        warned_on_a_card(app, true)
    }),
    ("pill-approved", |app| approved(app)),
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

/// A subagent asks a question, which is answered from here.
fn question_below(app: &mut App, dark: bool) {
    subagent_scenes::approvals(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let under = || Arc::new([("t1".into(), vec!["oil-thread".into()])].into());
    let shell = Arc::make_mut(&mut main.view.shell);
    shell.approving = Default::default();
    shell.questioning = under();
    main.toggle("question");
    let asked = json!({"id": "oil-question", "type": "user_input_request", "runId": "run",
        "nodeId": "node", "ordinal": 1, "status": "running", "requestId": "request-oil-question",
        "responseMode": "message", "questions": [{"id": "gauge", "header": "Gauge",
            "question": "The gauge and the stick disagree. Which one do I write down?",
            "multiSelect": false, "options": [
                {"label": "The gauge", "description": "It was set in spring"},
                {"label": "The stick", "description": "Wet up to the third mark"},
                {"label": "Both", "description": "With a note beside them"}]}]});
    let asked = json!({"kind": "snapshot", "snapshotSequence": 1, "projection": {
        "runs": [{"id": "run", "status": "waiting", "startedAt": "2026-12-21T11:58:00.000Z"}],
        "turnItems": [asked],
        "visibleTurnItems": [{"position": 0, "visibility": "local", "sourceThreadId": "t",
            "sourceItemId": "oil-question", "item": asked}],
        "runtimeRequests": [{"id": "request-oil-question", "kind": "user_input",
            "status": "pending", "createdAt": "2026-12-21T11:58:10.000Z",
            "responseCapability": {"type": "live"}}],
    }});
    subagent_scenes::heard(main, "oil-thread", &asked);
}

/// The menu of an approval's other answers.
fn others(app: &mut App) {
    crate::scenes::approval(app, false);
    if let Some(main) = app.main_mut() {
        main.card("delete", |card| card.more = true);
    }
}

/// An approval whose answers come from the agent's program, which warns of letting it through.
fn warned(app: &mut App, dark: bool) {
    crate::scenes::approval(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let option = |decision: &str, label: &str, warning: Option<&str>| ApprovalOption {
        decision: decision.into(),
        label: label.into(),
        warning: warning.map(Into::into),
        scope: None,
    };
    let every = "Every later command of this kind runs without a question.";
    let options = vec![
        option("decline", "Deny", None),
        option("accept", "Allow", Some("This deletes files for good.")),
        option("acceptForSession", "Allow for this session", Some(every)),
    ];
    let mut view = main.view.clone();
    let Some(thread) = view.thread.as_deref() else {
        return;
    };
    let mut thread = thread.clone();
    let mut items = thread.items.to_vec();
    for item in &mut items {
        if let Kind::Approval(approval) = &mut Arc::make_mut(item).kind
            && approval.waiting.pending
        {
            approval.options = Some(options.clone());
        }
    }
    thread.items = items.into();
    view.thread = Some(Arc::new(thread));
    main.show_at_once(view);
}

/// The same in the thread of a subagent that takes no messages: on a card, for there is no pill.
fn warned_on_a_card(app: &mut App, dark: bool) {
    warned(app, dark);
    let Some(main) = app.main_mut() else {
        return;
    };
    let mut view = main.view.clone();
    let shell = Arc::make_mut(&mut view.shell);
    if let Some(row) = shell.threads.iter_mut().find(|row| row.id == "t1") {
        Arc::make_mut(row).runs_under = Some("t2".into());
    }
    main.show_at_once(view);
}

/// The first of two approvals was answered a moment ago.
fn approved(app: &mut App) {
    subagent_scenes::approvals(app, false);
    let Some(main) = app.main_mut() else {
        return;
    };
    main.decide("request-oil-ask", Decision::Accept);
    let shell = Arc::make_mut(&mut main.view.shell);
    shell.approving = Arc::new([("t1".into(), vec!["aside".into()])].into());
    main.show_at_once(main.view.clone());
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
        thread.turns = vec![changes::Turn {
            run: "r1".into(),
            ordinal: 1,
            ready: true,
            totals: changes::Totals {
                count: 1,
                additions: 22,
                deletions: 4,
            },
            completed: Some(NOW - 1_000),
            files: vec!["src/lamp.rs".into()],
            cut: false,
        }]
        .into();
    }
    main.show_at_once(view);
}
