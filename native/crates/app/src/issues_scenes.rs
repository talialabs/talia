//! Made-up issues, for pictures and tests.

use std::sync::Arc;

use crate::app::issues::{IssueViews, Wording};
use rune::TextEdit;
use serde_json::{Value, json};
use talia_native_client::issues::{Link, Order, Part, Status};
use talia_native_client::{Action, Event, Refusal};

use crate::app::issues::{Dropdown, Sub};
use crate::app::pages::Page;
use crate::app::{App, Main, Server};
use crate::scenes;

/// Answers the newest request of this method.
pub fn answer(main: &mut Main, method: &str, value: Result<Value, Refusal>) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == method => Some(*number),
        _ => None,
    });
    if let Some(number) = number {
        main.heard(Event::Answered {
            number,
            answer: value,
        });
    }
}

fn entry(number: u64, title: &str, author: &str, day: u8, comments: u64) -> Value {
    json!({
        "projectId": "p1", "projectTitle": "Lighthouse", "tracker": "github",
        "host": "github.com", "scope": "Harbour/Lighthouse", "key": number.to_string(),
        "displayKey": format!("#{number}"), "title": title,
        "url": format!("https://github.com/Harbour/Lighthouse/issues/{number}"),
        "author": {"login": author},
        "state": {"category": "open", "name": "open"},
        "createdAt": format!("2026-12-{day:02}T08:00:00.000Z"),
        "updatedAt": format!("2026-12-{day:02}T09:30:00.000Z"),
        "assignees": [], "labels": [], "commentCount": comments
    })
}

fn entries() -> Vec<Value> {
    let mut first = entry(41, "The lamp stays dark after a power cut", "mira", 21, 2);
    first["labels"] =
        json!([{"name": "bug", "color": "d73a4a"}, {"name": "lamp", "color": "0e8a16"}]);
    first["assignees"] = json!([{"login": "juno"}]);
    let mut second = entry(
        38,
        "Tide tables are one day off in leap years",
        "oskar",
        19,
        5,
    );
    second["labels"] = json!([{"name": "good first issue", "color": "7057ff"}]);
    let third = entry(33, "Say which buoy stopped answering", "juno", 12, 0);
    vec![first, second, third]
}

/// The list as the server answers it.
#[must_use]
pub fn listing(mut entries: Vec<Value>) -> Value {
    // An issue that was read is a row without what only reading it tells.
    let read_only = [
        "writable",
        "capabilities",
        "viewerPermissions",
        "states",
        "body",
        "reactions",
        "comments",
        "events",
        "linkedPullRequests",
    ];
    for entry in entries.iter_mut().filter_map(Value::as_object_mut) {
        entry.retain(|name, _| !read_only.contains(&name.as_str()));
    }
    json!({
        "trackers": [{"tracker": "github", "host": "github.com", "projectCount": 1,
            "capabilities": {"comment": true, "search": true, "labels": true, "assignees": true},
            "configured": true}],
        "entries": entries,
        "errors": [],
        "nextCursors": {"github.com Harbour/Lighthouse": "next"},
        "scopes": [{"projectId": "p1", "tracker": "github", "host": "github.com",
            "scope": "Harbour/Lighthouse"}]
    })
}

/// The labels and people the repository offers.
#[must_use]
pub fn candidates() -> Value {
    json!({
        "labels": [
            {"name": "bug", "color": "d73a4a", "description": "Something is broken"},
            {"name": "harbour", "color": "1d76db", "description": null},
            {"name": "lamp", "color": "0e8a16", "description": "The light itself"}
        ],
        "assignees": [
            {"id": "juno", "login": "juno", "name": "Juno Vale"},
            {"id": "mira", "login": "mira", "name": "Mira Holm"},
            {"id": "oskar", "login": "oskar", "name": null}
        ],
        "truncated": false
    })
}

/// The first issue of the list, read.
#[must_use]
pub fn detail() -> Value {
    let mut detail = entries().remove(0);
    let more = json!({
        "writable": true,
        "capabilities": {"comment": true, "search": true, "labels": true, "assignees": true,
            "reactions": true, "edit": true},
        "viewerPermissions": {"setState": true, "comment": true, "labels": true,
            "assignees": true, "edit": true},
        "states": [{"category": "open", "name": "Reopen"},
            {"category": "closed", "name": "Close as completed", "closeReason": "completed"},
            {"category": "closed", "name": "Close as not planned", "closeReason": "not_planned"}],
        "body": "After the harbour lost power on Monday the lamp did not come back on.\n\n\
                 1. Cut the power\n2. Restore it\n3. `lampd status` says **off**\n\n\
                 It should remember that it was on.",
        "reactions": [{"content": "rocket", "count": 2, "actors": ["oskar"],
            "viewerHasReacted": true}],
        "comments": [
            {"id": "c1", "author": {"login": "juno"}, "createdAt": "2026-12-21T10:05:00.000Z",
             "reactions": [{"content": "eyes", "count": 1, "actors": ["mira"],
                 "viewerHasReacted": false}],
             "body": "The state is only held in memory. Writing it to disk on every change fixes it."},
            {"id": "c2", "author": {"login": "mira"}, "createdAt": "2026-12-21T11:40:00.000Z", "reactions": [],
             "body": "Seen again tonight."}
        ],
        "events": [{"id": "e1", "kind": "labeled", "actor": {"login": "oskar"},
            "createdAt": "2026-12-21T09:00:00.000Z", "detail": "bug"}],
        "linkedPullRequests": [{"repository": "Harbour/Lighthouse", "number": 44,
            "title": "Keep the lamp's state on disk",
            "url": "https://github.com/Harbour/Lighthouse/pull/44", "state": "open",
            "isDraft": false, "closesIssue": true}]
    });
    if let (Some(into), Some(from)) = (detail.as_object_mut(), more.as_object()) {
        into.extend(from.clone());
    }
    detail
}

/// The issues page, its list answered.
pub fn page(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_page(Page::Issues);
        answer(main, "issues.list", Ok(listing(entries())));
    }
}

/// The page with the first issue beside the list.
pub fn open(app: &mut App, dark: bool) {
    open_with(app, dark, |_| {});
}

/// The same with another answer.
pub(crate) fn open_with(app: &mut App, dark: bool, change: impl FnOnce(&mut Value)) {
    page(app, dark);
    let Some(main) = app.main_mut() else { return };
    let read = main
        .issues
        .listing()
        .and_then(|listing| listing.entries.first().cloned());
    let Some(first) = read else { return };
    main.select_issue(&first);
    answer(
        main,
        "issues.linkedThreads",
        Ok(json!({"threads": [
        {"id": "t1", "title": "Keep the lamp's state", "archivedAt": null}]})),
    );
    let mut read = detail();
    change(&mut read);
    answer(main, "issues.detail", Ok(read));
}

/// The menu "Filters" with the labels beside it.
pub fn filter_labels(app: &mut App, dark: bool) {
    page(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.toggle_issue_menu(Dropdown::Filters);
    main.open_issue_sub(Sub::Labels);
    answer(main, "issues.candidates", Ok(candidates()));
}

/// The name of a view that is to be kept.
pub(crate) fn view_name(app: &mut App, dark: bool) {
    page(app, dark);
    if let Some(main) = app.main_mut() {
        main.name_view::<IssueViews>(false);
    }
}

/// Two saved views and their menu; the list has since been narrowed otherwise than the second.
pub fn views(app: &mut App, dark: bool) {
    page(app, dark);
    let Some(main) = app.main_mut() else { return };
    for (name, status) in [
        ("Issues Assigned to Me", Status::All),
        ("Closed lately", Status::Closed),
    ] {
        main.set_issue_status(status);
        main.name_view::<IssueViews>(false);
        main.issues.views.name = TextEdit::new(name);
        main.save_view::<IssueViews>(scenes::NOW);
    }
    main.set_issue_order(Order::Created);
    answer(main, "issues.list", Ok(listing(entries())));
    main.toggle_issue_menu(Dropdown::Views);
}

/// The page narrowed to one host and every state, kept as a view with a long name.
pub fn narrowed(app: &mut App, dark: bool) {
    page(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.set_issue_status(Status::All);
    main.set_issue_tracker(Some("github.com".to_owned()));
    main.name_view::<IssueViews>(false);
    main.issues.views.name = TextEdit::new("Everything about the harbour lights");
    main.save_view::<IssueViews>(scenes::NOW);
    answer(main, "issues.list", Ok(listing(entries())));
}

/// The same, with "Delete view" chosen in the menu.
pub fn view_asked(app: &mut App, dark: bool) {
    views(app, dark);
    if let Some(main) = app.main_mut() {
        main.ask_delete_view::<IssueViews>();
    }
}

/// One issue with the reactions that can be added to a comment open.
pub fn react(app: &mut App, dark: bool) {
    open(app, dark);
    if let Some(main) = app.main_mut() {
        main.toggle_issue_reactions("react-add:c1");
    }
}

/// One issue while its title and text are being rewritten.
pub fn rewrite(app: &mut App, dark: bool) {
    open(app, dark);
    let Some(main) = app.main_mut() else { return };
    let Some(id) = main.issues.selected().map(str::to_owned) else {
        return;
    };
    main.edit_issue_text(&id, Wording::Title);
    main.edit_issue_text(&id, Wording::Body);
}

/// A comment being written under an issue.
pub fn comment(app: &mut App, dark: bool) {
    open(app, dark);
    let Some(main) = app.main_mut() else { return };
    let Some(id) = main.issues.selected().map(str::to_owned) else {
        return;
    };
    main.write_comment(&id);
    main.issues.comment = TextEdit::new("Does it also forget the colour?");
}

/// The picker of one issue's labels.
pub fn pick_labels(app: &mut App, dark: bool) {
    open(app, dark);
    let Some(main) = app.main_mut() else { return };
    let Some(id) = main.issues.selected().map(str::to_owned) else {
        return;
    };
    main.toggle_issue_picker(&id, Part::Labels);
    answer(main, "issues.candidates", Ok(candidates()));
}

/// The machine has no `gh`: what the server says of the tracker.
pub fn no_tool(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_page(Page::Issues);
        let told = json!({
            "trackers": [{"tracker": "github", "host": "github.com", "projectCount": 1,
                "capabilities": {"comment": true, "search": true}, "configured": false,
                "detail": "The GitHub CLI (gh) is not installed on this server."}],
            "entries": [], "errors": [], "nextCursors": {},
            "scopes": [{"projectId": "p1", "host": "github.com"}]
        });
        answer(main, "issues.list", Ok(told));
    }
}

/// The page before the server has answered.
pub fn loading(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_page(Page::Issues);
    }
}

/// The page of a server that could not read them.
pub fn unread(app: &mut App, dark: bool) {
    loading(app, dark);
    if let Some(main) = app.main_mut() {
        let why = Refusal {
            tag: "IssueOperationError".to_owned(),
            text: r#"{"_tag":"IssueOperationError","operation":"list","detail":"The tracker did not answer in time."}"#
                .to_owned(),
        };
        answer(main, "issues.list", Err(why));
    }
}

/// The page with an issue beside the list that cannot be read, for a long reason.
pub fn one_unread(app: &mut App, dark: bool) {
    page(app, dark);
    let Some(main) = app.main_mut() else { return };
    let first = { main.issues.listing() }.and_then(|listing| listing.entries.first().cloned());
    let Some(first) = first else { return };
    main.select_issue(&first);
    let detail = "The tracker did not answer, and nothing was read. ".repeat(12);
    let why = Refusal {
        tag: "IssueOperationError".to_owned(),
        text:
            json!({"_tag": "IssueOperationError", "operation": "detail", "detail": detail.trim()})
                .to_string(),
    };
    answer(main, "issues.detail", Err(why));
}

/// The page with the issues of two trackers, whose people have short names, long ones and wide ones,
/// and with more labels than fit.
pub fn trackers(app: &mut App) {
    scenes::tools(app, false);
    let Some(main) = app.main_mut() else { return };
    main.open_page(Page::Issues);
    let mut rows = entries();
    let names = [
        "oskarina",
        "harbourkeeper-16",
        "Keeper of the northern lighthouse",
    ];
    for (row, name) in rows.iter_mut().zip(names) {
        row["author"] = json!({"login": name});
        row["labels"] = json!([{"name": "good first issue", "color": "7057ff"},
            {"name": "bug", "color": "d73a4a"}, {"name": "lamp", "color": "0e8a16"}]);
    }
    let other = rows
        .clone()
        .into_iter()
        .zip(["港湾灯塔守望员海上风暴", "HARBOURMASTER", "mira"]);
    let other = other.map(|(mut row, name)| {
        row["tracker"] = "jira".into();
        row["host"] = "harbour.example.invalid".into();
        row["author"] = json!({"login": name});
        row["scope"] = "HARBOUR".into();
        let key = row["key"].as_str().unwrap_or_default();
        row["url"] = format!("https://harbour.example.invalid/browse/{key}").into();
        row
    });
    let other: Vec<Value> = other.collect();
    rows.extend(other);
    let mut listing = listing(rows);
    let mut second = listing["trackers"][0].clone();
    second["tracker"] = "jira".into();
    second["host"] = "harbour.example.invalid".into();
    if let Some(trackers) = listing["trackers"].as_array_mut() {
        trackers.push(second);
    }
    answer(main, "issues.list", Ok(listing));
}

/// The rows of a long list.
#[must_use]
pub fn long_entries() -> Vec<Value> {
    let three = entries();
    let rows = (0..crate::pulls_scenes::LONG).zip(three.iter().cycle());
    let rows = rows.map(|(at, row)| {
        let number = 1000 + at;
        let mut row = row.clone();
        row["key"] = number.to_string().into();
        row["displayKey"] = format!("#{number}").into();
        row["url"] = format!("https://github.com/Harbour/Lighthouse/issues/{number}").into();
        row
    });
    rows.collect()
}

/// The page with a long list, to scroll in.
pub fn long(app: &mut App) {
    scenes::tools(app, false);
    let Some(main) = app.main_mut() else { return };
    main.open_page(Page::Issues);
    answer(main, "issues.list", Ok(listing(long_entries())));
}

/// A search that finds nothing.
pub fn unmatched(app: &mut App, dark: bool) {
    loading(app, dark);
    if let Some(main) = app.main_mut() {
        answer(main, "issues.list", Ok(listing(entries())));
        main.issues.search.replace_text("lantern".to_owned());
        main.issue_search_typed(0);
        main.send_issue_search();
        answer(main, "issues.list", Ok(listing(Vec::new())));
    }
}

/// The open thread with an issue linked to it: its row in the details card.
pub fn linked(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    let link = json!({
        "tracker": "github", "host": "github.com", "scope": "Harbour/Lighthouse", "key": "41",
        "projectId": "p1", "url": "https://github.com/Harbour/Lighthouse/issues/41",
        "displayKey": "#41", "title": "The lamp stays dark after a power cut",
        "linkedAt": "2026-12-21T09:00:00.000Z"
    });
    let Ok(link) = serde_json::from_value::<Link>(link) else {
        return;
    };
    let id = main.thread_id().map(str::to_owned);
    let mut shell = (*main.view.shell).clone();
    for row in &mut shell.threads {
        if Some(&row.id) == id.as_ref() {
            Arc::make_mut(row).issues = Arc::new(vec![link.clone()]);
        }
    }
    main.view.shell = Arc::new(shell);
}

/// The linked issue beside the thread.
pub fn beside(app: &mut App, dark: bool) {
    linked(app, dark);
    let Some(main) = app.main_mut() else { return };
    let Some(link) = main.linked_issues().first().cloned() else {
        return;
    };
    main.open_linked_issue(&link);
    answer(main, "issues.linkedThreads", Ok(json!({"threads": []})));
    answer(main, "issues.detail", Ok(detail()));
}
