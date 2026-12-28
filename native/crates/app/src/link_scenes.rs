//! An agent that asks for a link to another machine (`scenes.rs`).

use serde_json::json;
use talia_native_client::link_request::{Asked, State};
use talia_native_client::secret;
use talia_native_client::thread::{Kind, RunStatus, Status};

use crate::app::App;
use crate::scenes::{answer_call, item, show, thread_of, user};

fn card(state: State, url: Option<&str>) -> Kind {
    Kind::Link(Box::new(Asked {
        thread: "t1".into(),
        state,
        url: url.map(str::to_owned),
        machine: None,
        reason: "The build of the tide tables needs the studio machine.".into(),
        hint: None,
        access: None,
    }))
}

pub(crate) fn asked(app: &mut App, dark: bool) {
    let line = |id: &str, state| item(id, "r0", Status::Done, card(state, None));
    let linked = State::Linked {
        target: Some("Studio".into()),
        access: Some("full-access".into()),
    };
    let items = vec![
        user("ask", "r0", "Link the studio machine."),
        line("linked", linked),
        line("declined", State::Declined),
        line("failed", State::Failed(Some("the code has expired".into()))),
        line("ended", State::Ended),
        line("there", State::Elsewhere),
        item(
            "waits",
            "r0",
            Status::Running,
            card(State::Pending, Some("https://studio.tail.example/pair")),
        ),
    ];
    let runs = [("r0", RunStatus::Running)];
    show(app, dark, thread_of(items, &runs));
}

pub(crate) fn dialog(app: &mut App, dark: bool) {
    asked(app, dark);
    app.review_link("waits");
    if let Some(main) = app.main_mut() {
        answer_call(main, "peerLinks.list", json!({"links": []}));
    }
}

/// A thread whose agent asks for a machine in its own words, or for the one at an address.
pub(crate) fn wanted(app: &mut App, dark: bool, hint: Option<&str>, url: Option<&str>) {
    let mut card = card(State::Pending, url);
    if let Kind::Link(asked) = &mut card {
        asked.hint = hint.map(str::to_owned);
        // More than a link gets by itself.
        asked.access = hint.map(|_| "full-access".to_owned());
    }
    let items = vec![
        user("ask", "r0", "Run the long build somewhere else."),
        item("waits", "r0", Status::Running, card),
    ];
    show(app, dark, thread_of(items, &[("r0", RunStatus::Running)]));
}

/// What stands right of another thread: a thread that asks for a link and for a secret, both under
/// its own id.
pub(crate) fn beside(app: &mut App, dark: bool) {
    let asked = Asked {
        thread: "t3".into(),
        state: State::Pending,
        url: Some("https://studio.tail.example/pair".into()),
        machine: None,
        reason: "The build of the tide tables needs the studio machine.".into(),
        hint: None,
        access: None,
    };
    let secret = secret::Request {
        thread: "t3".into(),
        label: "PUBLISH_KEY".into(),
        reason: "To publish the tables I need a key.".into(),
        url: None,
        inputs: vec![secret::Input {
            key: String::new(),
            label: "PUBLISH_KEY".into(),
            placeholder: "Paste the secret".into(),
            secret: true,
            optional: false,
        }],
        named: false,
        file: true,
        state: secret::State::Pending,
        elsewhere: false,
    };
    let card = |id: &str, kind| item(id, "r0", Status::Running, kind);
    let items = vec![
        user("ask", "r0", "Publish from the studio machine."),
        card("secret-beside", Kind::Secret(Box::new(secret))),
        card("link-beside", Kind::Link(Box::new(asked))),
    ];
    show(app, dark, thread_of(items, &[("r0", RunStatus::Running)]));
}
