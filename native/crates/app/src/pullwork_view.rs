//! The buttons of a thread's pull request: "Resolve", "Ready" and "Fix", beside the card's row and
//! on its page.

use rune::{El, row};
use rune_kit::{Button, ButtonVariant};
use talia_native_client::pullwork::{self, Action};

use crate::app::pullwork::{At, Task};
use crate::app::{App, Main};
use crate::look::Look;

fn button(
    look: &Look,
    key: &str,
    words: &str,
    help: &str,
    busy: bool,
    run: impl Fn(&mut Main) + 'static,
) -> El {
    Button::new(words)
        .variant(ButtonVariant::Neutral)
        .disabled(busy)
        .on_press(move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                run(main);
            }
        })
        .build(&look.kit)
        .key(key.to_owned())
        .help(help.to_owned())
}

fn resolve(look: &Look, at: At, key: &str, words: &str) -> El {
    button(
        look,
        key,
        words,
        "Resolve the conflicts in this thread",
        false,
        move |main| main.hand_off(at, Task::Resolve),
    )
}

fn ready(look: &Look, main: &Main, at: At, key: &str, words: &str) -> El {
    let busy = main.marking_ready(at);
    let words = if busy { "Marking..." } else { words };
    button(
        look,
        key,
        words,
        "Mark this pull request as ready for review",
        busy,
        move |main| main.mark_ready(at),
    )
}

/// The card's row, with what can be done at once beside it.
pub fn card(look: &Look, main: &Main, pull: El) -> El {
    let offered = main.pullwork_detail(At::Card).and_then(pullwork::action);
    let action = match offered {
        Some(Action::Resolve) if main.hands_off() => Some(resolve(
            look,
            At::Card,
            "pull-card-resolve",
            "Resolve",
        )),
        Some(Action::Ready) => Some(ready(look, main, At::Card, "pull-card-ready", "Ready")),
        Some(Action::Fix) if main.hands_off() => Some(button(
            look,
            "pull-card-fix",
            "Fix",
            "Fix the failing checks in this thread",
            false,
            |main| main.hand_off(At::Card, Task::Fix),
        )),
        _ => None,
    };
    let Some(action) = action else {
        return pull;
    };
    row()
        .key("thread-pull-line")
        .items_center()
        .gap(6.0)
        .pr(4.0)
        .child(pull.grow(1.0).min_w(0.0))
        .child(action)
}

/// What the page's card about merging offers besides.
pub fn page(look: &Look, main: &Main) -> Option<El> {
    let detail = main.pullwork_detail(At::Page)?;
    let mut buttons = Vec::new();
    if pullwork::conflicting(detail) && main.hands_off() {
        buttons.push(resolve(
            look,
            At::Page,
            "pull-resolve",
            "Resolve conflicts",
        ));
    }
    if pullwork::may_mark_ready(detail) {
        buttons.push(ready(
            look,
            main,
            At::Page,
            "pull-ready",
            "Ready for review",
        ));
    }
    (!buttons.is_empty()).then(|| row().key("pull-work").gap(8.0).children(buttons))
}
