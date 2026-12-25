//! The words of a failure under its title, as the web app's `ReadableErrorBody.tsx`: a plain error
//! as it came, and of a provider's or gateway's raw one the sentence, what one can do, and on
//! request all of it.

use rune::{Color, El, Icon, ScrollSpec, Tx, col, icon, row, text};
use talia_native_client::readable_error;

use crate::app::{App, PaneId, code_blocks};
use crate::look::{BODY, Look, TINY, TITLE};
use crate::{code_blocks_view, icons, pane_view};

/// How high the box with all of it gets before it scrolls.
const DETAILS: f32 = 240.0;

/// The same as plain text and no more, as refurnish has it on the error's own row.
pub(crate) fn plain(look: &Look, error: &str) -> El {
    let read = readable_error::parse(error);
    let line = |words: &str| {
        text(words)
            .font(BODY.lh(22.75))
            .color(look.text.alpha(0.8))
            .wrap_anywhere()
            .selectable(true)
    };
    col()
        .gap(6.0)
        .child(line(&read.summary))
        .children(read.guidance.as_deref().map(line))
}

/// `key` names the row, by which its details stay open and its button says "Copied".
pub(crate) fn view(
    look: &Look,
    key: &str,
    error: &str,
    ink: Color,
    state: &code_blocks::State,
    pane: PaneId,
) -> El {
    let line = |words: &str, font| {
        text(words)
            .font(font)
            .color(ink)
            .wrap_anywhere()
            .selectable(true)
    };
    let read = readable_error::parse(error);
    let Some(details) = read.details else {
        return line(&read.summary, BODY.lh(22.75));
    };
    let open = state.shows_error(key);
    let copied = state.copied(&copy_key(key));
    let (words, sign) = match open {
        true => ("Hide details", &icons::CHEVRON_DOWN),
        false => ("Show details", &icons::CHEVRON),
    };
    let toggles = key.to_owned();
    let more = small(look, "error-details", words, sign)
        .expanded(open)
        .on_press(move |app: &mut App| {
            pane_view::act_in(app, pane, |app| {
                if let Some(main) = app.main_mut() {
                    main.toggle_error_details(&toggles);
                }
            });
        });
    let (words, sign) = match copied {
        true => ("Copied", &icons::CHECK),
        false => ("Copy error", &icons::COPY),
    };
    let (all, copies) = (error.to_owned(), copy_key(key));
    let copy =
        small(look, "error-copy", words, sign).on_press(move |app: &mut App, tx: &mut Tx| {
            tx.copy(all.clone());
            pane_view::act_in(app, pane, |app| {
                let server = app.shown_server().to_owned();
                code_blocks_view::say_copied(app, &server, &copies, tx);
            });
        });
    let whole = open.then(|| {
        col()
            .key("error-all")
            .role("group")
            .label("Error details")
            .max_h(DETAILS)
            .padding(10.0)
            .radius(8.0)
            .fill(look.code)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(
                text(details)
                    .font(TINY.mono().lh(18.0))
                    .color(look.text)
                    .wrap_anywhere()
                    .selectable(true),
            )
    });
    col()
        .gap(6.0)
        .child(line(&read.summary, TITLE.lh(22.75)))
        .children(read.guidance.map(|words| line(&words, BODY.lh(22.75))))
        .child(row().ml(-6.0).gap(4.0).child(more).child(copy))
        .children(whole)
}

fn copy_key(key: &str) -> String {
    format!("error:{key}")
}

fn small(look: &Look, key: &'static str, words: &str, sign: &'static Icon) -> El {
    row()
        .key(key)
        .h(24.0)
        .px(6.0)
        .gap(4.0)
        .radius(6.0)
        .items_center()
        .role("button")
        .focusable(true)
        .label(words)
        .hover_fill(look.hover)
        .child(icon(sign, 12.0).color(look.muted))
        .child(text(words).font(TINY).color(look.muted))
}
