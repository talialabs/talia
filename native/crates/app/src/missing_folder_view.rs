//! Over the message field while the thread's folder is gone (`ThreadWorkspaceDialog.tsx`,
//! `missingWorkspaceBannerItem`).

use rune::text::MiddleTruncate;
use rune::{El, icon, row, text};
use rune_kit::{Button, ButtonVariant};
use talia_native_client::middle;

use crate::app::missing_folder::MISSING;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM, TINY};

pub fn view(look: &Look, main: &Main) -> Option<El> {
    let missing = main.missing_folder()?;
    // The path's end names the folder, so its start gives way.
    let path = text(missing.path.clone())
        .key("missing-folder-path")
        .font(TINY.mono())
        .color(look.muted)
        .grow(1.0)
        .min_w(0.0);
    let path = match middle::tail(&missing.path) {
        Some(tail) => path.truncate_middle_with(MiddleTruncate {
            tail_graphemes: Some(tail),
            ..MiddleTruncate::default()
        }),
        None => path.truncate(),
    };
    let words = if missing.checking {
        "Checking…"
    } else {
        "Check again"
    };
    let check = Button::new(words)
        .variant(ButtonVariant::Ghost)
        .disabled(missing.checking)
        .on_press(|app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.check_folder();
            }
        })
        .build(&look.kit)
        .key("check-folder");
    Some(
        row()
            .key("missing-folder")
            .role("group")
            .label(MISSING)
            .px(14.0)
            .py(6.0)
            .gap(10.0)
            .items_center()
            .child(icon(&icons::FOLDER_X, 16.0).color(look.waiting))
            .child(text(MISSING).font(SMALL_MEDIUM).color(look.title))
            .child(path.help(missing.path).help_above())
            .child(check),
    )
}
