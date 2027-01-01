//! What stands in the place of something that an open row asks the server for when it is opened (the
//! rest of a thought, an output) and that does not come: why, and a way to try again.

use rune::{El, Tx, row, text};
use talia_native_client::output::{Detail, Fetch};
use talia_native_client::readable_error;

use crate::app::App;
use crate::look::{Look, TINY};
use crate::{pane_view, pressed_words, rows};

/// What is missing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum What {
    Thought,
    Output,
}

impl What {
    fn name(self) -> &'static str {
        match self {
            Self::Thought => "the rest of this thought",
            Self::Output => "output",
        }
    }
}

/// The row that asked, and whether there is anybody to ask.
#[derive(Clone, Copy)]
pub(crate) struct Late<'a> {
    pub item: &'a str,
    /// As in [`rows::Shown`].
    pub beside: Option<&'a str>,
    /// There is no connection.
    pub away: bool,
}

/// `None` while it is only on its way, and once it is there.
pub(crate) fn said(look: &Look, what: What, detail: Option<&Detail>, late: Late<'_>) -> Option<El> {
    let fetch = detail.map_or(&Fetch::Loading, |detail| &detail.fetch);
    let (words, ink, again) = match fetch {
        Fetch::Ready | Fetch::Gone => return None,
        // It comes by itself then, so there is nothing to press.
        Fetch::Loading if late.away => {
            let words = match what {
                What::Thought => {
                    "Not connected. The rest of this thought loads when the connection is back."
                }
                What::Output => "Not connected. The output loads when the connection is back.",
            };
            (words.to_owned(), look.muted, false)
        }
        Fetch::Loading => return None,
        Fetch::Failed(why) => {
            let why = readable_error::line(why);
            let mut words = match why.is_empty() {
                true => format!("Couldn't load {}.", what.name()),
                false => format!("Couldn't load {}: {why}", what.name()),
            };
            if late.away {
                if !words.ends_with(['.', '!', '?', '…']) {
                    words.push('.');
                }
                words.push_str(" It is tried again when the connection is back.");
            }
            (words, look.failed, !late.away)
        }
    };
    let retry = again.then(|| retry(look, what, detail.is_some_and(|detail| detail.again), late));
    Some(
        row()
            .key("late")
            .role("status")
            .gap(8.0)
            .items_center()
            .child(
                text(words)
                    .font(TINY)
                    .color(ink)
                    .wrap_anywhere()
                    .min_w(0.0)
                    .shrink(),
            )
            .children(retry),
    )
}

/// It stays, and keeps the keyboard, until the answer is there.
fn retry(look: &Look, what: What, asked: bool, late: Late<'_>) -> El {
    let (item, beside) = (late.item.to_owned(), late.beside.map(str::to_owned));
    let (row, near) = (item.clone(), beside.clone());
    pressed_words::act(if asked { "Retrying…" } else { "Retry" })
        .busy(asked)
        .build(look.paint())
        .key("late-retry")
        .label(match asked {
            true => format!("Loading {} again", what.name()),
            false => format!("Retry loading {}", what.name()),
        })
        .press_on_return()
        .on_press(move |app: &mut App, tx: &mut Tx| {
            rows::hold(app, tx);
            if let Some(main) = app.main_mut() {
                main.retry_detail(beside.as_deref(), &item);
            }
        })
        // It goes when the answer is there, or the connection is not. Where the window is split
        // Rune gives the keyboard to nothing then: the row's own line has it next.
        .on_focus_change(move |app: &mut App, has: bool, tx: &mut Tx| {
            if let Some(main) = app.main()
                && !has
                && tx.focused().is_none()
                && !main.offers_retry(near.as_deref(), &row)
            {
                pane_view::focus_now(main, tx, &row, true);
            }
        })
}
