//! What tells the person something from over the window, or beside a list, and goes by itself.

use rune::{Curve, Edge, El, Transition};

use crate::values::{OFFER, SLIDE, ease, quick, slide};

/// The messages of a stack step back, and close up, on this.
#[must_use]
pub fn curve() -> Curve {
    slide(SLIDE)
}

/// Out over the window's edge, from which it stands `inset` away.
fn past_the_edge(inset: f32) -> Transition {
    Transition::move_edge(Edge::Trailing).combined(Transition::offset(inset, 0.0))
}

fn moves(what: El) -> El {
    what.transition_motion(curve(), curve())
        .transition_opacity_motion(ease(SLIDE), ease(SLIDE))
}

/// A message of the stack (`ui/toast.tsx`), which stands `inset` from the window's edge: in from
/// there, and out again while it fades.
#[must_use]
pub fn message(card: El, inset: f32) -> El {
    moves(card.transition(past_the_edge(inset)))
}

/// The stack of messages. It is there only while it has one: it comes without a movement of its
/// own, and the last message leaves with it.
#[must_use]
pub fn stack(messages: El, inset: f32) -> El {
    let stands = Transition::offset(0.0, 0.0);
    moves(messages.transition(Transition::asymmetric(stands, past_the_edge(inset))))
}

/// A line that offers something for a while (`SidebarThreadUndoNotice.tsx`): it fades in and out
/// where it stands.
#[must_use]
pub fn offer(line: El) -> El {
    line.transition(Transition::opacity())
        .transition_motion(quick(OFFER), quick(OFFER))
}
