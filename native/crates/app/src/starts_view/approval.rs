//! The dialog that shows a project's worktree commands before they are approved.

use rune::{El, ScrollSpec, Tx, col, row, text};
use rune_kit::{ButtonVariant, ScrollBar, ScrollBarStyle};
use talia_native_client::starts::approval::{self, Command};

use super::over;
use super::pull::button;
use crate::app::{App, Main};
use crate::composer;
use crate::look::{Look, SMALL, TINY, TITLE};

/// A bar that is there for as long as something does not fit, whatever the system is set to.
pub(super) fn bar(look: &Look) -> ScrollBarStyle {
    ScrollBarStyle::native(look.muted, look.text)
        .inside()
        .always_visible()
}

/// What is between a dialog's title and its buttons. In a window that is too low for all of
/// it, it scrolls, and the buttons stay where they can be pressed.
pub(super) fn middle(look: &Look, key: &str, high: f32) -> El {
    col()
        .key(key.to_owned())
        .gap(12.0)
        .min_w(0.0)
        .max_h(high.max(140.0))
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .scroll_bar_styled(bar(look))
}

fn command(look: &Look, one: &Command) -> El {
    let well = col()
        .key(format!("layout-command:{}", one.kind))
        .role("group")
        .label(one.heading().to_owned())
        .max_h(192.0)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .px(12.0)
        .py(8.0)
        .radius(8.0)
        .fill(look.hover)
        .child(
            text(one.shown())
                .font(TINY.mono())
                .color(look.text)
                .wrap_anywhere()
                .selectable(true),
        )
        // Not only while it scrolls: what is below the edge is approved as well.
        .scroll_bar_styled(bar(look));
    let length = one.length().map(|length| {
        col()
            .key(format!("layout-length:{}", one.kind))
            .child(text(length).font(TINY).color(look.text).wrap())
    });
    col()
        .key(format!("layout-kind:{}", one.kind))
        .gap(4.0)
        .min_w(0.0)
        .child(
            text(one.heading().to_owned())
                .font(TINY)
                .color(look.muted)
                .wrap(),
        )
        .children(length)
        .child(well)
}

/// The open question, over the window.
pub(crate) fn dialog(app: &App, main: &Main, dark: bool, high: f32, layer: &mut Vec<El>) {
    let Some(question) = main.commands_question() else {
        return;
    };
    let look = &app.look(dark);
    let number = question.number;
    // The keys carry the question's number: a press begun on one cannot answer the next.
    let cancel = button(
        look,
        &format!("layout-cancel:{number}"),
        "Cancel",
        ButtonVariant::Neutral,
        false,
        move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.cancel_commands(number);
                composer::focus(main, tx);
            }
        },
    );
    let approve = button(
        look,
        &format!("layout-approve:{number}"),
        "Approve and continue",
        ButtonVariant::Contrast,
        false,
        move |app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.approve_commands(number);
                composer::focus(main, tx);
            }
        },
    );
    let card = col()
        .key("layout-dialog")
        .role("alertdialog")
        .label(approval::TITLE)
        .w(640.0)
        .max_w_full()
        .padding(20.0)
        .gap(12.0)
        .radius(14.0)
        .fill(look.raised)
        .border(1.0, look.line)
        .box_shadow(look.raised_shadow)
        .modal(true, move |app: &mut App| {
            if let Some(main) = app.main_mut() {
                main.cancel_commands(number);
            }
        })
        .child(
            col()
                .key("layout-title")
                .child(text(approval::TITLE).font(TITLE).color(look.text).wrap()),
        )
        .child(
            middle(look, "layout-body", high - 200.0).children(
                std::iter::once(
                    col().key("layout-said").child(
                        text(approval::said(question.project))
                            .font(SMALL)
                            .color(look.muted)
                            .wrap(),
                    ),
                )
                .chain(question.commands.iter().map(|one| command(look, one))),
            ),
        )
        .child(
            row()
                .key("layout-buttons")
                .gap(8.0)
                .justify_end()
                .child(cancel)
                .child(approve),
        );
    layer.push(over("layout-scrim", card));
}
