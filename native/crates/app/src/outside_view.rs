//! Opening from outside: links, prompts, folders and files, and only one running app: what is drawn.

use rune::{El, col, text};

use crate::app::Main;
use crate::look::{Look, TINY};

/// Under what a link wrote into the message field, until the person touches the field.
pub fn linked(look: &Look, main: &Main) -> Option<El> {
    main.holds_linked().then(|| {
        let words = "This text came from a link. Read it: Return sends it only after you click in \
                     the message.";
        col()
            .key("from-link")
            .role("note")
            .px(14.0)
            .pt(8.0)
            .child(text(words).font(TINY).color(look.muted).wrap())
    })
}
