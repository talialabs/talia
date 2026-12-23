//! An agent that asks for a secret (`scenes.rs`).

use talia_native_client::secret::{Input, Request, State};
use talia_native_client::thread::{Kind, RunStatus, Status};

use crate::app::App;
use crate::scenes::{item, show, thread_of, user};

fn input(key: &str, label: &str, placeholder: &str, secret: bool, optional: bool) -> Input {
    Input {
        key: key.into(),
        label: label.into(),
        placeholder: placeholder.into(),
        secret,
        optional,
    }
}

fn request(label: &str, inputs: Vec<Input>, state: State) -> Request {
    Request {
        thread: "t1".into(),
        label: label.into(),
        reason: "To publish the tables I need a key. Make one at \
                 https://tides.example.com/keys."
            .into(),
        url: None,
        named: inputs.len() > 1,
        inputs,
        file: true,
        state,
        elsewhere: false,
    }
}

fn one(label: &str, state: State) -> Request {
    let typed = input("", label, "Paste the secret", true, false);
    request(label, vec![typed], state)
}

fn scene(app: &mut App, dark: bool, waits: Request) {
    let line = |id: &str, label: &str, state| {
        let kind = Kind::Secret(Box::new(one(label, state)));
        item(id, "r0", Status::Done, kind)
    };
    let mut elsewhere = one("MAP_TOKEN", State::Pending);
    elsewhere.elsewhere = true;
    let items = vec![
        user("ask", "r0", "Publish the tide tables."),
        line("saved", "TIDE_KEY", State::Saved),
        line("declined", "A password", State::Declined),
        line("ended", "A code", State::Ended),
        item(
            "there",
            "r0",
            Status::Done,
            Kind::Secret(Box::new(elsewhere)),
        ),
        item(
            "waits",
            "r0",
            Status::Running,
            Kind::Secret(Box::new(waits)),
        ),
    ];
    let runs = [("r0", RunStatus::Running)];
    show(app, dark, thread_of(items, &runs));
}

pub(crate) fn asked(app: &mut App, dark: bool) {
    scene(app, dark, one("PUBLISH_KEY", State::Pending));
}

pub(crate) fn fields(app: &mut App, dark: bool) {
    let inputs = vec![
        input("email", "Email", "you@example.com", false, false),
        input("password", "Password", "", true, false),
        input("code", "One-time code (optional)", "", true, true),
    ];
    let mut asked = request("The tide office login", inputs, State::Pending);
    asked.file = false;
    scene(app, dark, asked);
}
