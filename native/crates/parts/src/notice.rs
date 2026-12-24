//! What tells the person something from over the window, or beside a list, and goes by itself.

use rune::{Curve, Edge, El, Transition};

use crate::values::{OFFER, SLIDE, quick, slide};

/// The messages of a stack step back, and close up, on this.
#[must_use]
pub fn curve() -> Curve {
    slide(SLIDE)
}

/// A message of the stack (`ui/toast.tsx`): in from the window's edge, and out to it while it
/// fades.
#[must_use]
pub fn message(card: El) -> El {
    card.transition(Transition::move_edge(Edge::Trailing))
        .transition_motion(curve(), curve())
}

/// A line that offers something for a while (`SidebarThreadUndoNotice.tsx`): it fades in and out
/// where it stands.
#[must_use]
pub fn offer(line: El) -> El {
    line.transition(Transition::opacity())
        .transition_motion(quick(OFFER), quick(OFFER))
}
