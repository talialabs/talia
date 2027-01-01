//! Made-up pull requests, for pictures and tests.

use serde_json::{Value, json};
use talia_native_client::pull_breakdown::BREAKDOWN;
use talia_native_client::{Action, Event};

use crate::app::pages::Page;
use crate::app::pull_stacks::Sized;
use crate::app::pulls::{Dropdown, Sub};
use crate::app::{App, Main, Server};
use crate::{pull_review_scenes, scenes};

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
    /// Its place in the stack of two, the bottom one first.
    layer: Option<u32>,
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
    layer: None,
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
        layer: Some(1),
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
        "reviewDecision": row.review, "checksState": row.checks,
        "stack": row.layer.map(|position| json!({"number": 7, "position": position,
            "size": 3, "base": "main"}))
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

/// The list with two layers of one stack in it.
#[must_use]
pub fn stacked(involvement: &str) -> Value {
    let mut listing = listing(involvement);
    for row in listing["entries"].as_array_mut().into_iter().flatten() {
        let position = match row["number"].as_u64() {
            Some(35) => 1,
            Some(37) => 2,
            _ => continue,
        };
        row["stack"] = json!({"number": 9, "position": position, "size": 3, "base": "main"});
    }
    listing["providers"] = pull_review_scenes::listing(involvement)["providers"].take();
    listing
}

/// The stack of #42 as its host answers it.
#[must_use]
pub fn layers() -> Value {
    let layer = |number: u64, title: &str, state: &str, draft: bool| {
        json!({"number": number, "title": title, "state": state, "isDraft": draft,
            "headBranch": format!("work/{number}")})
    };
    json!({"id": "7", "number": 7, "url": "https://github.com/Harbour/Lighthouse/stacks/7",
        "base": "main", "layers": [
            layer(42, ROWS[1].title, "open", false),
            layer(43, "Two tones, one for each side", "open", false),
            layer(45, "Stop the horn when it clears", "open", true)]})
}

/// Answers every list that was asked for and not yet heard of.
pub fn answer(main: &mut Main) {
    answer_with(main, listing);
}

/// Answers what the page asks for with these lists, by whose they are.
pub fn answer_with(main: &mut Main, listing: impl Fn(&str) -> Value) {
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

/// The page with one's own #42 in no stack, so that its row can merge it.
pub fn ready(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.open_page(Page::Pulls);
    answer_ready(main);
}

/// The list of [`ready`].
#[must_use]
pub fn ready_listing(involvement: &str) -> Value {
    let mut listing = listing(involvement);
    for row in listing["entries"].as_array_mut().into_iter().flatten() {
        row["stack"] = Value::Null;
    }
    // A host that merges.
    listing["providers"] = pull_review_scenes::listing(involvement)["providers"].take();
    listing
}

/// As [`answer`], with the list of [`ready`].
pub fn answer_ready(main: &mut Main) {
    answer_with(main, ready_listing);
}

/// How many rows a long list has.
pub(crate) const LONG: u64 = 200;

/// The list of [`ready`] forty times over, each row with a number of its own.
#[must_use]
pub fn long_listing(involvement: &str) -> Value {
    let mut listing = ready_listing(involvement);
    let Some(rows) = listing["entries"].as_array().cloned() else {
        return listing;
    };
    let turns = (0..LONG / ROWS.len() as u64).flat_map(|turn| {
        rows.iter().cloned().map(move |mut row| {
            let number = 1000 + turn * 50 + row["number"].as_u64().unwrap_or_default();
            row["number"] = number.into();
            row["url"] = format!("https://github.com/Harbour/Lighthouse/pull/{number}").into();
            row
        })
    });
    listing["entries"] = turns.collect();
    listing
}

/// The page with a long list, to scroll in.
pub fn long(app: &mut App) {
    scenes::tools(app, false);
    let Some(main) = app.main_mut() else { return };
    main.open_page(Page::Pulls);
    answer_with(main, long_listing);
}

/// The page with a stack folded into one row, or with its layers under it.
pub fn stack(app: &mut App, unfolded: bool, dark: bool) {
    scenes::tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.open_page(Page::Pulls);
    answer_with(main, stacked);
    if unfolded {
        main.toggle_pull_stack("github.com:Harbour/Lighthouse#stack9");
    }
}

/// The page with the layers of a row's stack open.
pub fn stack_layers(app: &mut App) {
    page(app, false);
    let now = app.time();
    let Some(main) = app.main_mut() else { return };
    main.note_time(now);
    let groups = main.pulls.groups();
    let mut entries = groups.iter().flat_map(|group| &group.entries);
    let Some(one) = entries.find(|one| one.stack.is_some()).cloned() else {
        return;
    };
    let anchor = format!("pull-stack:{}", one.key());
    main.toggle_pull_row_menu(Dropdown::Stack, &anchor, &one);
    crate::issues_scenes::answer(main, "pullRequests.stack", Ok(layers()));
}

/// What a pull request that adds and removes so many lines changes.
#[must_use]
pub fn breakdown(additions: u64, deletions: u64) -> Value {
    let lines =
        |additions: u64, deletions: u64| json!({"additions": additions, "deletions": deletions});
    json!({"code": lines(additions - additions / 3, deletions), "tests": lines(additions / 3, 0),
        "mocks": lines(0, 0), "generated": lines(0, 0), "docs": lines(0, 0)})
}

/// The page with the pointer resting on the size of a folded stack or of a row alone.
pub fn sizes(app: &mut App, folded: bool, dark: bool) {
    stack(app, false, dark);
    let now = app.time();
    let Some(main) = app.main_mut() else { return };
    main.note_time(now);
    let groups = main.pulls.groups();
    let rows = groups.iter().flat_map(|group| &group.entries).cloned();
    let of: Vec<_> = rows
        .filter(|one| {
            if folded {
                matches!(one.number, 35 | 37)
            } else {
                one.number == 42
            }
        })
        .collect();
    let Some(first) = of.first() else { return };
    let anchor = if folded {
        "pull-size-stack:github.com:Harbour/Lighthouse#stack9".to_owned()
    } else {
        format!("pull-size:{}", first.key())
    };
    let sized = Sized {
        anchor,
        entries: of,
        stack: folded,
    };
    if let Some(due) = main.point_at_pull_size(sized, now) {
        main.pull_size_tick(due);
    }
    answer_breakdowns(main);
}

/// Answers what the sizes are made of, every one that was asked for.
pub fn answer_breakdowns(main: &mut Main) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let asked: Vec<(_, u64)> = { actions.iter() }
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == BREAKDOWN => {
                Some((*number, call.payload["number"].as_u64()?))
            }
            _ => None,
        })
        .collect();
    for (number, of) in asked {
        let size = { ROWS.iter() }
            .find(|row| row.number == of)
            .map_or((0, 0), |row| row.size);
        main.heard(Event::Answered {
            number,
            answer: Ok(breakdown(size.0, size.1)),
        });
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
