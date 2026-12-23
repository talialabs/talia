//! Messages over the window wherever the user is, and what a screen reader is told: made-up data for its pictures.

use crate::app::App;
use crate::app::notices::Notice;
use crate::app::settings::Page;
use crate::scenes::{self, Scene};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("notices", |app| notices(app, false)),
    ("notices-dark", |app| notices(app, true)),
    ("notices-settings", settings),
];

fn start(app: &mut App, dark: bool) {
    let items = vec![scenes::answer(
        "answer",
        "r1",
        "The signal now starts at once.",
    )];
    let runs = [("r1", talia_native_client::thread::RunStatus::Completed)];
    scenes::show(app, dark, scenes::thread_of(items, &runs));
}

/// One of each, the newest on top.
fn notices(app: &mut App, dark: bool) {
    start(app, dark);
    let Some(main) = app.main_mut() else { return };
    main.notify(Notice::loading("Cloning repository…").text("github.com/example/lighthouse"));
    main.notify(Notice::success("Thread archived").action("Undo", |_| ()));
    main.notify(
        Notice::error("Failed to rename thread").text("The server did not confirm it in time."),
    );
}

/// An error behind which Settings is open.
fn settings(app: &mut App) {
    start(app, true);
    let Some(main) = app.main_mut() else { return };
    main.open_settings(Page::Appearance);
    main.notify(Notice::error("Failed to remove project").text("The project has threads."));
}
