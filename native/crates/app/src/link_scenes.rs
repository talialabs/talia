//! An agent that asks for a link to another machine (`scenes.rs`).

use talia_native_client::link_request::{Asked, State};
use talia_native_client::thread::{Kind, RunStatus, Status};

use crate::app::App;
use crate::scenes::{item, show, thread_of, user};

fn card(state: State, url: Option<&str>) -> Kind {
    Kind::Link(Box::new(Asked {
        thread: "t1".into(),
        state,
        url: url.map(str::to_owned),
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
    if let Some(main) = app.main_mut() {
        main.open_link_dialog("waits");
    }
}
