//! Made-up threads with something that only the user can do (`scenes.rs`).

use std::collections::HashMap;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::background::{Piece, RunState, Work};
use talia_native_client::output::{Detail, Fetch, Styled};
use talia_native_client::shell::ShellFold;
use talia_native_client::thread::RunStatus;
use talia_native_client::time::Millis;
use talia_native_client::wire::ShellItem;

use crate::app::App;
use crate::app::pill::About;
use crate::scenes::{Scene, answer, show, thread_of, user};

pub const ALL: &[(&str, Scene)] = &[
    ("action", |app| scene(app, &[MOVE], true, false)),
    ("action-light", |app| scene(app, &[MOVE], false, false)),
    ("action-beside", |app| {
        scene(app, &[MOVE, SERVE, WATCH], true, false);
    }),
    ("action-long", |app| scene(app, &[GAUGE], true, false)),
    ("action-unsaid", |app| scene(app, &[UNSAID], true, false)),
    ("action-open", |app| scene(app, &[MOVE, SERVE], true, true)),
    ("action-open-light", |app| {
        scene(app, &[MOVE, SERVE], false, true);
    }),
    ("action-open-steps", |app| scene(app, &[SIGN], true, true)),
    ("action-open-long", |app| scene(app, &[GAUGE], true, true)),
    ("action-two", |app| scene(app, &[MOVE, SIGN], true, false)),
    ("action-two-open", |app| {
        scene(app, &[MOVE, SIGN], true, true)
    }),
    ("action-two-open-light", |app| {
        scene(app, &[MOVE, SIGN], false, true)
    }),
    ("action-plain-open", |app| scene(app, &[PLUG], true, true)),
    ("action-plain-open-light", |app| {
        scene(app, &[PLUG], false, true);
    }),
    ("action-written", |app| written(app, true)),
    ("action-told", |app| told(app, true)),
    ("action-told-light", |app| told(app, false)),
    ("action-work", |app| unfolded(app, true)),
    ("action-work-light", |app| unfolded(app, false)),
    ("action-none", |app| scene(app, &[SERVE, WATCH], true, true)),
];

/// A command that runs: its name, itself, for how long, and what it has printed.
#[derive(Clone, Copy)]
struct Runs {
    id: &'static str,
    command: &'static str,
    ago: Millis,
    printed: &'static str,
    /// What the row's list says of it beyond that.
    more: fn() -> Value,
}

const MOVE: Runs = Runs {
    id: "move",
    command: "gh run watch 4821 --exit-status",
    ago: 252_000,
    printed: "Pages  waiting for a review of \u{201c}production\u{201d}",
    more: || {
        json!({"awaited": true, "needsUserAction": true, "userAction": {
        "action": "Approve the move to the new address",
        "why": "GitHub lets it go ahead only after a person\u{2019}s yes. Then the logbook \
                answers at its new address.",
        "link": {"url": "https://github.com/harbour/logbook/actions/runs/4821",
            "label": "Open GitHub"},
        "steps": [
            {"text": "Press \u{201c}Review deployments\u{201d} on the page that opens"},
            {"text": "Tick \u{201c}production\u{201d}, then \u{201c}Approve and deploy\u{201d}"},
        ]}})
    },
};

const SIGN: Runs = Runs {
    id: "sign",
    command: "harbour login --wait",
    ago: 75_000,
    printed: "Waiting for the sign-in\u{2026}",
    more: || {
        json!({"awaited": true, "needsUserAction": true, "userAction": {
        "action": "Sign in to the harbour server on the studio computer",
        "why": "It takes new sign-ins only from there. Then I fetch last night\u{2019}s \
                soundings.",
        "steps": [
            {"text": "Run this on the studio computer", "command": "harbour login --device"},
            {"text": "Check that it shows the same code", "code": "WXKD-7QPM"},
            {"text": "Press \u{201c}Allow\u{201d} there"},
        ]}})
    },
};

const GAUGE: Runs = Runs {
    id: "gauge",
    command: "tide-log follow --until-connected",
    ago: 640_000,
    printed: "",
    more: || {
        json!({"awaited": true, "needsUserAction": true, "userAction": {
            "action": "Plug the tide gauge back into the grey box by the window, wait until its \
                       light stays green, and check that its screen shows today\u{2019}s date"}})
    },
};

const PLUG: Runs = Runs {
    id: "plug",
    command: "harbour devices wait --for tablet",
    ago: 96_000,
    printed: "",
    more: || {
        json!({"awaited": true, "needsUserAction": true, "userAction": {
        "action": "Plug the tablet into this computer and unlock it",
        "why": "The chart app is built and signed. It installs and opens by itself as soon as \
                the tablet is there."}})
    },
};

const UNSAID: Runs = Runs {
    id: "unsaid",
    more: || {
        json!({"awaited": true, "needsUserAction": true,
            "description": "Wait for the approval on GitHub"})
    },
    ..MOVE
};

const SERVE: Runs = Runs {
    id: "serve",
    command: "pnpm dev --port 4000",
    ago: 1_270_000,
    printed: "> logbook@1.0.0 dev\nReady on http://localhost:4000\nGET /entries 200",
    more: || json!({}),
};

const WATCH: Runs = Runs {
    id: "watch",
    command: "tail -F signal.log",
    ago: 1_262_000,
    printed: "11:52  lamp lit",
    more: || json!({"kind": "monitor", "description": "Watch the signal log"}),
};

/// The list as a server would say it, with this thread at the top.
fn list(title: &str, tasks: &[Runs]) -> Option<ShellFold> {
    let model = json!({"instanceId": "claudeAgent", "model": "claude-opus-5-5"});
    let thread = |id: &str, title: &str, minute: u32, more: Value| {
        let mut thread = json!({
            "id": id, "projectId": "p1", "title": title, "modelSelection": model,
            "runtimeMode": "full-access", "branch": "feat/fog-signal", "status": "completed",
            "createdAt": format!("2026-12-21T11:{minute:02}:00Z"),
            "updatedAt": "2026-12-21T11:58:00Z", "latestRunId": "r",
            "latestRunStartedAt": "2026-12-21T11:30:00Z",
            "latestRunCompletedAt": "2026-12-21T11:41:00Z",
        });
        merge(&mut thread, more);
        thread
    };
    let tasks = tasks.iter().map(|runs| {
        let mut task = json!({"taskId": runs.id, "kind": "command", "command": runs.command,
            "description": runs.command, "itemId": format!("item-{}", runs.id)});
        merge(&mut task, (runs.more)());
        task
    });
    let item = json!({"kind": "snapshot", "snapshot": {
        "schemaVersion": 1, "snapshotSequence": 1, "archivedThreads": [],
        "projects": [{"id": "p1", "title": "Lighthouse", "workspaceRoot": "/work/lighthouse"}],
        "threads": [
            thread("t1", title, 50, json!({"pendingBackgroundTasks": tasks.collect::<Vec<_>>()})),
            thread("t2", "Name the channel markers", 40,
                json!({"lastVisitedAt": "2026-12-21T11:20:00Z"})),
            thread("t3", "Redraw the depth contours", 30,
                json!({"lastVisitedAt": "2026-12-21T11:50:00Z"})),
        ],
    }});
    let mut fold = ShellFold::default();
    fold.apply(serde_json::from_value::<ShellItem>(item).ok()?);
    Some(fold)
}

fn merge(into: &mut Value, more: Value) {
    if let (Some(into), Value::Object(more)) = (into.as_object_mut(), more) {
        into.extend(more);
    }
}

/// The one thing to do with something written about it, and a file that goes along.
fn written(app: &mut App, dark: bool) {
    scene(app, &[MOVE, SERVE], dark, true);
    if let Some(files) = app.main().and_then(crate::app::Main::answer_files) {
        crate::scenes::attach_both(app, &files);
    }
    if let Some(main) = app.main_mut() {
        main.answer_field
            .insert("There is no such button for me, only \u{201c}Request access\u{201d}");
    }
}

/// What was said of it has gone to the agent, and it is still to be done.
fn told(app: &mut App, dark: bool) {
    scene(app, &[PLUG, SERVE], dark, true);
    if let Some(main) = app.main_mut() {
        main.note_told("It says that the tablet is not trusted");
    }
}

/// All that runs is unfolded under it.
fn unfolded(app: &mut App, dark: bool) {
    scene(app, &[MOVE, SERVE, WATCH], dark, true);
    if let Some(main) = app.main_mut() {
        main.fold_work();
    }
}

fn scene(app: &mut App, tasks: &[Runs], dark: bool, open: bool) {
    let has = |id: &str| tasks.iter().any(|runs| runs.id == id);
    let (title, asked, said) = if has("sign") && !has("move") {
        (
            "Fetch last night\u{2019}s soundings",
            "Fetch last night\u{2019}s soundings from the harbour server.",
            "The harbour server has signed me out. I have asked for a new sign-in, and go on by \
             myself once it is there.",
        )
    } else if has("plug") {
        (
            "Put the charts on the tablet",
            "Put the new charts on the tablet.",
            "The chart app is ready. I wait for the tablet, and go on by myself once it is there.",
        )
    } else if has("gauge") {
        (
            "The tide log stops at noon",
            "Why does the tide log stop at noon?",
            "The gauge has sent nothing since 12:04. Everything on this side works and the line \
             to it is open, so it has most likely lost its power.",
        )
    } else {
        (
            "Move the logbook",
            "Move the logbook to its new address.",
            "The pages are built and the new address is set up. The move itself waits on GitHub, \
             and I go on by myself after it.",
        )
    };
    let items = vec![user("ask", "r1", asked), answer("said", "r1", said)];
    let mut thread = thread_of(items, &[("r1", RunStatus::Completed)]);
    let now = app.time();
    let pieces = tasks.iter().map(|runs| {
        Arc::new(Piece {
            id: format!("item-{}", runs.id),
            what: "command_execution".into(),
            status: "running".into(),
            run: Some("r1".into()),
            native: Some(runs.id.into()),
            command: Some(runs.command.into()),
            started: Some(now - runs.ago),
            ..Piece::default()
        })
    });
    thread.work = Arc::new(Work {
        pieces: pieces.collect(),
        runs: vec![RunState {
            id: "r1".into(),
            ordinal: 1,
            status: "completed".into(),
        }],
        ..Work::default()
    });
    show(app, dark, thread);
    let Some(main) = app.main_mut() else { return };
    // A server has an address: without one there is no prompt link to copy.
    main.origin = "http://harbour.local:3773".into();
    let mut view = main.view.clone();
    if let Some(fold) = list(title, tasks) {
        view.shell = Arc::new(fold.view());
    }
    let details = tasks.iter().map(|runs| {
        let output = Styled {
            text: runs.printed.into(),
            runs: Vec::new(),
        };
        let detail = Detail {
            fetch: Fetch::Ready,
            running: true,
            output,
            ..Detail::default()
        };
        (format!("item-{}", runs.id), Arc::new(detail))
    });
    view.details = Arc::new(details.collect::<HashMap<_, _>>());
    main.show_at_once(view);
    {
        let about = match tasks
            .iter()
            .any(|runs| (runs.more)()["needsUserAction"] == true)
        {
            true => About::ForUser,
            false => About::Work,
        };
        // What the user has to do opens by itself.
        if main.pill_is_open(about) != open {
            main.turn_pill(about);
        }
    }
}
