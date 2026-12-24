//! The local copy of the list and the last threads, and why there is no connection: what is drawn.
//! The banner is the web app's, over the message field (`useSystemComposerBanners`).

use rune::{El, Tx, col, el, icon, row, text};

use crate::app::{App, Main};
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::{icons, sidebar};

pub(crate) fn banner(look: &Look, main: &Main) -> Option<El> {
    let said = main.connection_banner()?;
    let ink = if said.blocked {
        look.failed
    } else {
        look.muted
    };
    let line = |words: String| text(words).font(TINY).color(look.muted).wrap_anywhere();
    let retry = if said.blocked {
        "Reconnect"
    } else {
        "Retry now"
    };
    let retry = if said.first {
        el().key("retry")
            .role("button")
            .label(retry)
            .aria_disabled(true)
            .h(28.0)
            .px(10.0)
            .center()
            .child(text(retry).font(SMALL_MEDIUM).color(look.muted))
    } else {
        sidebar::button(look, "retry", retry, |app: &mut App, _| {
            app.retry_connection();
        })
    };
    let pair = said.pair.then(|| {
        sidebar::button(
            look,
            "pair-again",
            "Pair again",
            |app: &mut App, tx: &mut Tx| {
                app.pair_again(tx);
            },
        )
    });
    Some(
        col()
            .key("connection")
            .role(if said.blocked { "alert" } else { "status" })
            .px(14.0)
            .pt(10.0)
            .gap(4.0)
            .child(
                row()
                    .gap(8.0)
                    .items_center()
                    .child(icon(&icons::CLOUD, 16.0).color(ink))
                    .child(
                        text(said.title)
                            .font(SMALL_MEDIUM)
                            .color(look.text)
                            .grow(1.0)
                            .truncate(),
                    )
                    .children(pair)
                    .child(retry),
            )
            .children(said.countdown.map(line))
            .children(said.headline.map(line))
            .children(said.reason.map(line))
            .children(said.trouble.map(|trouble| {
                col()
                    .key("trouble")
                    .gap(2.0)
                    .child(line(trouble.reason))
                    .children((!trouble.lines.is_empty()).then(|| line(trouble.lines.join("\n"))))
            })),
    )
}
