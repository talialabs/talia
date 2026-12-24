//! What moves when nobody pressed anything.
//!
//! Rune lets a press, a key or the pointer move things by itself. What a server says or a timer
//! brings lands at once unless it asks to move, and most of it should: streamed words, and the
//! buttons of a question, must not slide under the pointer. So a change that is to be seen asks
//! ([`move_with`]), the window holds everything still ([`still`]), and only the parts that are
//! meant to move do ([`moves`]).

use rune::{Anim, El, Tx};

/// The next drawing moves on `curve`, whatever caused it. The window has to be [`still`] in it.
pub fn move_with(tx: &mut Tx, curve: impl Into<Anim>) {
    tx.motion_curve(curve);
    tx.animated();
}

/// The window in a drawing that news move: all of it lands at once but what [`moves`].
#[must_use]
pub fn still(window: El) -> El {
    window.instant_changes()
}

/// A part of the window that moves also where the rest is [`still`].
#[must_use]
pub fn moves(part: El) -> El {
    part.animated_changes()
}
