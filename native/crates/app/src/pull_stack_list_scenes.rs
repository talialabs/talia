//! The page of all pull requests with stacks: two rows of one that fold, and one row whose stack
//! has no other layer in the list.

use serde_json::{Value, json};
use talia_native_client::{Action, Event};

use crate::app::pages::Page;
use crate::app::{App, Main, Server};
use crate::pulls_scenes;
use crate::scenes::{self, Scene};

pub const ALL: &[(&str, Scene)] = &[
    ("pulls-stacks", |app| page(app, false)),
    ("pulls-stacks-dark", |app| page(app, true)),
];

/// `#40` under `#42` in one stack, and `#44` the middle of another.
#[must_use]
pub fn listing(involvement: &str) -> Value {
    let mut listing = pulls_scenes::listing(involvement);
    for row in listing["entries"].as_array_mut().into_iter().flatten() {
        let (number, position, size) = match row["number"].as_u64() {
            Some(40) => (7, 1, 2),
            Some(42) => (7, 2, 2),
            Some(44) => (9, 2, 3),
            _ => continue,
        };
        row["stack"] =
            json!({"number": number, "position": position, "size": size, "base": "main"});
    }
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
