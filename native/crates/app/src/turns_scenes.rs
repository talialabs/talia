//! Made-up threads for what is done with a turn (`scenes.rs`).

use talia_native_client::thread::{Kind, RunStatus, Status};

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
