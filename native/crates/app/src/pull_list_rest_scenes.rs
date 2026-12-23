//! The list of pull requests with labels that fold, a read that failed over its rows, and one
//! that asks for a sign-in.

use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::rpc::Refusal;
use talia_native_client::{Action, Event};

use crate::app::pages::Page;
use crate::app::{App, Main, Server};
use crate::pulls_scenes;
use crate::scenes::{self, Scene};

pub const ALL: &[(&str, Scene)] = &[
    ("pulls-labels-folded", |app| folded(app, false)),
    ("pulls-labels-folded-dark", |app| folded(app, true)),
    ("pulls-stale", |app| stale(app, false)),
    ("pulls-stale-dark", |app| stale(app, true)),
    ("pulls-refused", refused),
];

/// The list with one row that has more labels than it shows.
#[must_use]
pub fn many_labels() -> Value {
    let mut listing = pulls_scenes::listing("all");
    let names = ["bug", "lamp", "harbour", "docs", "stale"];
    listing["entries"][0]["labels"] = names
        .iter()
        .map(|name| json!({"name": name, "color": "1d76db"}))
        .collect();
    listing
}

/// Refuses the lists that are waiting, as a server does where Bitbucket is signed out.
pub fn refuse(main: &mut Main) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let asked: Vec<u64> = actions
        .iter()
        .filter_map(|action| match action {
            Action::Call { number, call } if call.method == "pullRequests.list" => Some(*number),
            _ => None,
        })
        .collect();
    let fields = json!({"_tag": "PullRequestUnavailableError", "reason": "cli-unauthenticated",
        "provider": "bitbucket", "requirement": "Connect Bitbucket in the settings."});
    for number in asked {
        main.heard(Event::Answered {
            number,
            answer: Err(Refusal {
                tag: "PullRequestUnavailableError".to_owned(),
                text: fields.to_string(),
            }),
        });
    }
}

fn folded(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    if let Some(main) = app.main_mut() {
        checked_out(main);
        main.open_page(Page::Pulls);
        crate::pulls_empty_scenes::answer(main, &many_labels());
    }
}

/// The first project is a checkout of the repository, so that a pasted address of it opens.
fn checked_out(main: &mut Main) {
    let mut shell = (*main.view.shell).clone();
    for project in shell.projects.iter_mut().filter(|one| one.id == "p1") {
        let identity = crate::app::links::identity("github", "github.com/harbour/lighthouse");
        Arc::make_mut(project).repository_identity = Some(identity);
    }
    main.view.shell = Arc::new(shell);
}

fn stale(app: &mut App, dark: bool) {
    pulls_scenes::page(app, dark);
    if let Some(main) = app.main_mut() {
        main.set_pull_state(talia_native_client::pull_list::ListState::All);
        refuse(main);
    }
}

fn refused(app: &mut App) {
    scenes::tools(app, false);
    if let Some(main) = app.main_mut() {
        main.open_page(Page::Pulls);
        refuse(main);
    }
}
