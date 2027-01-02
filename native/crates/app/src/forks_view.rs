//! The button under an answer that forks from it, and the line that says where a fork was made.

mod lineage;
mod side;
mod subagents;

pub(crate) use lineage::actions_menu as lineage_menu;
pub(crate) use lineage::hover_card as agent_card;
pub use lineage::section as lineage;
pub use side::beside as beside_pane;
pub(crate) use side::reconnecting;
pub(crate) use side::{SIDE_FIELD, SIDE_PANE, pasted_in as side_pasted, timeline as side_timeline};
pub use side::{actions as side_actions, composer_key, pane as side_pane, section as side_chats};
pub use subagents::panel as subagents;

use rune::{El, row, text};

use crate::app::App;
use crate::look::Look;
use crate::{icons, keys};

/// `busy`: its fork is under way.
pub fn button(look: &Look, item: &str, busy: bool) -> El {
    let item = item.to_owned();
    let button = crate::rows::small("Fork from this response", &icons::FORK)
        .unavailable(busy)
        .build(look.paint())
        .key("fork-answer");
    if busy {
        return button;
    }
    button.on_press(keys::answers(move |app| {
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
    row().pt(2.0).pb(10.0).child(
        crate::rows::work_line(&icons::FORK, look.muted)
            .key("forked")
            .role("button")
            .focusable(true)
            .label(action)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| {
                if let Some(main) = app.main_mut() {
                    main.open_forked(&thread);
                }
            })
            .child(text(words).font(crate::look::WORK).color(look.muted)),
    )
}
