//! What lies over the window, in one place: a press on it ends there, and one beside an open list
//! closes the list. (`tests/it/float_ground.rs` looks for what forgot it, over all scenes.)

use rune::{El, IntoPressHandler, el};

use crate::app::App;

/// Farther than any window reaches: the closing layer starts at the window's corner whatever it is
/// put into, so a share of that would end too early.
const FAR: f32 = 16_384.0;

/// What closes an open list on a press beside it. The list stands under or over `anchor`.
///
/// It is cut where what it is put into is cut: inside a pane that clips, a press in the sidebar
/// still acts and leaves the list open. Never put it straight into something that scrolls, which
/// would count its size as its own length.
pub(crate) fn scrim<M>(
    key: &'static str,
    anchor: impl Into<String>,
    close: impl IntoPressHandler<M>,
) -> El {
    el().key(key)
        .a11y_hidden()
        .absolute(0.0, 0.0)
        .size(FAR, FAR)
        .anchored_backdrop(anchor)
        .on_press(close)
}

pub(crate) trait Floats {
    /// A surface over the window: every press on it that nothing in it takes ends here, and the
    /// keyboard stays where it was.
    fn surface(self, role: &'static str) -> Self;
}

impl Floats for El {
    fn surface(self, role: &'static str) -> Self {
        self.preserve_focus_on_press(true)
            .on_press(|_: &mut App| {})
            // After it: something that takes a press is a button by itself.
            .role(role)
    }
}
