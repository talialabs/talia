//! Scenes of the other ways of sending: what was put aside, a send that waits for its file, and
//! the suggested next prompt.

use serde_json::json;
use talia_native_client::thread::RunStatus;

use crate::app::{App, Main};
use crate::scenes::{NOW, answer, show, thread_of, user};

fn open(app: &mut App, dark: bool) -> Option<&mut Main> {
    let items = vec![
        user("ask", "r1", "Why does the fog signal start so late?"),
        answer(
            "said",
            "r1",
            "It waits for two readings below the limit before it starts.",
        ),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
    app.main_mut()
}

pub(crate) fn stash(app: &mut App, dark: bool) {
    let Some(main) = open(app, dark) else {
        return;
    };
    for (ago, words) in [
        (26 * 60, "Ask the harbour office for last winter's readings"),
        (4, "Then write down why the limit is what it is"),
    ] {
        main.note_ways_time(NOW - ago * 60_000);
        main.set_draft_words(words);
        main.stash_key();
    }
    main.note_ways_time(NOW);
    main.toggle_stash_menu();
}

/// The same, with the first one's cross pressed.
pub(crate) fn stash_asked(app: &mut App, dark: bool) {
    stash(app, dark);
    let Some(main) = app.main_mut() else { return };
    let first = main.stashed().first().map(|one| one.thread.clone());
    main.ask_delete_stashed(first.as_deref());
}

pub(crate) fn held(app: &mut App, dark: bool) {
    let Some(main) = open(app, dark) else {
        return;
    };
    main.set_draft_words("Compare it with these readings");
    main.attach_file("readings-of-january.csv", b"07:00,4\n".to_vec());
    if let Some(thread) = main.thread_id().map(str::to_owned) {
        main.hold(&thread, false, None);
    }
}

pub(crate) fn suggestion(app: &mut App, dark: bool) {
    let Some(main) = open(app, dark) else {
        return;
    };
    main.set_config(&json!({"settings": {"promptSuggestionsEnabled": true}}));
    main.show_suggestion("Start the signal with the first reading");
}
