//! Made-up states of what is done with a pull request, for pictures and tests.

use rune::TextEdit;
use serde_json::{Value, json};
use talia_native_client::pull_list::ListState;
use talia_native_client::{Action, Event};

use crate::app::pages::Page;
use crate::app::pull_edit::{Kind, Part};
use crate::app::pulls::{Dropdown, PullViews};
use crate::app::{App, Main, Server};
use crate::{issues_scenes, pulls_scenes, scenes};

pub const ALL: &[(&str, scenes::Scene)] = &[
    ("pulls-quick", |app| quick(app, false)),
    ("pulls-quick-dark", |app| quick(app, true)),
    ("pulls-quick-labels", quick_labels),
    ("pulls-narrowed", |app| narrowed(app, false)),
    ("pulls-narrowed-dark", |app| narrowed(app, true)),
    ("pulls-forges", |app| forges(app, false)),
    ("pulls-forges-dark", |app| forges(app, true)),
    ("pull-talk", |app| talk(app, false)),
    ("pull-talk-dark", |app| talk(app, true)),
    ("pull-talk-path", |app| long_path(app, false)),
    ("pull-talk-path-dark", |app| long_path(app, true)),
    ("pull-labels", |app| picking(app, Kind::Labels, false)),
    ("pull-labels-dark", |app| picking(app, Kind::Labels, true)),
    ("pull-reviewers", |app| picking(app, Kind::Reviewers, false)),
    ("pull-reviewers-dark", |app| {
        picking(app, Kind::Reviewers, true)
    }),
    ("pull-reviewers-ask", |app| asking(app, false)),
    ("pull-rewrite", |app| rewriting(app, false)),
    ("pull-rewrite-dark", |app| rewriting(app, true)),
];

/// The list as two forges answer it, one of which cannot be read.
#[must_use]
pub fn listing(involvement: &str) -> Value {
    let mut listing = pulls_scenes::listing(involvement);
    listing["providers"] = json!([
        {"host": "github.com", "kind": "github", "searchesOnHost": true,
            "actions": ["close", "merge", "ready", "reopen"],
            "configured": true, "detail": null},
        {"host": "git.example.invalid", "kind": "gitlab", "searchesOnHost": false,
            "actions": ["close", "merge"],
            "configured": false, "detail": "Sign in with glab to read it."},
    ]);
    listing
}

/// Answers every list that was asked for and not yet heard of.
pub fn answer(main: &mut Main) {
    let mut heard = Vec::new();
    loop {
        let Server::Scripted(actions) = &main.server else {
            return;
        };
        let next = actions.iter().find_map(|action| match action {
            Action::Call { number, call }
                if call.method == "pullRequests.list" && !heard.contains(number) =>
            {
                let involvement = call.payload["involvement"].as_str();
                Some((*number, involvement.unwrap_or_default().to_owned()))
            }
            _ => None,
        });
        let Some((number, involvement)) = next else {
            return;
        };
        heard.push(number);
        main.heard(Event::Answered {
            number,
            answer: Ok(listing(&involvement)),
        });
    }
}

fn page(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_page(Page::Pulls);
        answer(main);
    }
}

/// The list with Shift held.
pub fn quick(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.set_pull_speed(true);
    }
}

/// The same with more labels than fit, with long names, and with the last one closed.
fn quick_labels(app: &mut App) {
    scenes::tools(app, false);
    let Some(main) = app.main_mut() else { return };
    main.open_page(Page::Pulls);
    main.set_pull_state(ListState::All);
    let mut rows = listing("all");
    let many = crate::pull_list_rest_scenes::many_labels()["entries"][0]["labels"].take();
    let names = [
        "harbourkeeper-16",
        "港湾灯塔守望员海上风暴",
        "Keeper of the northern lighthouse",
    ];
    let entries = rows["entries"].as_array_mut().into_iter().flatten();
    for (row, name) in entries.zip(names.iter().cycle()) {
        row["labels"] = many.clone();
        row["author"] = json!({"login": name});
    }
    if let Some(last) = rows["entries"]
        .as_array_mut()
        .and_then(|all| all.last_mut())
    {
        last["state"] = "closed".into();
    }
    crate::pulls_empty_scenes::answer(main, &rows);
    main.set_pull_speed(true);
}

/// The page narrowed to one host and every state, kept as a view with a long name.
pub fn narrowed(app: &mut App, dark: bool) {
    page(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.set_pull_state(ListState::All);
    main.set_pull_host(Some("github.com".to_owned()));
    main.name_view::<PullViews>(false);
    main.pulls.views.name = TextEdit::new("Everything about the harbour lights");
    main.save_view::<PullViews>(scenes::NOW);
    answer(main);
}

/// The menu of the forges.
pub fn forges(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.toggle_pull_menu(Dropdown::Host);
    }
}

/// A pull request that can be reviewed, with a thread, a resolved one and reactions.
#[must_use]
pub fn talk_detail() -> Value {
    let mut detail = pulls_scenes::detail();
    detail["provider"] = "github".into();
    detail["capabilities"] = json!({"actions": ["merge", "close"], "mergeMethods": ["merge", "squash"],
        "edit": {"changeRequest": false, "comment": true},
        "comment": true, "reactions": true,
        "review": {"reply": true, "resolve": true,
            "verdicts": ["comment", "approve", "request-changes"]}});
    detail["viewerPermissions"] = json!({"actions": ["merge", "close"], "comment": true, "resolve": true,
        "verdicts": ["comment", "approve", "request-changes"], "approvalAdvisory": true});
    detail
}

#[must_use]
pub fn talk_activity() -> Value {
    json!({
        "reactions": [{"content": "rocket", "count": 2, "actors": ["mira"],
            "viewerHasReacted": true}],
        "comments": [{"id": "c1", "kind": "issue-comment", "canEdit": true,
            "author": {"login": "oskar"},
            "body": "Seen again tonight.", "createdAt": "2026-12-21T11:40:00.000Z"},
            // The server says a thread's comments here too.
            {"id": "n1", "kind": "review-comment", "author": {"login": "mira"},
                "body": "What if the disk is full?", "path": "src/lamp.rs",
                "createdAt": "2026-12-21T12:00:00.000Z"},
            {"id": "n2", "kind": "review-comment", "author": {"login": "mira"}, "body": "Typo.",
                "path": "src/state.rs", "createdAt": "2026-12-21T12:30:00.000Z"}],
        "reviewThreads": [
            {"id": "t1", "path": "src/lamp.rs", "line": 18, "isResolved": false,
                "comments": [{"id": "n1", "author": {"login": "mira"},
                    "body": "What if the disk is full?",
                    "createdAt": "2026-12-21T12:00:00.000Z"}]},
            {"id": "t2", "path": "src/state.rs", "line": 4, "isResolved": true,
                "comments": [{"id": "n2", "author": {"login": "mira"}, "body": "Typo.",
                    "createdAt": "2026-12-21T12:30:00.000Z"}]},
        ],
    })
}

/// The list with one that can be reviewed beside it.
pub fn talk(app: &mut App, dark: bool) {
    open(app, dark, &talk_detail());
}

/// Where the first thread of [`long_path`] stands.
pub const LONG_PATH: &str =
    "packages/harbour/src/components/lamps/settings/LampBrightnessPanel.tsx";

/// A thread in a file whose path is longer than a narrow pane is wide.
fn long_path(app: &mut App, dark: bool) {
    let mut activity = talk_activity();
    activity["reviewThreads"][0]["path"] = LONG_PATH.into();
    open_with(app, dark, &talk_detail(), &activity);
}

pub(crate) fn open(app: &mut App, dark: bool, detail: &Value) {
    open_with(app, dark, detail, &talk_activity());
}

pub(crate) fn open_with(app: &mut App, dark: bool, detail: &Value, activity: &Value) {
    page(app, dark);
    let Some(main) = app.main_mut() else { return };
    let groups = main.pulls.groups();
    let mut entries = groups.iter().flat_map(|group| &group.entries);
    let Some(first) = entries.find(|one| one.number == 44).cloned() else {
        return;
    };
    main.select_pull(&first);
    scenes::answer_pull(main, detail, activity);
}

/// One whose labels, reviewers, title and description may be changed.
#[must_use]
pub fn edit_detail() -> Value {
    let mut detail = talk_detail();
    detail["labels"] = json!([{"name": "bug", "color": "d73a4a"}]);
    detail["reviewers"] = json!([{"login": "oskar"}]);
    detail["capabilities"]["labels"] = true.into();
    detail["capabilities"]["reviewers"] =
        json!({"request": true, "listCandidates": true, "searchCandidates": true});
    detail["capabilities"]["edit"] = json!({"changeRequest": true, "comment": true});
    detail["viewerPermissions"]["requestReviewers"] = true.into();
    detail["viewerPermissions"]["editChangeRequest"] = true.into();
    detail
}

#[must_use]
pub fn labels() -> Value {
    json!({"truncated": false, "candidates": [
        {"name": "bug", "color": "d73a4a", "description": "Something is broken",
            "isApplied": true},
        {"name": "lamp", "color": "0e8a16", "description": null, "isApplied": false},
    ]})
}

/// The first page of those with access, of which there are more.
#[must_use]
pub fn people() -> Value {
    json!({"truncated": true, "candidates": [
        {"id": "U1", "kind": "user", "login": "juno", "name": null, "avatarUrl": null,
            "isRequested": false},
        {"id": "U2", "kind": "user", "login": "oskar", "name": null, "avatarUrl": null,
            "isRequested": true},
        {"id": "U3", "kind": "user", "login": "mira", "name": null, "avatarUrl": null,
            "isRequested": false, "suggestion": "commented on these files"},
    ]})
}

fn editable(app: &mut App, dark: bool) {
    open(app, dark, &edit_detail());
}

fn picking(app: &mut App, kind: Kind, dark: bool) {
    editable(app, dark);
    let Some(main) = app.main_mut() else { return };
    let Some(page) = main.pull_key() else { return };
    main.toggle_pull_picker(&page, kind);
    let (method, found) = match kind {
        Kind::Labels => ("pullRequests.labelCandidates", labels()),
        Kind::Reviewers => ("pullRequests.reviewerCandidates", people()),
    };
    issues_scenes::answer(main, method, Ok(found));
}

/// One person picked to be asked and one request to be taken back: the button says both.
fn asking(app: &mut App, dark: bool) {
    picking(app, Kind::Reviewers, dark);
    if let Some(main) = app.main_mut() {
        main.toggle_pull_reviewer("user:U1");
        main.toggle_pull_reviewer("user:U2");
    }
}

fn rewriting(app: &mut App, dark: bool) {
    editable(app, dark);
    if let Some(main) = app.main_mut() {
        main.edit_pull(Part::Title);
        main.edit_pull(Part::Body);
    }
}
