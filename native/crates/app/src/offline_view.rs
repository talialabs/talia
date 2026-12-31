//! The local copy of the list and the last threads, and why there is no connection: what is drawn.
//! The notice is the web app's (`useSystemComposerBanners`), in the pill over the message field.

use rune::{El, Tx, col, el, text};

use crate::app::{App, Main};
use crate::connection_details_view::{At, panel, toggle};
use crate::look::{Look, SMALL_MEDIUM, TINY};
use crate::notices_over_view::Said;
use crate::pill_view::once_still;
use crate::{icons, sidebar};

type Press = Box<dyn Fn(&mut App, &mut Tx)>;

/// The same on a page, where nothing moves it.
pub(crate) fn on_page(look: &Look, main: &Main) -> Option<El> {
    said(look, main, false).map(|said| {
        let told = said.told();
        said.below(look).child(told)
    })
}

pub(crate) fn banner(look: &Look, main: &Main) -> Option<Said> {
    said(look, main, true)
}

fn said(look: &Look, main: &Main, in_pill: bool) -> Option<Said> {
    let press = |act: fn(&mut App, &mut Tx)| -> Press {
        match in_pill {
            true => Box::new(once_still(act)),
            false => Box::new(act),
        }
    };
    let said = main.connection_banner()?;
    let line = |words: String| text(words).font(TINY).color(look.muted).wrap_anywhere();
    // While it reconnects its name is the whole story; the reason matters once it gives up, and
    // where the code of this device is compared with the one on the machine.
    let more = said.reason.filter(|_| said.trouble.is_none());
    // The first of "What to try" stands in the opened details as well.
    let open = main.shows_details();
    let brief = said.headline.is_some();
    let lines = [said.headline, said.advice.filter(|_| !open)];
    let at = if in_pill { At::Pill } else { At::Page };
    let why = main.why_unconnected().filter(|_| !said.first);
    let details = why.map(|why| {
        col()
            .key("way")
            .child(toggle(look, main, at, said.countdown.clone()))
            .children(open.then(|| panel(look, main, why, at, false)))
    });
    let countdown = said.countdown.filter(|_| details.is_none());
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
        let press = press(|app, _| app.retry_connection());
        sidebar::button(look, "retry", retry, press).h(24.0)
    };
    let disconnect = said.disconnects.then(|| {
        let id = main.machine.clone();
        let off = move |app: &mut App, tx: &mut Tx| app.ask_to_switch_off(&id, tx);
        let press: Press = match in_pill {
            true => Box::new(once_still(off)),
            false => Box::new(off),
        };
        let help = "Hide this server's threads. Switch it on again in Environments.";
        sidebar::button(look, "disconnect-server", "Disconnect server", press)
            .help(help)
            // The kit says of every button that it has none, and then the help is not read aloud.
            .description(help)
            .h(24.0)
    });
    let pair = said.pair.then(|| {
        let press = press(App::pair_again);
        sidebar::button(look, "pair-again", "Pair again", press).h(24.0)
    });
    let sign_in = said.sign_in.then(|| {
        let press = press(|app, _| app.sign_in_to_connect(|_, _, _| ()));
        sidebar::button(look, "connect-sign-in", "Sign in", press).h(24.0)
    });
    let trouble = said.trouble.map(|trouble| {
        col()
            .key("trouble")
            .gap(2.0)
            .child(line(trouble.reason))
            .children((!trouble.lines.is_empty()).then(|| line(trouble.lines.join("\n"))))
    });
    let lines = { countdown.into_iter() }.chain(lines.into_iter().flatten());
    let lines: Vec<El> = { lines.map(line) }.chain(details).chain(trouble).collect();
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
        body: (!lines.is_empty()).then(|| col().key("why").gap(4.0).children(lines)),
        // Retry is the last, so that nothing that comes slides it away from under the pointer.
        ends: { disconnect.into_iter() }
            .chain(pair)
            .chain(sign_in)
            .chain([retry])
            .collect(),
        alert: said.blocked,
        brief,
    })
}
