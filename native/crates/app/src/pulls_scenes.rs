//! Made-up pull requests, for pictures and tests.

use serde_json::{Value, json};
use talia_native_client::{Action, Event};

use crate::app::pages::Page;
use crate::app::pulls::{Dropdown, Sub};
use crate::app::{App, Main, Server};
use crate::scenes;

#[derive(Clone, Copy)]
struct Row {
    number: u64,
    title: &'static str,
    author: &'static str,
    /// The day of December it was last changed.
    day: u8,
    draft: bool,
    asks_me: bool,
    mergeability: &'static str,
    review: Option<&'static str>,
    checks: Option<&'static str>,
    label: Option<(&'static str, &'static str)>,
    size: (u64, u64),
}

const PLAIN: Row = Row {
    number: 0,
    title: "",
    author: "",
    day: 1,
    draft: false,
    asks_me: false,
    mergeability: "mergeable",
    review: None,
    checks: None,
    label: None,
    size: (0, 0),
};

const ROWS: [Row; 5] = [
    Row {
        number: 44,
        title: "Keep the lamp's state on disk",
        author: "mira",
        day: 22,
        asks_me: true,
        review: Some("review-required"),
        checks: Some("passing"),
        label: Some(("bug", "d73a4a")),
        size: (42, 7),
        ..PLAIN
    },
    Row {
        number: 42,
        title: "Sound the horn when the fog comes in",
        author: "juno",
        day: 21,
        review: Some("approved"),
        checks: Some("passing"),
        label: Some(("harbour", "1d76db")),
        size: (118, 30),
        ..PLAIN
    },
    Row {
        number: 40,
        title: "Count leap years in the tide tables",
        author: "juno",
        day: 19,
        draft: true,
        checks: Some("failing"),
        size: (9, 4),
        ..PLAIN
    },
    Row {
        number: 37,
        title: "Say which buoy stopped answering",
        author: "oskar",
        day: 15,
        mergeability: "conflicting",
        review: Some("changes-requested"),
        checks: Some("pending"),
        size: (63, 12),
        ..PLAIN
    },
    Row {
        number: 35,
        title: "Dim the lamp at sunrise",
        author: "oskar",
        day: 11,
        label: Some(("lamp", "0e8a16")),
        size: (5, 1),
        ..PLAIN
    },
];

fn entry(row: &Row) -> Value {
    let labels: Vec<Value> = { row.label.iter() }
        .map(|(name, color)| json!({"name": name, "color": color}))
        .collect();
    json!({
        "viewer": "juno", "provider": "github", "host": "github.com",
        "projectId": "p1", "projectTitle": "Lighthouse",
        "repository": "Harbour/Lighthouse", "number": row.number, "title": row.title,
        "url": format!("https://github.com/Harbour/Lighthouse/pull/{}", row.number),
        "author": {"login": row.author},
        "headBranch": format!("work/{}", row.number), "baseBranch": "main",
        "state": "open", "isDraft": row.draft, "mergeability": row.mergeability,
        "additions": row.size.0, "deletions": row.size.1,
        "createdAt": "2026-12-01T08:00:00.000Z",
        "updatedAt": format!("2026-12-{:02}T09:30:00.000Z", row.day),
        "viewerReviewRequested": row.asks_me, "labels": labels,
        "reviewDecision": row.review, "checksState": row.checks
    })
}

/// The list as the server answers it to one who is involved this way.
#[must_use]
pub fn listing(involvement: &str) -> Value {
    let rows = ROWS.iter().filter(|row| match involvement {
        "authored" => row.author == "juno",
        "reviewing" => row.asks_me,
        _ => true,
    });
    json!({
        "viewers": {"github.com": "juno"},
        "providers": [{"host": "github.com", "kind": "github", "searchesOnHost": true,
            "actions": [], "projectCount": 1, "configured": true, "detail": null}],
        "entries": rows.map(entry).collect::<Vec<_>>(),
        "errors": [], "truncated": false, "nextCursors": {}
    })
}

/// Answers every list that was asked for and not yet heard of.
pub fn answer(main: &mut Main) {
    // A list's answer can ask for further lists.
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

/// The page of all pull requests, its lists answered.
pub fn page(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_page(Page::Pulls);
        answer(main);
    }
}

/// The first of them as its page is answered.
#[must_use]
pub fn detail() -> Value {
    json!({
        "title": ROWS[0].title, "number": ROWS[0].number,
        "body": "After a power cut the lamp stayed dark. Its state is now written on every change.",
        "url": "https://github.com/Harbour/Lighthouse/pull/44",
        "author": {"login": ROWS[0].author}, "state": "open", "isDraft": false,
        "mergeability": "mergeable", "additions": ROWS[0].size.0, "deletions": ROWS[0].size.1,
        "changedFiles": 3, "headBranch": "work/44", "headSha": "4f1c2ab", "baseBranch": "main",
        "checks": [{"name": "build", "status": "success", "description": "Passed in 2m"},
            {"name": "test", "status": "pending", "description": "Running"}],
        "capabilities": {"actions": ["merge"], "mergeMethods": ["merge", "squash"]},
        "viewerPermissions": {"actions": ["merge"]},
        "mergeCapabilities": {"merge": true, "squash": true}
    })
}

/// The page with the first pull request beside the list.
pub fn chosen(app: &mut App, dark: bool) {
    page(app, dark);
    let Some(main) = app.main_mut() else { return };
    let groups = main.pulls.groups();
    let mut entries = groups.iter().flat_map(|group| &group.entries);
    let first = entries.find(|one| one.number == ROWS[0].number).cloned();
    let Some(first) = first else { return };
    main.select_pull(&first);
    let activity = json!({"comments": [{"author": {"login": "oskar"},
        "body": "Seen again tonight.", "createdAt": "2026-12-21T11:40:00.000Z"}],
        "reviewThreads": []});
    scenes::answer_pull(main, &detail(), &activity);
}

/// The menu of the filters, with the labels beside it.
pub fn filter_labels(app: &mut App, dark: bool) {
    page(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.toggle_pull_menu(Dropdown::Filters);
    main.open_pull_sub(Sub::Labels);
    answer(main);
}
