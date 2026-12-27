//! Messages over the window wherever the user is, and what a screen reader is told: made-up data for its pictures.

use crate::app::alerts::Told;
use talia_native_client::alerts::{Alert, Kind, Status};
use talia_native_client::notices::undo::Done;

use crate::app::App;
use crate::app::notices::Notice;
use crate::app::settings::Page;
use crate::scenes::{self, Scene};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("notices", |app| notices(app, false)),
    ("notices-dark", |app| notices(app, true)),
    ("notices-settings", settings),
    ("notices-undo", |app| undo(app, false)),
    ("notices-undo-dark", |app| undo(app, true)),
    ("notices-thread", thread),
    ("dock-icon", |app| dock_icon(app, false, false)),
    ("dock-icon-dark", |app| dock_icon(app, true, false)),
    ("dock-icon-failed", |app| dock_icon(app, false, true)),
    ("dock-icon-failed-dark", |app| dock_icon(app, true, true)),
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

/// The Dock still has the icon from before the letter t.
fn dock_icon(app: &mut App, dark: bool, failed: bool) {
    start(app, dark);
    app.show_dock_icon(failed);
}

/// An error behind which Settings is open.
fn settings(app: &mut App) {
    start(app, true);
    let Some(main) = app.main_mut() else { return };
    main.open_settings(Page::Appearance);
    main.notify(Notice::error("Failed to remove project").text("The project has threads."));
}

/// Two threads that were just settled, as the foot of the sidebar offers to undo it.
fn undo(app: &mut App, dark: bool) {
    start(app, dark);
    let Some(main) = app.main_mut() else { return };
    let rows: Vec<_> = main.view.shell.threads.iter().take(2).cloned().collect();
    for row in rows {
        let undoable = main.undoable(Done::Settled, &row, false);
        main.offer_undo(undoable);
    }
}

/// Another thread that finished, and one that asks.
fn thread(app: &mut App) {
    start(app, false);
    let Some(main) = app.main_mut() else { return };
    let told = [
        ("t4", Kind::Completion, Status::Ready),
        ("t2", Kind::Input, Status::Approval),
    ];
    for (id, kind, status) in told {
        let title = main.view.shell.thread(id).map(|row| row.title.clone());
        let of = Told {
            server: String::new(),
            thread: id.to_owned(),
        };
        let alert = Alert {
            thread: id.to_owned(),
            kind,
            status,
            body: title.unwrap_or_default(),
            visited_at: None,
        };
        main.toast(of, alert);
    }
}
