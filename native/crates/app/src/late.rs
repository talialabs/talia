//! What stands in the place of something that is asked of the server when it is opened or comes into
//! sight (the rest of a thought, an output, a picture, a diff, earlier messages) and that does not
//! come: why, and a way to try again.

use std::borrow::Cow;

use rune::{El, Tx, col, icon, row, text};
use talia_native_client::output::{Detail, Fetch};
use talia_native_client::readable_error;
use talia_native_client::unloaded::Unloaded;
use talia_native_parts::Paint;

use crate::app::{App, Main};
use crate::look::{Look, TINY};
use crate::{icons, pane_view, pressed_words, rows};

/// What is missing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum What<'a> {
    Thought,
    Output,
    /// Of the file that is named over it.
    Diff(&'a str),
    Earlier,
    /// Of a linked thread, which names its pages so.
    EarlierTurns,
    /// By the words that stand for it, or its file's name; may be empty.
    Image(&'a str),
}

impl What<'_> {
    fn name(self) -> Cow<'static, str> {
        match self {
            Self::Thought => "the rest of this thought".into(),
            Self::Output => "output".into(),
            Self::Diff(_) => "this diff".into(),
            Self::Earlier => "earlier messages".into(),
            Self::EarlierTurns => "earlier turns".into(),
            Self::Image(alt) => match alt.trim() {
                "" => "this image".into(),
                alt => format!("the image “{alt}”").into(),
            },
        }
    }

    /// For its button, which a screen reader has without what stands around it.
    fn of_button(self) -> Cow<'static, str> {
        match self {
            Self::Diff(path) => format!("the diff of {path}").into(),
            other => other.name(),
        }
    }

    fn comes(self) -> Cow<'static, str> {
        match self {
            Self::Thought => "The rest of this thought loads".into(),
            Self::Output => "The output loads".into(),
            Self::Diff(_) => "The diff loads".into(),
            Self::Earlier => "Earlier messages load".into(),
            Self::EarlierTurns => "Earlier turns load".into(),
            Self::Image(alt) => match alt.trim() {
                "" => "The image loads".into(),
                alt => format!("The image “{alt}” loads").into(),
            },
        }
    }
}

/// How it stands with something that is not here.
#[derive(Clone, Default, PartialEq, Eq)]
pub(crate) struct Stand {
    /// Why it did not come, if it was asked for in vain.
    pub why: Option<Unloaded>,
    /// It is asked for once more.
    pub asked: bool,
    /// There is no connection to ask over.
    pub away: bool,
}

/// What is said of it.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Told {
    pub words: String,
    /// It went wrong, and does not only wait for the connection.
    pub failed: bool,
    /// "Retry" is offered: whether it was pressed.
    pub retry: Option<bool>,
}

/// `None` while it is only on its way.
pub(crate) fn told(what: What, stand: &Stand) -> Option<Told> {
    let Some(Unloaded { why, again }) = &stand.why else {
        // It comes by itself then, so there is nothing to press.
        return stand.away.then(|| Told {
            words: format!(
                "Not connected. {} when the connection is back.",
                what.comes()
            ),
            failed: false,
            retry: None,
        });
    };
    let why = readable_error::line(why);
    let mut words = match why.is_empty() {
        true => format!("Couldn't load {}.", what.name()),
        false => format!("Couldn't load {}: {why}", what.name()),
    };
    if stand.away && *again {
        if !words.ends_with(['.', '!', '?', '…']) {
            words.push('.');
        }
        words.push_str(" It is tried again when the connection is back.");
    }
    Some(Told {
        words,
        failed: true,
        retry: (*again && !stand.away).then_some(stand.asked),
    })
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
    let (item, beside) = (late.item.to_owned(), late.beside.map(str::to_owned));
    let (row, near) = (item.clone(), beside.clone());
    let press = move |main: &mut Main| main.retry_detail(beside.as_deref(), &item);
    // It goes when the answer is there, or the connection is not. Where the window is split
    // Rune gives the keyboard to nothing then: the row's own line has it next.
    let goes = move |main: &Main, tx: &mut Tx| {
        if tx.focused().is_none() && !main.offers_retry(near.as_deref(), &row) {
            pane_view::focus_now(main, tx, &row, true);
        }
    };
    said_with(look, what, detail, late.away, press, goes)
}

/// The same, with what "Retry" does, and `goes` for when the keyboard leaves it: for where that is
/// once the button went.
pub(crate) fn said_with(
    look: &Look,
    what: What,
    detail: Option<&Detail>,
    away: bool,
    press: impl Fn(&mut Main) + 'static,
    goes: impl Fn(&Main, &mut Tx) + 'static,
) -> Option<El> {
    let fetch = detail.map_or(&Fetch::Loading, |detail| &detail.fetch);
    let why = match fetch {
        Fetch::Ready | Fetch::Gone => return None,
        Fetch::Loading => None,
        Fetch::Failed(why) => Some(why.clone()),
    };
    let asked = detail.is_some_and(|detail| detail.again);
    let told = told(what, &Stand { why, asked, away })?;
    let retry = told
        .retry
        .map(|asked| retry(look.paint(), what, asked, press));
    let retry = retry.map(|retry| {
        retry.on_focus_change(move |app: &mut App, has: bool, tx: &mut Tx| {
            if let Some(main) = app.main()
                && !has
            {
                goes(main, tx);
            }
        })
    });
    Some(
        row()
            .key("late")
            .role("status")
            .gap(8.0)
            .items_center()
            .child(words(look, &told))
            .children(retry),
    )
}

/// What is said, on as many lines as it takes.
pub(crate) fn words(look: &Look, told: &Told) -> El {
    text(told.words.as_str())
        .font(TINY)
        .color(match told.failed {
            true => look.failed,
            false => look.muted,
        })
        .wrap_anywhere()
        .min_w(0.0)
        .shrink()
}

/// It stays, and keeps the keyboard, until the answer is there.
pub(crate) fn retry(
    paint: Paint,
    what: What,
    asked: bool,
    press: impl Fn(&mut Main) + 'static,
) -> El {
    pressed_words::act(if asked { "Retrying…" } else { "Retry" })
        .busy(asked)
        .build(paint)
        .key("late-retry")
        .shrink_by(0.0)
        .label(match asked {
            true => format!("Loading {} again", what.of_button()),
            false => format!("Retry loading {}", what.of_button()),
        })
        .press_on_return()
        .on_press(move |app: &mut App, tx: &mut Tx| {
            rows::hold(app, tx);
            if let Some(main) = app.main_mut() {
                press(main);
            }
        })
}

/// The same for the picture under `key`, where `place` is the key of its place. Once the button goes
/// the keyboard is on the picture as soon as that is there, or on what says why it is not.
pub(crate) fn retry_image(paint: Paint, alt: &str, asked: bool, (key, place): (&str, &str)) -> El {
    let (key, tried) = (key.to_owned(), key.to_owned());
    let (place, there) = (place.to_owned(), place.to_owned());
    let press = move |main: &mut Main| main.try_picture(&tried, &there);
    retry(paint, What::Image(alt), asked, press).on_focus_change(
        move |app: &mut App, has: bool, tx: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return;
            };
            if has {
                main.seen_mut().set_tried(&place);
            } else if !main.offers_picture(&key) {
                // The button went, and Rune may have given the keyboard to the next one.
                pane_view::focus_when_shown(main, tx, &place, true);
            }
        },
    )
}

/// A box of at least this size has room for all that is said, a smaller one for a sign and "Retry":
/// what it says is its name and its help.
const ROOMY: (f32, f32) = (200.0, 120.0);
/// A narrower or lower one is only its sign. "Retry" is in the picture's menu too.
const LEAST: (f32, f32) = (72.0, 44.0);

/// What fills the place of a picture of this size that is not here.
pub(crate) fn in_box(
    look: &Look,
    place: El,
    (wide, high): (f32, f32),
    told: &Told,
    retry: Option<El>,
) -> El {
    let ink = if told.failed { look.failed } else { look.muted };
    let place = place.center().role("group").label(told.words.as_str());
    let sign = icon(&icons::WARNING, 14.0).color(ink).shrink_by(0.0);
    if wide >= ROOMY.0 && high >= ROOMY.1 {
        let said = words(look, told);
        let held = col().max_w_full().px(12.0).gap(8.0).items_center();
        return place.child(held.child(sign).child(said).children(retry));
    }
    let held = col().gap(4.0).items_center().child(sign);
    let held = held.children(retry.filter(|_| wide >= LEAST.0 && high >= LEAST.1));
    place.help(told.words.as_str()).child(held)
}
