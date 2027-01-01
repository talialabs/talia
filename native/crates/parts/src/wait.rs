//! Words in the place of what is still to come, as "Loading changes...". Most of it is there before
//! anybody could read them, and words that are gone again after a few pictures only flicker. So
//! they come after a moment, and go at once.

use rune::{Anim, El, Transition};

use crate::values::{USUAL, even};

/// How long the place stays empty first, in seconds.
pub const MOMENT: f32 = 0.15;

/// `words`, or a cover over what stays meanwhile, under a `key` of their own: what comes in their
/// place must not take over their element.
///
/// They wait also in a page that lands at once. In a drawing that lands the whole window, as the
/// first one does, Rune lets nothing wait.
#[must_use]
pub fn after_a_moment(key: &'static str, words: El) -> El {
    words
        .key(key)
        .transition(Transition::asymmetric(
            Transition::opacity(),
            Transition::none(),
        ))
        .transition_motion(even(USUAL), Anim::INSTANT)
        .enter_delay(MOMENT)
        .animated_changes()
}
