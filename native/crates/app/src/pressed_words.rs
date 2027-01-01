//! Small words that are pressed in a conversation, a viewer and the side panel. What does something
//! is a grey button, and only what leads to another place is a link, in the blue of every link.
//! Words in a toolbar, on a whole line that is pressed and in a card that asks something have looks
//! of their own.

use rune::{El, row};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::link::Link;

use crate::look::{Look, SMALL};

/// "Show more", "Try again": what changes something where it stands.
pub(crate) fn act(words: impl Into<String>) -> Button {
    Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Compact)
}

/// "Open chat": what leads to another place.
pub(crate) fn place(look: &Look, words: &str) -> Link {
    Link::new(words).font(SMALL).ink(look.link)
}

/// The `button` of this `key` under the rows of a list, as far in as their words are. Its place has
/// a key too: rows come and go over it with the press, and the keyboard stays on it.
pub(crate) fn below_rows(key: &str, side: f32, button: El) -> El {
    row().key(format!("{key}-row")).px(side).child(button)
}
