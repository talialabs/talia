//! Made-up forks (`scenes.rs`).

use std::collections::HashMap;
use std::sync::Arc;

use talia_native_client::forks::Origins;
use talia_native_client::forks::lineage::{Kin, Sessions, Transfer};
use talia_native_client::thread::{Kind, RunStatus, Status};

use crate::app::App;
use crate::scenes::{answer, item, show, thread_of, user};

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

/// A fork with a parent to merge back into and a fork of its own, and an agent that is connected.
pub(crate) fn lineage(app: &mut App, dark: bool) {
    related(app, dark, "t2");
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

/// The server of the open thread has side chats.
pub(crate) fn offers_side_chats(app: &mut App) {
    let Some(main) = app.main_mut() else {
        return;
    };
    let mut config = main.server_config().value().clone();
    config["environment"]["capabilities"]["sideChats"] = serde_json::json!(true);
    main.set_config(&config);
}
