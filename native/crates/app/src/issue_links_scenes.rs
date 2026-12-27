//! Made-up linked issues, for pictures and tests.

use std::sync::Arc;

use serde_json::json;
use talia_native_client::issues::Link;

use crate::app::App;
use crate::app::issues::id as issue_id;
use crate::issues_scenes;

/// The open thread with three issues: the first is read, the others stand by their links.
pub(crate) fn cards(app: &mut App, dark: bool) {
    issues_scenes::linked(app, dark);
    let Some(main) = app.main_mut() else { return };
    let more = |number: u64, title: &str| {
        let link = json!({
            "tracker": "github", "host": "github.com", "scope": "Harbour/Lighthouse",
            "key": number.to_string(), "projectId": "p1",
            "url": format!("https://github.com/Harbour/Lighthouse/issues/{number}"),
            "displayKey": format!("#{number}"), "title": title,
            "linkedAt": "2026-12-21T09:00:00.000Z"
        });
        serde_json::from_value::<Link>(link).ok()
    };
    let open = main.thread_id().map(str::to_owned);
    let mut shell = (*main.view.shell).clone();
    for row in &mut shell.threads {
        if Some(&row.id) == open.as_ref() {
            let mut links = row.issues.to_vec();
            links.extend(more(38, "Tide tables are one day off in leap years"));
            links.extend(more(33, "Say which buoy stopped answering"));
            Arc::make_mut(row).issues = Arc::new(links);
        }
    }
    main.view.shell = Arc::new(shell);
}

/// An issue on the issues page, asking which thread it is linked to.
pub(crate) fn picker(app: &mut App, dark: bool) {
    issues_scenes::open(app, dark);
    let Some(main) = app.main_mut() else { return };
    let selected = main.issues.selected().map(str::to_owned);
    if let Some(issue) = selected {
        main.pick_issue_thread(&issue);
    }
}

/// The details card with the pointer resting on its issue.
pub(crate) fn hover(app: &mut App, dark: bool) {
    issues_scenes::beside(app, dark);
    let now = app.time();
    let Some(main) = app.main_mut() else { return };
    main.toggle_side_tabs();
    let Some(link) = main.linked_issues().first() else {
        return;
    };
    let id = issue_id(&link.reference());
    if let Some(due) = main.point_at_issue(&id, now) {
        main.issue_card_tick(due);
    }
}

/// Three linked issues, two of them closed since they were linked: each has a tab beside the
/// thread, and the list of what is linked is in front.
pub(crate) fn tabs(app: &mut App, dark: bool) {
    cards(app, dark);
    let Some(main) = app.main_mut() else { return };
    for link in main.linked_issues().to_vec() {
        main.open_linked_issue(&link);
        let mut detail = issues_scenes::detail();
        detail["key"] = json!(link.key);
        detail["displayKey"] = json!(link.display_key);
        detail["title"] = json!(link.title);
        if link.key != "41" {
            detail["state"] =
                json!({"category": "closed", "name": "Completed", "closeReason": "completed"});
        }
        issues_scenes::answer(main, "issues.detail", Ok(detail));
        issues_scenes::answer(main, "issues.linkedThreads", Ok(json!({"threads": []})));
    }
    main.open_pulls();
}
