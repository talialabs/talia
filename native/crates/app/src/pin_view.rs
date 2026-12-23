//! The pin of a machine's row (`ProjectPinButton`), in every list of machines.

use rune::{El, el, icon};

use crate::app::App;
use crate::icons;
use crate::look::Look;

/// A button that pins the machine `id` or takes its pin, and leaves the row's own choice alone.
pub(crate) fn pin(look: &Look, key: String, id: &str, name: &str, pinned: bool) -> El {
    let words = if pinned {
        format!("Unpin {name}")
    } else {
        format!("Pin {name}")
    };
    let id = id.to_owned();
    el().key(key)
        .size(20.0, 20.0)
        .radius(5.0)
        .center()
        .role("button")
        .label(words.clone())
        .help(words)
        .hover_fill(look.hover)
        .child(icon(&icons::PIN, 13.0).color(if pinned { look.text } else { look.faint }))
        .on_press(move |app: &mut App| app.pin_machine(&id, !pinned))
}
