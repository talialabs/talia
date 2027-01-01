//! What lies over the window, in one place: a press on it ends there, and one beside an open list
//! closes the list. (`tests/it/float_ground.rs` looks for what forgot it, over all scenes.)

use rune::{El, IntoPressHandler};
use talia_native_parts::popover;
use talia_native_parts::searched::{Search, Searched};

use crate::app::App;
use crate::left::Left as _;
use crate::look::Look;

/// What closes an open list on a press beside it, or a second one on its button, which has the
/// keyboard then. The list stands under or over `anchor`, which is that button, or stands in it or
/// round it.
///
/// It is cut where what it is put into is cut: inside a pane that clips, a press in the sidebar
/// still acts and leaves the list open. Never put it straight into something that scrolls, which
/// would count its size as its own length.
pub(crate) fn scrim<M>(
    key: &'static str,
    anchor: impl Into<String>,
    close: impl IntoPressHandler<M>,
) -> El {
    popover::scrim_back(key, anchor, close)
}

/// The button of a list with a search field whose `search` says whether it is open. The list goes into
/// `layers` while it is, and closes when the keyboard leaves it.
pub(crate) fn searched(
    look: &Look,
    list: Searched<App>,
    search: &Search,
    button: El,
    layers: &mut Vec<El>,
) -> El {
    let close = list.closes();
    let (button, list) = list.under(look.paint(), search, button);
    if let Some([beside, list]) = list {
        layers.extend([beside, list.closes_when_left(close)]);
    }
    button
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
