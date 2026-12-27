//! "Details" of a connection that failed: the toggle and what it shows, in the notice over the
//! message field and in the machine's row (the web app's `ConnectionDiagnosisDetails.tsx`). Its
//! "Add direct route" is not here: the row has its routes itself.

use rune::{El, Tx, col, el, row, text};
use talia_native_client::failure::Failure;
use talia_native_client::offline::details::{Mark, facts, more, stages, to_try};
use talia_native_parts::button::{Button, Size, Variant};
use talia_native_parts::values;

use crate::about_view::open_link;
use crate::app::{App, Main};
use crate::look::{Look, TINY, TINY_MEDIUM};
use crate::pill_view::once_still;
use crate::{icons, sidebar};

/// Where it stands.
#[derive(Clone, Copy)]
pub(crate) enum At<'a> {
    /// In the pill over the message field, about the shown server.
    Pill,
    /// The same notice on a page.
    Page,
    /// In the row of the server with this id.
    Row(&'a str),
}

type Press = Box<dyn Fn(&mut App, &mut Tx)>;

impl At<'_> {
    fn key(self, part: &str) -> String {
        match self {
            Self::Pill | Self::Page => format!("connection-{part}"),
            Self::Row(id) => format!("machine-{part}:{id}"),
        }
    }

    fn press(self, act: impl Fn(&mut App, &str, &mut Tx) + 'static) -> Press {
        let id = match self {
            Self::Row(id) => Some(id.to_owned()),
            Self::Pill | Self::Page => None,
        };
        let press = move |app: &mut App, tx: &mut Tx| {
            let id = id.clone().unwrap_or_else(|| app.shown_server().to_string());
            act(app, &id, tx);
        };
        match self {
            Self::Pill => Box::new(once_still(press)),
            Self::Page | Self::Row(_) => Box::new(press),
        }
    }
}

/// "attempt 2 · Details". `when`: "Trying again in 4s", where that is known.
pub(crate) fn toggle(look: &Look, main: &Main, at: At, when: Option<String>) -> El {
    let open = main.shows_details();
    let press = at.press(App::toggle_connection_details);
    let quiet = |words: String| text(words).font(TINY).color(look.muted);
    let attempt = { main.around().attempt }.map(|count| format!("attempt {count}"));
    // By its key it stays the same one when the words above it come and go.
    let mut line = row()
        .key(at.key("tries"))
        .gap(4.0)
        .items_center()
        .flex_wrap();
    // Alone on its line its words stand below the others, not its edge.
    if when.is_none() && attempt.is_none() {
        line = line.ml(-values::BUTTON_MICRO.pad);
    }
    for words in when.into_iter().chain(attempt) {
        line = line.child(quiet(words)).child(quiet("·".to_owned()));
    }
    let sign = if open {
        &icons::CHEVRON_UP
    } else {
        &icons::CHEVRON_DOWN
    };
    line.child(
        Button::new("Details")
            .variant(Variant::GhostMuted)
            .size(Size::Micro)
            .trailing(sign)
            .build(look.paint())
            .key(at.key("details"))
            .label(format!("Details of the connection to {}", main.environment))
            .expanded(open)
            .on_press(move |app: &mut App, tx: &mut Tx| press(app, tx))
            .press_on_return(),
    )
}

/// What "Details" shows. `retry`: "Retry now" stands here, as nothing beside it does the same.
pub(crate) fn panel(look: &Look, main: &Main, why: &Failure, at: At, retry: bool) -> El {
    let host = main.environment.as_str();
    let way = stages(host, why).into_iter().map(|stage| {
        let ink = match stage.mark {
            Mark::Failed => look.failed,
            Mark::Works => look.text,
            Mark::Probably | Mark::Waits | Mark::Unchecked => look.muted,
        };
        let said = |words: &str| text(words.to_owned()).font(TINY).color(ink);
        let words = stage.mark.words();
        row()
            .role("listitem")
            .gap(8.0)
            .child(el().w(12.0).center().child(said(stage.mark.sign())))
            .child(said(&stage.name).shrink().wrap())
            .children((!words.is_empty()).then(|| said(words)))
    });
    let numbered = |(at, step): (usize, String)| {
        let said = |words: String| text(words).font(TINY).color(look.muted);
        row()
            .role("listitem")
            .gap(6.0)
            .child(el().w(12.0).child(said(format!("{}.", at + 1))))
            .child(said(step).shrink().wrap_anywhere().selectable(true))
    };
    let tries = col()
        .gap(2.0)
        .child(text("What to try").font(TINY_MEDIUM).color(look.text))
        .children(to_try(host, why).into_iter().enumerate().map(numbered));
    let known = facts(why, &main.around()).into_iter().map(|(name, value)| {
        let said = |words: String, ink| text(words).font(TINY.mono()).color(ink);
        row()
            .gap(12.0)
            .child(el().w(96.0).child(said(name.to_owned(), look.muted)))
            .child(
                said(value, look.text)
                    .shrink()
                    .wrap_anywhere()
                    .selectable(true),
            )
    });
    let again = retry.then(|| {
        let press = at.press(|app, id, _| app.reconnect_machine(id));
        sidebar::button(look, &at.key("retry"), "Retry now", press).h(24.0)
    });
    let guide = more(why).map(|address| {
        let press = at.press(move |app, _, tx| open_link(app, &address, tx));
        sidebar::button(look, &at.key("more"), "More info", press).h(24.0)
    });
    let press = at.press(App::copy_diagnostics);
    let copy = sidebar::button(look, &at.key("copy"), "Copy diagnostics", press).h(24.0);
    col()
        .key(at.key("diagnosis"))
        .role("group")
        .label(format!("Details of the connection to {host}"))
        .gap(10.0)
        .pt(8.0)
        .child(
            col()
                .role("list")
                .label("The way to it")
                .gap(2.0)
                .children(way),
        )
        .child(tries)
        .child(col().gap(1.0).children(known))
        .child(
            row()
                .gap(6.0)
                .flex_wrap()
                .children(again)
                .child(copy)
                .children(guide),
        )
}
