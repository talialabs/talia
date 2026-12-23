//! Made-up searches, for pictures.

use std::sync::Arc;

use rune::TextEdit;
use serde_json::{Value, json};
use talia_native_client::{Action, Event};

use crate::app::{App, Main, Server};
use crate::scenes::{self, NOW};

/// The made-up threads name their project only by its title.
pub(crate) fn file_by_project(main: &mut Main) {
    let mut shell = (*main.view.shell).clone();
    for row in &mut shell.threads {
        let row = Arc::make_mut(row);
        let id = match row.project.as_str() {
            "Lighthouse" => "p1",
            "Harbour map" => "p2",
            _ => "p3",
        };
        row.project_id = id.into();
    }
    main.view.shell = Arc::new(shell);
    // The open thread has been looked at, so that a filter set now does not end at once.
    let view = main.view.clone();
    main.show_at_once(view);
}

/// Answers the search that is under way, as the server would.
pub(crate) fn answered(main: &mut Main, answer: Value) {
    let Server::Scripted(actions) = &main.server else {
        return;
    };
    let number = actions.iter().rev().find_map(|action| match action {
        Action::Call { number, call } if call.method == talia_native_client::find::METHOD => {
            Some(*number)
        }
        _ => None,
    });
    if let Some(number) = number {
        main.heard(Event::Answered {
            number,
            answer: Ok(answer),
        });
    }
}

/// The project filter's list, open, with the list filtered by one project.
pub(crate) fn projects(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    file_by_project(main);
    main.set_scope(vec!["p2".into()], NOW);
    main.open_scope_menu();
}

/// The list searched for a word that stands in a title and in two threads' messages.
pub(crate) fn search(app: &mut App, dark: bool) {
    scenes::tools(app, dark);
    let Some(main) = app.main_mut() else { return };
    file_by_project(main);
    main.search = TextEdit::new("lamp");
    main.search_changed(NOW - 1_000);
    main.search_tick(NOW);
    answered(main, lamp_matches());
}

pub(crate) fn lamp_matches() -> Value {
    let one = |thread: &str, source: &str, snippet: &str| {
        json!({"threadId": thread, "projectId": "p1", "source": source, "snippet": snippet,
            "messageCreatedAt": null, "quality": 1.25, "hits": 2, "messageId": "answer"})
    };
    json!({"matches": [
        one("t1", "assistant", "The lamp is lit two minutes after the signal starts."),
        one("t6", "user", "Which of the lamp names should the harbour lights take?"),
    ]})
}
