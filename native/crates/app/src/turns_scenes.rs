//! Made-up threads for what is done with a turn (`scenes.rs`).

use talia_native_client::thread::{Kind, Queued, RunStatus, Status};

use crate::app::App;
use crate::scenes::{answer, item, show, thread_of, user};

const PLAN: &str = "# Start the fog signal at once

## Summary

The signal waits for two readings below the limit. It should start with the first one.

1. Read the limit from the station's settings instead of the constant.
2. Start with the first reading below it.
3. Stop only after two clear readings, so that a gap does not silence it.

## Steps

- `signal.rs`: a new state for one clear reading.
- `tests/signal.rs`: fog that flickers, and a clear night.
- The manual's limit of 30 seconds goes into a test.

```rust
enum Signal {
    Silent,
    Sounding { clear: u8 },
}
```

Nothing else reads the state, so no other module changes.";

/// A proposed plan that is too long to be shown whole.
pub(crate) fn plan(app: &mut App, dark: bool) {
    let kind = Kind::Plan {
        text: PLAN.into(),
        streaming: false,
    };
    let items = vec![
        user(
            "ask",
            "r1",
            "Plan how to make the fog signal start at once.",
        ),
        answer("first-words", "r1", "Here is what I would do."),
        item("proposed", "r1", Status::Done, kind),
    ];
    show(app, dark, thread_of(items, &[("r1", RunStatus::Completed)]));
}

/// With the list of its actions open.
pub(crate) fn plan_menu(app: &mut App) {
    plan(app, false);
    app.downloads = Some("/home/keeper/Downloads".into());
    if let Some(main) = app.main_mut() {
        main.open_plan_menu("proposed");
    }
}

/// Asked where to save it, after a save that failed.
pub(crate) fn plan_save(app: &mut App) {
    plan_menu(app);
    if let Some(main) = app.main_mut() {
        main.ask_where_to_save_plan();
        if let Some(save) = &mut main.turns.plan_save {
            save.error = Some("Could not save plan. The folder cannot be written.".into());
        }
    }
}

/// A context compacted, one that could not be, and one under way.
pub(crate) fn compact(app: &mut App, dark: bool) {
    let line = |id: &str, run: &str, words: &str, failure: Option<&str>, running| {
        let kind = Kind::Compaction {
            words: words.into(),
            failure: failure.map(Into::into),
            running,
        };
        item(id, run, Status::Done, kind)
    };
    let done = "Context compacted 37.3K \u{2192} 4.84K tokens";
    let items = vec![
        user("ask", "r1", "When did the fog come in?"),
        answer("said", "r1", "A little after four, from the east."),
        user("first", "r2", "/compact"),
        line("done", "r2", done, None, false),
        user("second", "r3", "/compact"),
        line(
            "failed",
            "r3",
            "Context compaction failed",
            Some("Too few messages to summarize."),
            false,
        ),
        user("third", "r4", "/compact"),
        line("going", "r4", "Compacting context", None, true),
    ];
    let runs = [
        ("r1", RunStatus::Completed),
        ("r2", RunStatus::Completed),
        ("r3", RunStatus::Completed),
        ("r4", RunStatus::Running),
    ];
    show(app, dark, thread_of(items, &runs));
}

fn waiting(app: &mut App, dark: bool, texts: &[&str]) {
    let items = vec![
        user("ask", "r1", "Make the fog signal start at once."),
        answer("first-words", "r1", "Reading how it decides when to start."),
    ];
    let mut thread = thread_of(items, &[("r1", RunStatus::Running)]);
    let queued = texts.iter().enumerate().map(|(at, text)| Queued {
        run: format!("r{}", at + 2),
        text: (*text).into(),
        attachments: 0,
        editable: true,
    });
    thread.queued = queued.collect::<Vec<_>>().into();
    show(app, dark, thread);
}

const NEXT: [&str; 4] = [
    "Then update the notes for the keeper.",
    "Run the tests for a clear night too.",
    "Say what changed in the manual.",
    "Open a pull request.",
];

/// More messages wait than are shown at once.
pub(crate) fn queue(app: &mut App, dark: bool) {
    waiting(app, dark, &NEXT);
}

/// One of them is being written anew in the message field.
pub(crate) fn queue_edit(app: &mut App) {
    waiting(app, false, &NEXT[..3]);
    if let Some(main) = app.main_mut() {
        main.edit_queued("r3");
    }
}
