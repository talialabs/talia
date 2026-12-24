//! Made-up forks (`scenes.rs`).

use std::collections::HashMap;
use std::sync::Arc;

use talia_native_client::context_handoff::{End, Line};
use talia_native_client::forks::Origins;
use talia_native_client::forks::lineage::{Delegator, Kin, Sessions, Transfer};
use talia_native_client::shell::{ThreadRow, ThreadState};
use talia_native_client::thread::{Kind, RunStatus, Status};

use crate::app::App;
use crate::app::right::Surface;
use crate::scenes::{NOW, answer, item, show, thread_of, user};
use crate::subagent_scenes;

/// A thread that goes on from another: what it has from there, the line that says so, and a turn of
/// its own.
pub(crate) fn forked(app: &mut App, dark: bool) {
    let marker = Kind::Fork {
        thread: "t2".into(),
        from: true,
    };
    let items = vec![
        user("ask", "r0", "Why does the fog signal start so late?"),
        answer("old", "r0", "It waits for two readings below the limit."),
        item("marker", "", Status::Done, marker),
        user("again", "r1", "Try it with one reading instead."),
        answer("new", "r1", "It now starts with the first reading."),
    ];
    let mut thread = thread_of(items, &[("r1", RunStatus::Completed)]);
    thread.origins = Arc::new(Origins {
        inherited: HashMap::from([("old".to_owned(), "t2".to_owned())]),
        ..Origins::default()
    });
    show(app, dark, thread);
}

/// A turn that another agent took over from a summary, and a change back that failed.
pub(crate) fn handed(app: &mut App, dark: bool) {
    let end = |instance: &str, model: &str| End {
        instance: instance.into(),
        model: Some(model.into()),
    };
    let claude = end("claudeAgent", "claude-opus-5-5");
    let codex = end("codex", "gpt-5.4");
    let line = |from: &End, to: &End| {
        Kind::ContextHandoff(Box::new(Line {
            from: vec![from.clone()],
            to: to.clone(),
        }))
    };
    let items = vec![
        user("ask", "r0", "Why does the fog signal start so late?"),
        answer("old", "r0", "It waits for two readings below the limit."),
        user("again", "r1", "Try it with one reading instead."),
        item("over", "r1", Status::Done, line(&claude, &codex)),
        item("back", "r1", Status::Failed, line(&codex, &claude)),
        answer("new", "r1", "It now starts with the first reading."),
    ];
    let runs = [("r0", RunStatus::Completed), ("r1", RunStatus::Completed)];
    show(app, dark, thread_of(items, &runs));
}

/// A fork with a parent to merge back into and a fork of its own, and an agent that is connected.
pub(crate) fn lineage(app: &mut App, dark: bool) {
    related(app, dark, "t2");
}

/// With the menu of "Lineage actions" up.
pub(crate) fn lineage_menu(app: &mut App, dark: bool) {
    lineage(app, dark);
    if let Some(main) = app.main_mut() {
        // It has stood for a while.
        main.lineage_actions(0);
    }
}

/// The same, where the parent has been archived: the list does not have it.
pub(crate) fn lineage_unlisted(app: &mut App, dark: bool) {
    related(app, dark, "put-away");
}

fn related(app: &mut App, dark: bool, parent: &str) {
    let items = vec![
        user("ask", "r1", "Try it with one reading instead."),
        answer("new", "r1", "It now starts with the first reading."),
    ];
    let mut thread = thread_of(items, &[("r1", RunStatus::Completed)]);
    let session = |id: &str| (id.to_owned(), "ready".to_owned());
    thread.origins = Arc::new(Origins {
        merge_run: Some("r1".to_owned()),
        sessions: Sessions {
            sessions: vec![session("s0"), session("s1")],
            ..Sessions::default()
        },
        transfers: Vec::<Transfer>::new(),
        ..Origins::default()
    });
    show(app, dark, thread);
    let Some(main) = app.main_mut() else {
        return;
    };
    let mut view = main.view.clone();
    let mut shell = (*view.shell).clone();
    for row in &mut shell.threads {
        let (kin, status) = match row.id.as_str() {
            "t1" => (Some(parent), "idle"),
            "t2" => (None, "running"),
            "t4" => (Some("t1"), "completed"),
            _ => continue,
        };
        Arc::make_mut(row).kin = Kin {
            parent: kin.map(str::to_owned),
            fork: kin.is_some(),
            status: status.to_owned(),
            ..Kin::default()
        };
    }
    view.shell = Arc::new(shell);
    main.show_at_once(view);
}

/// A thread that the agent of "Reef", which is paired, delegated, and that has sent work on to
/// "Reef" and to "Tide", which is not. `parent` is the machine that delegated it.
pub(crate) fn lineage_remote(app: &mut App, dark: bool, parent: &str, label: &str) {
    subagent_scenes::linked(app, dark);
    if let Some(far) = app.scripted_aside("env-reef") {
        let row = ThreadRow::sample(
            "reef-plan",
            "Plan the survey",
            "Reef charts",
            ThreadState::Idle,
            NOW - 600_000,
        );
        Arc::make_mut(&mut far.view.shell)
            .threads
            .push(Arc::new(row));
    }
    let Some(main) = app.main_mut() else {
        return;
    };
    main.close_surface(&Surface::Subagents.id());
    let mut view = main.view.clone();
    let mut shell = (*view.shell).clone();
    if let Some(row) = shell.threads.iter_mut().find(|row| row.id == "t1") {
        Arc::make_mut(row).kin.delegator = Some(Delegator {
            environment_id: parent.to_owned(),
            thread_id: "reef-plan".to_owned(),
            title: "Plan the survey".to_owned(),
            label: Some(label.to_owned()),
        });
    }
    view.shell = Arc::new(shell);
    main.show_at_once(view);
}

/// The server of the open thread has side chats.
pub(crate) fn offers_side_chats(app: &mut App) {
    let Some(main) = app.main_mut() else {
        return;
    };
    let mut config = main.server_config().value().clone();
    config["environment"]["capabilities"]["sideChats"] = serde_json::json!(true);
    main.set_config(&config);
}
