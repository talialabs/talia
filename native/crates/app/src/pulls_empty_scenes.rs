//! The list of pull requests with no rows: nothing open, a search that finds nothing, filters
//! that match nothing and hosts that are signed out.

use serde_json::{Value, json};
use talia_native_client::{Action, Event};

use crate::app::pages::Page;
use crate::app::{App, Main, Server};
use crate::scenes::{self, Scene};

pub const ALL: &[(&str, Scene)] = &[
    ("pulls-empty", |app| nothing(app, false)),
    ("pulls-empty-dark", |app| nothing(app, true)),
    ("pulls-empty-filtered", filtered),
    ("pulls-empty-search", search),
    ("pulls-loading", |app| loading(app, false)),
    ("pulls-loading-dark", |app| loading(app, true)),
    ("pulls-signed-out", |app| signed_out(app, false)),
    ("pulls-signed-out-dark", |app| signed_out(app, true)),
];

/// Answers the lists that were asked for and not yet heard of with `listing`.
pub fn answer(main: &mut Main, listing: &Value) {
    let mut heard = Vec::new();
    loop {
        let Server::Scripted(actions) = &main.server else {
            return;
        };
        let next = actions.iter().find_map(|action| match action {
            Action::Call { number, call }
                if call.method == "pullRequests.list" && !heard.contains(number) =>
            {
                Some(*number)
            }
            _ => None,
        });
        let Some(number) = next else {
            return;
        };
        heard.push(number);
        main.heard(Event::Answered {
            number,
            answer: Ok(listing.clone()),
        });
    }
}

/// A listing without rows, its one host signed in or not.
#[must_use]
pub fn bare(configured: bool) -> Value {
    let detail = (!configured).then_some("Run `gh auth login` where talia runs.");
    json!({
        "viewers": {},
        "providers": [{"host": "github.com", "kind": "github", "searchesOnHost": true,
            "actions": [], "projectCount": 1, "configured": configured, "detail": detail}],
        "entries": [], "errors": [], "truncated": false, "nextCursors": {}
    })
}

fn open(app: &mut App, dark: bool, configured: bool) {
    scenes::tools(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_page(Page::Pulls);
        answer(main, &bare(configured));
    }
}

fn loading(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    if let Some(main) = app.main_mut() {
        main.open_page(Page::Pulls);
    }
}

fn nothing(app: &mut App, dark: bool) {
    open(app, dark, true);
}

fn signed_out(app: &mut App, dark: bool) {
    open(app, dark, false);
}

fn filtered(app: &mut App) {
    open(app, false, true);
    let Some(main) = app.main_mut() else { return };
    main.change_pull_filters(|filters| {
        filters.author = Some("mara".to_owned());
        filters.checks = Some("failing".to_owned());
    });
    answer(main, &bare(true));
}

fn search(app: &mut App) {
    open(app, false, true);
    let Some(main) = app.main_mut() else { return };
    main.pulls.search.replace_text("lantern".to_owned());
    main.pull_search_typed(0);
    main.send_pull_search();
    answer(main, &bare(true));
}
