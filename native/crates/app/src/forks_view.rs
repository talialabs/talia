//! The button under an answer that forks from it, and the line that says where a fork was made.

mod lineage;
mod side;
mod subagents;

pub(crate) use lineage::hover_card as agent_card;
pub use lineage::section as lineage;
pub use side::beside as beside_pane;
pub use side::{actions as side_actions, composer_key, pane as side_pane, section as side_chats};
pub use subagents::panel as subagents;

use rune::{El, icon, row, text};

use crate::app::App;
use crate::look::{Look, SMALL};
use crate::{icons, keys};

/// `busy`: its fork is under way.
pub fn button(look: &Look, item: &str, busy: bool) -> El {
    let item = item.to_owned();
    let button = row()
        .key("fork-answer")
        .size(24.0, 24.0)
        .radius(8.0)
        .center()
        .role("button")
        .focusable(true)
        .label("Fork from this response")
        .child(icon(&icons::FORK, 12.0).color(look.muted));
    if busy {
        return button.aria_disabled(true).opacity(0.45);
    }
    button
        .hover_fill(look.hover)
        .on_press(keys::answers(move |app| {
            if let Some(main) = app.main_mut() {
                main.fork(&item);
            }
        }))
}

/// `V2LifecycleRow` for a `fork` item. `from`: this thread goes on from that one.
pub fn marker(look: &Look, thread: &str, from: bool) -> El {
    let (words, action) = if from {
        ("Forked from conversation", "Open source conversation")
    } else {
        ("Conversation fork", "Open fork")
    };
    let thread = thread.to_owned();
    row().pb(8.0).child(
        row()
            .key("forked")
            .h(24.0)
            .gap(10.0)
            .items_center()
            .radius(6.0)
            .role("button")
            .focusable(true)
            .label(action)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_forked(&thread);
                }
            })
            .child(icon(&icons::FORK, 14.0).color(look.muted))
            .child(text(words).font(SMALL).color(look.muted)),
    )
}
