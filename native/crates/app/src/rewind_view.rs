//! "Edit from here": the button under a sent message, and what it asks before anything is thrown
//! away (`RevertConfirmHost`).

use rune::El;
use talia_native_client::rewind::{self, Restore};
use talia_native_parts::button::Variant;
use talia_native_parts::dialog::Question;

use crate::app::{App, Main};
use crate::keys;
use crate::look::Look;

fn cancel(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.cancel_rewind();
    }
}

fn confirm(app: &mut App, files: bool) {
    if let Some(main) = app.main_mut() {
        main.confirm_rewind(files);
    }
}

/// Its three buttons stand in one row.
const WIDE: f32 = 480.0;

/// The confirmation over the window, when one is asked for.
pub fn overlay(look: &Look, main: &Main) -> Option<El> {
    let restore = main.rewind_question()?;
    let (label, about) = match restore {
        Some(Restore::Repositories) => (rewind::RESTORE_REPOSITORIES, rewind::ABOUT_REPOSITORIES),
        _ => (rewind::RESTORE, rewind::ABOUT),
    };
    let files = keys::act("rewind-files", label, |app, _| confirm(app, true))
        .variant(Variant::DestructiveOutline)
        .disabled(restore.is_none());
    let keep = keys::act("rewind-keep", rewind::KEEP, |app, _| confirm(app, false));
    let no = ("rewind-cancel", "Cancel", cancel);
    let question = Question::new(
        "rewind-backdrop",
        "rewind-confirm",
        rewind::TITLE,
        cancel,
        no,
    );
    Some(
        question
            .wide(WIDE)
            .words(about)
            .act(files)
            .act(keep)
            .build(look.paint()),
    )
}
