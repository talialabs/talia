//! An agent that waits for more than an approval or an answer (`scenes.rs`).

use talia_native_client::thread::{Kind, RunStatus, Status};

use crate::app::App;
use crate::scenes::{answer, item, show, thread_of, user};

/// A kind the app has no screen for, once over and once waited for.
pub(crate) fn unshown(app: &mut App, dark: bool) {
    let items = vec![
        user("ask", "r0", "Publish the tide tables."),
        item("over", "r0", Status::Done, Kind::Unshown),
        answer("done", "r0", "They are published."),
        user("again", "r1", "Now the ones for next year."),
        item("waits", "r1", Status::Running, Kind::Unshown),
    ];
    let runs = [("r0", RunStatus::Completed), ("r1", RunStatus::Running)];
    show(app, dark, thread_of(items, &runs));
}
