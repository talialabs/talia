//! A made-up fork (`scenes.rs`).

use std::collections::HashMap;
use std::sync::Arc;

use talia_native_client::forks::Origins;
use talia_native_client::thread::{Kind, RunStatus, Status};

use crate::app::App;
use crate::scenes::{answer, item, show, thread_of, user};

/// A thread that goes on from another: what it has from there, the line that says so, and a turn of
/// its own.
pub(crate) fn forked(app: &mut App, dark: bool) {
    let marker = Kind::Fork {
        thread: "t2".into(),
        from: true,
    };
    let items = vec![
        user("ask", "r0", "Why does the fog signal start so late?"),
        answer("old", "r0", "It waits for two readings below the limit."),
        item("marker", "", Status::Done, marker),
        user("again", "r1", "Try it with one reading instead."),
        answer("new", "r1", "It now starts with the first reading."),
    ];
    let mut thread = thread_of(items, &[("r1", RunStatus::Completed)]);
    thread.origins = Arc::new(Origins {
        inherited: HashMap::from([("old".to_owned(), "t2".to_owned())]),
        ..Origins::default()
    });
    show(app, dark, thread);
}
