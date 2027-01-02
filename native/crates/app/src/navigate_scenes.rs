//! Made-up long threads to get around in, for pictures and tests.

use std::sync::Arc;

use serde_json::json;
use talia_native_client::requests::{Approval, Asked, Reply, Waiting};
use talia_native_client::thread::{Item, Kind, Older, RunStatus, Status, ThreadView};

use crate::app::pages::Page;
use crate::app::workflows::Scope;
use crate::app::{App, Main};
use crate::scenes::{self, NOW};
use crate::workflows_scenes;

pub const ALL: &[(&str, scenes::Scene)] = &[
    ("turns", |app| long(app, false, Older::None)),
    ("turns-dark", |app| long(app, true, Older::None)),
    ("turns-older", |app| long(app, false, Older::More)),
    ("turns-away", |app| away(app, false)),
    ("turns-away-dark", |app| away(app, true)),
    ("thread-find-folded", folded),
    ("thread-find", |app| found(app, false)),
    ("thread-find-dark", |app| found(app, true)),
    ("thread-find-approvals", found_waiting),
    ("side-find", |app| found_aside(app, false)),
    ("side-find-dark", |app| found_aside(app, true)),
    ("side-find-twice", |app| found_twice(app, false)),
    ("side-find-twice-dark", |app| found_twice(app, true)),
];

const ANSWERS: [&str; 3] = [
    "The lamp room is dry again. I changed nothing else.",
    "Yes. The lamp turns once in ten seconds, and the lens has two panels, so a ship sees a flash every five.",
    "I found three places that read the tide table:\n\n1. `chart.rs` for the depth\n2. `log.rs` for the entry of the day\n3. `quay.rs` for the water at the steps\n\nOnly the last one rounds up.",
];

/// A thread of forty turns, the first ones older than what is loaded when `older` says so.
fn thread(older: Older) -> ThreadView {
    turns_then(older, Vec::new(), RunStatus::Completed)
}

/// The same with `after` behind the last turn, which is in `last` state.
fn turns_then(older: Older, after: Vec<Arc<Item>>, last: RunStatus) -> ThreadView {
    let turns = 40;
    let ids: Vec<String> = (0..turns).map(|turn| format!("r{turn}")).collect();
    let mut items: Vec<Arc<Item>> = Vec::new();
    for (turn, run) in ids.iter().enumerate() {
        let question = format!("Question {} about the lighthouse", turn + 1);
        items.push(message(scenes::user(
            &format!("ask-{turn}"),
            run,
            &question,
        )));
        let said = ANSWERS[turn % ANSWERS.len()];
        items.push(message(scenes::answer(
            &format!("answer-{turn}"),
            run,
            said,
        )));
    }
    let runs: Vec<(&str, RunStatus)> = { ids.iter() }
        .map(|id| (id.as_str(), RunStatus::Completed))
        .collect();
    let mut runs = runs;
    if let Some(run) = runs.last_mut() {
        run.1 = last;
    }
    items.extend(after);
    let mut view = scenes::thread_of(items, &runs);
    view.older = older;
    view
}

/// What find has to open before its hit is seen: a long message, and an answered question among
/// the work of a turn that is over.
fn folded(app: &mut App) {
    let long = format!(
        "{}The lantern is at the end.",
        "Look at the stairs first.\n".repeat(30)
    );
    let asked = Asked {
        request: "which".into(),
        questions: Vec::new(),
        message: false,
        given: vec![("Which lantern?".to_owned(), "The brass lantern".to_owned())],
        files: Vec::new(),
        waiting: Waiting::default(),
    };
    let items = vec![
        message(scenes::user("ask", "r0", &long)),
        scenes::item("asked", "r0", Status::Done, Kind::Question(asked)),
        message(scenes::answer("said", "r0", ANSWERS[0])),
    ];
    let runs = [("r0", RunStatus::Completed)];
    scenes::show(app, false, scenes::thread_of(items, &runs));
    if let Some(main) = app.main_mut() {
        main.set_config(&json!({"threadFind": true, "settings": {}}));
    }
}

/// With the id of the message it is, as the server names messages.
fn message(item: Arc<Item>) -> Arc<Item> {
    let mut item = Arc::unwrap_or_clone(item);
    item.message = Some(item.id.clone());
    Arc::new(item)
}

fn long(app: &mut App, dark: bool, older: Older) {
    scenes::show(app, dark, thread(older));
    if let Some(main) = app.main_mut() {
        main.set_config(&json!({"threadFind": true, "settings": {}}));
    }
}

/// Some way up, with an approval waiting below and the overview under the pointer.
fn away(app: &mut App, dark: bool) {
    let mut thread = thread(Older::None);
    let mut items = thread.items.to_vec();
    items.push(waiting());
    thread.items = items.into();
    scenes::show(app, dark, thread);
    if let Some(main) = app.main_mut() {
        main.set_config(&json!({"threadFind": true, "settings": {}}));
        main.navigate.over = true;
        main.navigate.hover = Some(31);
        main.go_to_turn(30);
    }
}

/// An approval that waits at the end.
pub fn waiting() -> Arc<Item> {
    let approval = Approval {
        request: "request-1".into(),
        what: "command".into(),
        prompt: "cargo test --all".into(),
        still_asks: None,
        files: Vec::new(),
        reason: String::new(),
        app: String::new(),
        options: None,
        waiting: Waiting {
            reply: Reply::Live,
            pending: true,
            since: Some(NOW - 5_000),
            decision: None,
        },
    };
    scenes::item("approve", "r39", Status::Running, Kind::Approval(approval))
}

/// Find open, with an answer that shows a hit a few turns up.
fn found(app: &mut App, dark: bool) {
    find_in(app, dark, thread(Older::None));
}

/// Find open over commands that all wait to be let through, as ones asked side by side do.
fn found_waiting(app: &mut App) {
    find_in(app, false, waiting_thread());
}

/// A thread that ends in commands that all wait to be let through.
pub(crate) fn waiting_thread() -> ThreadView {
    let asked = (1..=8).map(|number| {
        let mut item = Arc::unwrap_or_clone(waiting());
        item.id = format!("approve-{number}");
        if let Kind::Approval(approval) = &mut item.kind {
            approval.request = format!("request-{number}");
            approval.prompt = format!("cargo test -p part-{number}");
        }
        Arc::new(item)
    });
    turns_then(Older::None, asked.collect(), RunStatus::Running)
}

fn find_in(app: &mut App, dark: bool, thread: ThreadView) {
    scenes::show(app, dark, thread);
    if let Some(main) = app.main_mut() {
        main.set_config(&json!({"threadFind": true, "settings": {}}));
    }
    if let Some(main) = app.main_mut() {
        find_lamp(main, None);
    }
}

/// The same in a side chat, which a button moves to a tab and back.
fn found_aside(app: &mut App, dark: bool) {
    let side = scenes::with_aside(app, dark, thread(Older::None));
    if let Some(main) = app.main_mut() {
        main.set_config(&json!({"threadFind": true, "settings": {}}));
        find_lamp(main, Some(side));
    }
}

/// And in one that stands in two panes: in the side panel, and beside a workflow's run.
pub(crate) fn found_twice(app: &mut App, dark: bool) {
    let side = scenes::with_aside(app, dark, thread(Older::None));
    let Some(main) = app.main_mut() else {
        return;
    };
    let mut config = workflows_scenes::config();
    config["threadFind"] = true.into();
    main.open_page(Page::Workflows);
    main.set_workflows(&[workflows_scenes::list()]);
    main.set_workflows_scope(Scope::NeedsYou);
    let mut run = workflows_scenes::release_with_links();
    for link in run["references"].as_array_mut().into_iter().flatten() {
        if link["kind"] == "thread" {
            link["key"] = side.into();
            link["address"]["threadId"] = side.into();
        }
    }
    main.set_workflow_detail(&run);
    main.show_workflows_detail(true);
    main.set_config(&config);
    let links = main.workflow_links(None).in_app;
    let link = { links.into_iter() }.find(|one| one.thread() == Some(side));
    if let Some(link) = link.cloned() {
        main.toggle_workflow_beside(link);
    }
    find_lamp(main, Some(side));
}

/// Find is open there and has answered.
fn find_lamp(main: &mut Main, side: Option<&str>) {
    main.open_find_of(side, NOW);
    if let Some(find) = main.find_mut(side) {
        find.query.replace_text("lamp");
    }
    main.find_typed_in(side, NOW);
    main.find_tick_of(side, NOW + 1_000);
    scenes::answer_call(
        main,
        "orchestration.searchThread",
        json!({"snapshotSequence": 1, "totalMatches": 27, "activeIndex": 24,
            "match": {"entryId": "answer-36", "runId": "r36", "occurrence": 0},
            "navigation": [
                {"entryId": "answer-34", "runId": "r34", "startIndex": 23, "count": 1},
                {"entryId": "answer-36", "runId": "r36", "startIndex": 24, "count": 1},
                {"entryId": "answer-37", "runId": "r37", "startIndex": 25, "count": 1}]}),
    );
}
