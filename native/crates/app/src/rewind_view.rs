//! "Edit from here": the button under a sent message, and what it asks before anything is thrown
//! away (`RevertConfirmHost`).

use rune::El;
use talia_native_client::rewind::{self, Restore};
use talia_native_parts::button::Variant;
use talia_native_parts::dialog::{Act, Question};

use crate::app::{App, Main};
use crate::keys::meant_for;
use crate::look::Look;

fn cancel(app: &mut App) {
    if let Some(main) = app.main_mut() {
        main.cancel_rewind();
    }
}

/// The confirmation over the window, when one is asked for.
pub fn overlay(look: &Look, main: &Main) -> Option<El> {
    let restore = main.rewind_question()?;
    let (label, about) = match restore {
        Some(Restore::Repositories) => (rewind::RESTORE_REPOSITORIES, rewind::ABOUT_REPOSITORIES),
        _ => (rewind::RESTORE, rewind::ABOUT),
    };
    // Not by the second press of a double one on what opened the question.
    let files = Act::new(
        "rewind-files",
        label,
        meant_for(|main| main.confirm_rewind(true)),
    )
    .variant(Variant::DestructiveOutline)
    .disabled(restore.is_none());
    let keep = Act::new(
        "rewind-keep",
        rewind::KEEP,
        meant_for(|main| main.confirm_rewind(false)),
    );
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
            .words(about)
            .act(files)
            .act(keep)
            .build(look.paint()),
    )
}
