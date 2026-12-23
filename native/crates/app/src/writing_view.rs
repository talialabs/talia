//! What the message field takes that is not typed into it: a paste.

use rune::{ClipboardContent, KeyEvent, Tx};

use crate::app::App;
use crate::keys;

/// A paste into the field. True when it was taken here; pictures and files are not text.
pub fn pasted(app: &mut App, content: &ClipboardContent, _: &mut Tx) -> bool {
    let now = app.time();
    let Some(main) = app.main_mut() else {
        return false;
    };
    let taken = main.paste_text(content.text(), true);
    if taken {
        main.typed(now);
    }
    taken
}

/// Ctrl or ⌘ with Shift and V pastes as plain text: a long text stays in the message.
pub fn key(app: &mut App, event: &KeyEvent, tx: &mut Tx) -> bool {
    if !(event.mods.cmd && event.mods.shift && keys::letter(event) == Some('v')) {
        return false;
    }
    let Some(main) = app.main() else {
        return false;
    };
    let (pane, thread) = (main.pane(), main.thread_id().map(str::to_owned));
    tx.read_clipboard(move |app: &mut App, content, _| {
        let now = app.time();
        let Some(main) = app.main_mut() else {
            return;
        };
        main.in_pane(pane, |main| {
            // The clipboard was asked for in this thread.
            if main.thread_id() == thread.as_deref() {
                main.paste_plain(content.text());
                main.typed(now);
            }
        });
    });
    true
}
