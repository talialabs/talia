//! What stands in the place of something that is asked of the server when it is opened or comes into
//! sight (the rest of a thought, an output, a picture, a diff, earlier messages) and that does not
//! come: why, and a way to try again.

use std::borrow::Cow;

use rune::{El, Tx, col, icon, row, text};
use talia_native_client::Refusal;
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
    /// So many of a text, which the line stands under.
    Images(usize),
    /// The picture of a page on the card of an annotation.
    Screenshot,
    /// Of a file that is shown from its beginning.
    RestOfFile,
    /// A file that is shown whole or not at all, by what it is: "database".
    File(&'static str),
    /// The files that follow in a pull request.
    RestOfDiff,
    Comments,
    OlderComments,
    /// Of one conversation of a pull request.
    MoreComments,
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
            Self::Images(1) => "an image".into(),
            Self::Images(count) => format!("{count} images").into(),
            Self::Screenshot => "the screenshot".into(),
            Self::RestOfFile => "the rest of this file".into(),
            Self::File(kind) => format!("this {kind}").into(),
            Self::RestOfDiff => "the rest of this diff".into(),
            Self::Comments => "the comments".into(),
            Self::OlderComments => "older comments".into(),
            Self::MoreComments => "more comments".into(),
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
            Self::Images(1) => "An image loads".into(),
            Self::Images(count) => format!("{count} images load").into(),
            Self::Screenshot => "The screenshot loads".into(),
            Self::RestOfFile => "The rest of this file loads".into(),
            Self::File(kind) => format!("This {kind} loads").into(),
            Self::RestOfDiff => "The rest of this diff loads".into(),
            Self::Comments => "The comments load".into(),
            Self::OlderComments => "Older comments load".into(),
            Self::MoreComments => "More comments load".into(),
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

/// What was asked for in vain, also while it is asked for again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lost {
    pub why: Unloaded,
    /// The number of the connection it was asked over.
    on: u64,
    /// The server was not reached.
    unreached: bool,
    pub asked: bool,
}

impl Lost {
    /// `asked_over`: [`Main::connection_number`] as it was asked for.
    pub fn new(why: Unloaded, unreached: bool, asked_over: u64) -> Self {
        Self {
            unreached: unreached && why.again,
            why,
            on: asked_over,
            asked: false,
        }
    }

    /// Of a refusal of what comes from the forge or the tracker `host`.
    pub fn of_host(refusal: &Refusal, host: &str, asked_over: u64) -> Self {
        let why = Unloaded::of_host(refusal, host);
        Self::new(why, refusal.is_unreached(), asked_over)
    }
}

impl Main {
    /// Whether it is to be asked for once more by itself: there is another connection than the one
    /// it was asked over. That can also be so as the refusal comes, since the client gives up what
    /// was asked before only after it told of the new connection.
    pub(crate) fn asks_anew(&self, lost: &Lost) -> bool {
        !lost.asked && lost.why.again && self.reached_since(Some(lost.on))
    }

    /// How it stands with what has such a loss. What was lost with the connection waits for the
    /// next one, and did not fail.
    pub(crate) fn stand_of(&self, lost: Option<&Lost>) -> Stand {
        let waits = |lost: &&Lost| lost.unreached && !self.is_connected();
        Stand {
            why: { lost.filter(|lost| !waits(lost)) }.map(|lost| lost.why.clone()),
            asked: lost.is_some_and(|lost| lost.asked),
            away: self.is_away(),
        }
    }

    /// Whether the place of such a loss has "Retry" now.
    pub(crate) fn offers_again(&self, lost: Option<&Lost>) -> bool {
        let stand = self.stand_of(lost);
        !stand.away && stand.why.is_some_and(|why| why.again)
    }
}

/// What is said of it.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Told {
    pub words: String,
    /// It went wrong, and does not only wait for the connection.
    pub failed: bool,
    /// "Retry" is offered: whether it was pressed.
    pub retry: Option<bool>,
}

impl Told {
    /// Words that are no failure and have no button.
    pub fn plain(words: &str) -> Self {
        Self {
            words: words.to_owned(),
            failed: false,
            retry: None,
        }
    }

    /// Words of a failure that another try may get past.
    pub fn broken(words: &str) -> Self {
        Self {
            words: words.to_owned(),
            failed: true,
            retry: Some(false),
        }
    }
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

/// The line of what is no step: why it is not here, with its button. `key` is that of the line,
/// whatever it says.
pub(crate) fn line(look: &Look, key: impl Into<String>, told: &Told, retry: Option<El>) -> El {
    row()
        .key(key.into())
        .role("status")
        .min_h(LINE)
        .gap(8.0)
        .items_center()
        .child(words(look, told))
        .children(retry)
}

/// As high as its button, so that the line stays as it is when that goes.
pub(crate) const LINE: f32 = 24.0;

/// A button that leaves the keyboard to something else when it goes, which `moved` does: it is told
/// whether the button has the keyboard now. What gets it shows the ring (`Main::late_by_keys`) only
/// if the button was pressed with the keys, however long ago that was, or only reached with them.
pub(crate) fn leaving(button: El, moved: impl Fn(&mut Main, bool, &mut Tx) + 'static) -> El {
    button
        .chain_on_press(|app: &mut App, tx: &mut Tx| {
            if let Some(main) = app.main_mut() {
                main.late_by_keys = tx.by_keys();
            }
        })
        .on_focus_change(move |app: &mut App, has: bool, tx: &mut Tx| {
            let Some(main) = app.main_mut() else {
                return;
            };
            if has {
                main.late_by_keys = tx.focus_visible();
            }
            moved(main, has, tx);
        })
}

/// A "Retry" that leaves the keyboard to what has the key `place` when it goes. `offers`: whether it
/// is there still.
pub(crate) fn to_place(retry: El, place: &str, offers: impl Fn(&Main) -> bool + 'static) -> El {
    let place = place.to_owned();
    leaving(retry, move |main, has, tx| {
        if has {
            main.late_tried = Some(place.clone());
        } else if !offers(main) {
            // The button went, and Rune may have given the keyboard to the next one.
            pane_view::focus_when_shown(main, tx, &place, main.late_by_keys);
        }
    })
}

/// `place`, which can hold the keyboard once the "Retry" of [`to_place`] in it had it.
pub(crate) fn holds(main: &Main, place: El, key: &str) -> El {
    match main.late_tried.as_deref() == Some(key) {
        true => place.focusable(true),
        false => place,
    }
}

/// The same for the place of a picture, whose "Retry" is that of [`retry_image`].
pub(crate) fn holds_picture(main: &Main, place: El, key: &str) -> El {
    match main.seen().is_tried(key) {
        true => place.focusable(true),
        false => place,
    }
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

/// The same for the picture under `key`, which is `what`, where `place` is the key of its place. Once the button goes
/// the keyboard is on the picture as soon as that is there, or on what says why it is not.
pub(crate) fn retry_image(paint: Paint, what: What, asked: bool, (key, place): (&str, &str)) -> El {
    let (key, tried) = (key.to_owned(), key.to_owned());
    let (place, there) = (place.to_owned(), place.to_owned());
    let press = move |main: &mut Main| main.try_picture(&tried, &there);
    leaving(retry(paint, what, asked, press), move |main, has, tx| {
        if has {
            main.seen_mut().set_tried(&place);
        } else if !main.offers_picture(&key) {
            // The button went, and Rune may have given the keyboard to the next one.
            pane_view::focus_when_shown(main, tx, &place, main.late_by_keys);
        }
    })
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
