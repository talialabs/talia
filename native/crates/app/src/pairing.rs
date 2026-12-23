//! The first screen: the link a server prints when it starts.

use rune::{El, Tx, col, text};
use rune_kit::{Button, ButtonVariant, TextInput};

use crate::app::{App, Pairing, Phase, Screen};
use crate::look::{HEADING, SMALL, TINY};

pub const FIELD: &str = "link";

pub fn view(app: &App, pairing: &Pairing, dark: bool) -> El {
    let look = app.look(dark);
    let asking = pairing.phase == Phase::Asking;
    // With a server already paired this is where another one is added.
    let more = app.can_go_back();
    let (title, words) = if more {
        (
            "Add environment",
            "Pair another environment to this client. Start it with “talia serve” and paste the link after “Pairing URL:”.",
        )
    } else {
        (
            "Connect to your server",
            "Start it with “talia serve” and paste the link after “Pairing URL:”.",
        )
    };
    let field = TextInput::new(&pairing.link)
        .label("Pairing link")
        .placeholder("http://127.0.0.1:4773/pair#token=…")
        .width(None)
        .disabled(asking)
        .on_edit(|app: &mut App| match &mut app.screen {
            Screen::Pairing(pairing) => &mut pairing.link,
            Screen::Main(_) => &mut app.nowhere,
        })
        .on_submit(|app: &mut App, _: &mut Tx| app.pair())
        .build(&look.kit)
        .key(FIELD);
    let problem = match &pairing.phase {
        Phase::Refused(reason) => Some(
            text(reason.as_str())
                .role("alert")
                .font(TINY)
                .color(look.failed)
                .wrap(),
        ),
        Phase::Editing | Phase::Asking | Phase::Replace { .. } => None,
    };
    let question = match &pairing.phase {
        Phase::Replace { was, session, .. } => Some(replace(app, dark, was, &session.origin)),
        _ => None,
    };
    let connect = question.is_none().then(|| {
        Button::new(if asking { "Connecting…" } else { "Connect" })
            .variant(ButtonVariant::Contrast)
            .disabled(asking)
            .on_press(|app: &mut App| app.pair())
            .build(&look.kit)
            .key("connect")
    });
    // The question has its own way out.
    let connect_shown = connect.is_some();
    col()
        .w_full()
        .h_full()
        .center()
        .fill(look.window)
        .window_drag()
        .child(
            col()
                .key("pairing")
                .w(420.0)
                .max_w_full()
                .padding(24.0)
                .gap(12.0)
                .radius(16.0)
                .fill(look.raised)
                .box_shadow(look.raised_shadow)
                .child(text(title).role("heading").font(HEADING).color(look.text))
                .children(
                    (!more)
                        .then(|| crate::first_run_view::pairing(app, look))
                        .flatten(),
                )
                .child(text(words).font(SMALL.lh(19.0)).color(look.muted).wrap())
                .child(field)
                .children(problem)
                .children(question)
                .children(connect)
                .children((more && connect_shown).then(|| {
                    Button::new("Cancel")
                        .variant(ButtonVariant::Ghost)
                        .on_press(|app: &mut App, tx: &mut Tx| app.leave_pairing(tx))
                        .build(&look.kit)
                        .key("cancel-pairing")
                })),
        )
}

/// Asked before the address of a saved server is replaced.
fn replace(app: &App, dark: bool, was: &str, now: &str) -> El {
    let look = app.look(dark);
    let words = format!(
        "The server at {now} says it is the one saved with the address {was}. Replace that address only if you know that your server moved."
    );
    col()
        .key("replace")
        .gap(8.0)
        .child(
            text(words)
                .role("alert")
                .font(SMALL.lh(19.0))
                .color(look.text)
                .wrap(),
        )
        .child(
            Button::new("Keep the old one")
                .variant(ButtonVariant::Contrast)
                .on_press(|app: &mut App| app.answer_replace(false))
                .build(&look.kit)
                .key("replace-cancel"),
        )
        .child(
            Button::new("Replace the address")
                .variant(ButtonVariant::Ghost)
                .on_press(|app: &mut App| app.answer_replace(true))
                .build(&look.kit)
                .key("replace-confirm"),
        )
}
