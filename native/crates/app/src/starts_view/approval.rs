//! The dialog that shows a project's worktree commands before they are approved.

use rune::{El, ScrollSpec, Tx, col, text};
use rune_kit::{ScrollBar, ScrollBarStyle};
use talia_native_client::starts::approval::{self, Command};
use talia_native_parts::dialog::Question;

use crate::app::{App, Main};
use crate::look::{Look, TINY, TINY_MEDIUM};
use crate::{composer, keys};

/// A bar that is there for as long as something does not fit, whatever the system is set to.
fn bar(look: &Look) -> ScrollBarStyle {
    ScrollBarStyle::native(look.muted, look.text)
        .inside()
        .always_visible()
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
            crate::approval::exact(look, &one.command)
                .font(TINY.mono())
                .color(look.text),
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

/// `max-w-2xl`, as on the web: commands are long lines.
const WIDE: f32 = 672.0;

/// The open question, over the window. It comes when the server has said what the commands are,
/// while somebody may be writing on: neither a press nor a key that was meant for something else
/// answers it.
pub(crate) fn dialog(app: &App, main: &Main, dark: bool, layer: &mut Vec<El>) {
    let Some(question) = main.commands_question() else {
        return;
    };
    let look = &app.look(dark);
    let number = question.number;
    let close = move |app: &mut App| {
        if let Some(main) = app.main_mut() {
            main.cancel_commands(number);
        }
    };
    let cancel = move |app: &mut App, tx: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.cancel_commands(number);
            composer::focus(main, tx);
        }
    };
    let approve = move |app: &mut App, tx: &mut Tx| {
        if let Some(main) = app.main_mut() {
            main.approve_commands(number);
            composer::focus(main, tx);
        }
    };
    // The keys carry the question's number: a press begun on one cannot answer the next.
    let approve = keys::act(
        &format!("layout-approve:{number}"),
        "Approve and continue",
        approve,
    );
    let no = format!("layout-cancel:{number}");
    let no = (no.as_str(), "Cancel");
    // Each server counts its questions anew: the first of another one is another question.
    let over = format!("layout-scrim:{}:{number}", app.shown_server());
    // Before the first of them, where no window is too low for it.
    let count = approval::together(question.commands).map(|count| {
        col()
            .key("layout-count")
            .child(text(count).font(TINY_MEDIUM).color(look.text).wrap())
    });
    let commands = question.commands.iter().map(|one| command(look, one));
    layer.push(
        Question::new(over, "layout-dialog", approval::TITLE, close, no)
            .declines(cancel)
            .by_itself(true)
            .wide(WIDE)
            .words(approval::said(question.project))
            .shows_bar()
            .body(count.into_iter().chain(commands))
            .act(approve)
            .build(look.paint()),
    );
}
