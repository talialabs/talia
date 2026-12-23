//! The list of recent threads: made-up data for its pictures.

use crate::app::App;
use crate::scenes::{self, Scene};

pub(crate) const ALL: &[(&str, Scene)] = &[
    ("recent-threads", |app| list(app, false)),
    ("recent-threads-dark", |app| list(app, true)),
];

fn list(app: &mut App, dark: bool) {
    let items = vec![scenes::answer(
        "answer",
        "r1",
        "The signal now starts at once.",
    )];
    let runs = [("r1", talia_native_client::thread::RunStatus::Completed)];
    scenes::show(app, dark, scenes::thread_of(items, &runs));
    app.draw_recent_threads();
}
