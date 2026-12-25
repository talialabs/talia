//! The local copy of the list and the last threads, and why there is no connection: what is drawn.
//! The notice is the web app's (`useSystemComposerBanners`), in the pill over the message field.

use rune::{El, Tx, col, el, text};

use crate::app::{App, Main};
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::notices_over_view::Said;
use crate::pill_view::once_still;
use crate::{icons, sidebar};

pub(crate) fn banner(look: &Look, main: &Main) -> Option<Said> {
    let said = main.connection_banner()?;
    let line = |words: String| text(words).font(TINY).color(look.muted).wrap_anywhere();
    // While it reconnects its name is the whole story; the reason matters once it gives up. All
    // that is known stands in the opened pill.
    let (more, headline, reason) = if said.blocked && said.trouble.is_none() {
        let all: Vec<String> = [said.headline, said.reason].into_iter().flatten().collect();
        ((!all.is_empty()).then(|| all.join("\n")), None, None)
    } else {
        (None, said.headline, said.reason)
    };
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
            .h(24.0)
            .px(10.0)
            .center()
            .child(text(retry).font(SMALL_MEDIUM).color(look.muted))
    } else {
        let press = once_still(|app: &mut App, _: &mut Tx| app.retry_connection());
        sidebar::button(look, "retry", retry, press).h(24.0)
    };
    let pair = said.pair.then(|| {
        let press = once_still(|app: &mut App, tx: &mut Tx| app.pair_again(tx));
        sidebar::button(look, "pair-again", "Pair again", press).h(24.0)
    });
    let trouble = said.trouble.map(|trouble| {
        col()
            .key("trouble")
            .gap(2.0)
            .child(line(trouble.reason))
            .children((!trouble.lines.is_empty()).then(|| line(trouble.lines.join("\n"))))
    });
    let lines = [said.countdown, headline, reason].into_iter().flatten();
    let lines: Vec<El> = lines.map(line).chain(trouble).collect();
    Some(Said {
        key: "connection",
        sign: &icons::CLOUD,
        ink: if said.blocked {
            look.failed
        } else {
            look.waiting
        },
        title: said.title,
        more,
        body: (!lines.is_empty()).then(|| col().gap(4.0).children(lines)),
        // Retry is the last, so that nothing that comes slides it away from under the pointer.
        ends: pair.into_iter().chain([retry]).collect(),
        alert: said.blocked,
    })
}
