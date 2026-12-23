//! "Edit from here": the button under a sent message, and what it asks before anything is thrown
//! away (`RevertConfirmHost`).

use rune::{Color, El, col, el, row, text};
use rune_kit::{Button, ButtonVariant};
use talia_native_client::rewind::{self, Restore};

use crate::app::{App, Main};
use crate::look::{Look, SMALL, TITLE};

fn button(look: &Look, key: &str, label: &str, variant: ButtonVariant, on: bool) -> El {
    Button::new(label)
        .variant(variant)
        .disabled(!on)
        .build(&look.kit)
        .key(key.to_owned())
        // As a button of a web page: Return presses the one that has the keyboard.
        .press_on_return()
}

fn answers(press: impl Fn(&mut Main) + 'static) -> impl Fn(&mut App) + 'static {
    move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            press(main);
        }
    }
}

/// The confirmation over the window, when one is asked for.
pub fn overlay(look: &Look, main: &Main) -> Option<El> {
    let restore = main.rewind_question()?;
    let restores = restore.is_some();
    let (label, about) = match restore {
        Some(Restore::Repositories) => {
            (rewind::RESTORE_REPOSITORIES, rewind::ABOUT_REPOSITORIES)
        }
        _ => (rewind::RESTORE, rewind::ABOUT),
    };
    let cancel = button(
        look,
        "rewind-cancel",
        "Cancel",
        ButtonVariant::Neutral,
        true,
    )
    .on_press(answers(Main::cancel_rewind))
    // It has the keyboard when the question opens, so that Return throws nothing away.
    .autofocus();
    let files = button(
        look,
        "rewind-files",
        label,
        ButtonVariant::Danger,
        restores,
    );
    let files = if restores {
        files.on_press(answers(|main| main.confirm_rewind(true)))
    } else {
        files
    };
    let keep = button(
        look,
        "rewind-keep",
        rewind::KEEP,
        ButtonVariant::Contrast,
        true,
    )
    .on_press(answers(|main| main.confirm_rewind(false)));
    let card = col()
        .key("rewind-confirm")
        .role("alertdialog")
        .label(rewind::TITLE)
        .w(480.0)
        .max_w_full()
        .padding(20.0)
        .gap(6.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(false, answers(Main::cancel_rewind))
        .child(text(rewind::TITLE).font(TITLE).color(look.text).wrap())
        .child(
            text(about)
                .font(SMALL.lh(18.0))
                .color(look.muted)
                .wrap(),
        )
        .child(
            row()
                .gap(8.0)
                .pt(10.0)
                .flex_wrap()
                .child(el().grow(1.0))
                .child(cancel)
                .child(files)
                .child(keep),
        );
    Some(
        col()
            .key("rewind-backdrop")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .items_center()
            .justify_center()
            .px(24.0)
            .fill(Color::BLACK.alpha(0.35))
            .hit()
            .child(card),
    )
}
