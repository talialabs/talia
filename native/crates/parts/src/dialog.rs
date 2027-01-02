//! A dialog (`components/ui/dialog.tsx`) and a question before something is done
//! (`components/ui/alert-dialog.tsx`): a card in the middle of what it lies over, with a heading,
//! what is said or asked, and the buttons in its foot. The ground behind fades with it.
//!
//! The foot always stays, and so does the heading of a dialog; what is between them scrolls when the
//! window is too low, also by Page Up and Page Down from any button, and fades where it goes on. The
//! heading of a question scrolls with its words: it can be the name of a thread, or several lines.
//! Tab stays inside, Escape leaves, and what had the keyboard before has it again afterwards: that is
//! Rune's `modal`. rune-kit's `Dialog` is not used: its room, its heading and the way it opens cannot
//! be set from outside.
//!
//! What a card does when it is agreed to is an [`Act`]. It never takes a press of the pointer that
//! was meant for what was there before: one while the card opens, and, where the button came to a
//! pointer that rests, one within the time of a double click. A hand that goes to the button is heard
//! as soon as the card is open, and the keyboard and what reads the screen aloud at once: they have
//! to go to it on purpose. A press that is not heard is answered: the button dims for a moment. No
//! press of the pointer gives an act the keyboard, heard or not, so that the next space somebody
//! types does not press it.
//!
//! That is for a card that a press opened. One that comes by itself, as after the answer of a server,
//! finds a hand and a keyboard that are busy with something else: [`Question::by_itself`]. The web has
//! none of these guards.
//!
//! Other than on the web, a narrow window keeps the card in the middle and the buttons in a row: the
//! web makes it a sheet at the bottom there, with what deletes as wide as the window and over
//! "Cancel". The ground is the kit's `scrim`, flat and without a blur as there.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use rune::tok::TextStyle;
use rune::{
    Color, El, ElementInfo, Icon, IntoPressHandler, Key, KeyEvent, Live, PointerEvent, ScrollFade,
    ScrollSpec, Transition, Tx, TxHandler, col, el, row, runtime_slot, text,
};
use rune_kit::{ScrollBar, ScrollBarStyle};

use crate::Paint;
use crate::button::{Button, IconButton, Size, Square, Variant};
use crate::values::{
    DIALOG, DIALOG_APART, DIALOG_BARE_OVER, DIALOG_BARE_UNDER, DIALOG_CROSS, DIALOG_FADE,
    DIALOG_FOOT, DIALOG_FOOT_GAP, DIALOG_GAP, DIALOG_MARGIN, DIALOG_OVER, DIALOG_PAD, DIALOG_ROUND,
    DIALOG_SMALLER, DIALOG_TITLE, DIALOG_TITLE_LINE, DIALOG_UNDER, DIALOG_WIDE, DIALOG_WORDS,
    DIALOG_WORDS_LINE, DIMMED, HOVER, QUESTION_HIGH, QUESTION_WIDE, USUAL, even,
};

/// An act that came to a pointer at rest waits for as long as the system's double click takes,
/// within these.
const WAIT: [f64; 2] = [0.5, 1.0];
/// What came by itself hears nothing for this long, in seconds: a hand or a word was on its way to
/// something else.
const ALONE: f64 = 0.7;
/// A hand that rests moves the pointer less than this, in points.
const STILL: f32 = 3.0;
/// Between a picture and the heading (`gap-2`).
const SIGN: f32 = 8.0;
/// How long an act stays dim that did not hear a press.
const DIM: Duration = Duration::from_millis(150);

/// How much sooner a body with its own room gives way than the heading.
const BODY_FIRST: f32 = 10_000.0;

/// The cards that are open over the window or a page of it: each [`Dialog`] and [`Question`], but not
/// one that is a part of its page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Open {
    /// How many there are. One that fades out is not open any more.
    pub cards: usize,
    /// How many ever came. It tells one that took the place of another in the same moment.
    pub came: u64,
}

/// What is open now. Asked while the window is drawn, which it is anew when a card comes or goes.
#[must_use]
pub fn open() -> Open {
    *runtime_slot(Open::default, None).borrow()
}

/// The card and the ground behind it.
struct Card {
    over: String,
    key: String,
    title: String,
    /// Whether the heading is drawn. It is said in any case.
    titled: bool,
    /// What stands before it.
    sign: Option<El>,
    role: &'static str,
    wide: f32,
    words: Option<String>,
    /// What is read aloud with the card, where that is more than the words.
    aloud: Option<String>,
    body: Vec<El>,
    /// What stands there instead of the body, with its own room, and what scrolls in it.
    plain: Option<(El, String)>,
    error: Option<String>,
    left: Option<El>,
    foot: Vec<El>,
    acts: Vec<Act>,
    /// The buttons that wait where the card came by itself.
    waits: Vec<Rc<RefCell<Stood>>>,
    cross: Option<(String, &'static Icon)>,
    /// What it does, where that is not what Escape does.
    crossed: Option<TxHandler>,
    /// The cross has the keyboard first.
    at_cross: bool,
    /// The first field of the body has it, also where the card has an act.
    in_body: bool,
    /// A bar stands beside what scrolls for as long as not all of it fits.
    bar: bool,
    /// No line is over the foot.
    bare: bool,
    outside: bool,
    /// The app's own keys.
    keys: Option<Keys>,
    close: TxHandler,
}

/// What hears a key, and says whether it has taken it.
type Hears = Box<dyn Fn(&KeyEvent, &mut Tx) -> bool>;
/// Puts the app's keys on the card, before those of the card itself.
type Keys = Box<dyn FnOnce(El, Hears) -> El>;

const PLAIN: ScrollSpec = ScrollSpec {
    stick_bottom: false,
};

/// What scrolls, and fades where it goes on.
fn fades(key: String, all: El) -> El {
    col()
        .key(key)
        .scroll(PLAIN)
        .scroll_fade(ScrollFade::feather(DIALOG_FADE))
        .scroll_margin(DIALOG_PAD)
        .shrink()
        .min_h(0.0)
        .child(all)
}

/// A bar beside what scrolls, for as long as not all of it fits.
fn barred(paint: Paint, scrolls: El) -> El {
    let bar = ScrollBarStyle::native(paint.muted, paint.words);
    scrolls.scroll_bar_styled(bar.inside().always_visible())
}

/// What scrolls in the body of a [`Dialog::plain`]: it fades where it goes on, and a bar stands
/// beside it where not all of it fits.
#[must_use]
pub fn scrolls(paint: Paint, key: impl Into<String>, all: El) -> El {
    barred(paint, fades(key.into(), all))
}

impl Card {
    fn asks(&self) -> bool {
        self.role == "alertdialog"
    }

    fn said(&self) -> String {
        format!("{}-words", self.key)
    }

    fn inside(&self) -> String {
        format!("{}-body", self.key)
    }

    fn heading(&mut self, paint: Paint) -> Option<El> {
        let kit = paint.kit;
        let font = TextStyle {
            size: kit.text_size(DIALOG_TITLE),
            line_height: kit.text_size(DIALOG_TITLE_LINE),
            ..kit.ty.ui_medium
        };
        let title = text(self.title.as_str()).font(font).color(paint.words);
        let title = title.role("heading");
        // The web lets a long heading run under the cross.
        let beside = if self.cross.is_some() {
            DIALOG_CROSS + Square::Lg.bounds().high - DIALOG_PAD
        } else {
            0.0
        };
        let title = title.wrap_anywhere();
        let title = match self.sign.take() {
            // In the middle of the first line, however many there are.
            Some(sign) => row()
                .gap(SIGN)
                .child(col().h(font.line_height).justify_center().child(sign))
                .child(title.shrink().min_w(0.0)),
            None => title,
        };
        self.titled.then(|| title.pr(beside))
    }

    /// Words of the size that is under the heading.
    fn line(paint: Paint, words: &str, color: Color) -> El {
        let kit = paint.kit;
        let font = TextStyle {
            size: kit.text_size(DIALOG_WORDS),
            line_height: kit.text_size(DIALOG_WORDS_LINE),
            ..kit.ty.ui
        };
        text(words).font(font).color(color).wrap_anywhere()
    }

    /// Everything over the foot: what stays, and what scrolls.
    fn inner(&mut self, paint: Paint) -> [Option<El>; 3] {
        let asks = self.asks();
        let title = self.heading(paint);
        let words = { self.words.as_deref() }.map(|words| {
            // What is asked about can be a path to copy.
            let words = Self::line(paint, words, paint.muted).key(self.said());
            if asks { words.selectable(true) } else { words }
        });
        let error = { self.error.as_deref() }.map(|error| {
            let key = format!("{}-error", self.key);
            let (card, line) = (self.key.clone(), key.clone());
            // Another one comes anew, and where the window is low it comes into sight.
            let place = col().key(format!("{key}:{}", error.replace('/', " ")));
            let place = place.on_mount_any(move |tx: &mut Tx| {
                tx.scroll_into_view_in(card.clone(), line.clone());
                tx.live_only();
            });
            let error = Self::line(paint, error, paint.red).role("alert");
            place.child(error.key(key))
        });
        // Between the body and the foot.
        let under = if self.bare {
            DIALOG_BARE_UNDER
        } else {
            DIALOG_PAD
        };
        let least = DIALOG_PAD + paint.kit.text_size(DIALOG_TITLE_LINE);
        let pad = |piece: El| piece.px(DIALOG_PAD).pt(DIALOG_PAD);
        let gives_way =
            |piece: El, least: f32| col().scroll(PLAIN).shrink().min_h(least).child(piece);
        if let Some((plain, _)) = self.plain.take() {
            let stays = title.is_some() || words.is_some();
            let stays = stays.then(|| {
                let head = col().gap(DIALOG_GAP).children(title).children(words);
                // The air under it stays, however long the rest is.
                let air = DIALOG_UNDER + DIALOG_OVER;
                gives_way(pad(head).pb(air), least + air)
            });
            let error = error.map(|error| pad(col().child(error)).pb(under));
            // It gives way before what stays over it: a line under the heading is not cut through.
            let plain = plain.shrink_by(BODY_FIRST).min_h(0.0);
            return [stays, Some(plain), error];
        }
        let rest: Vec<El> = { std::mem::take(&mut self.body).into_iter() }
            .chain(error)
            .collect();
        // It keeps its place in the tree when words come before it: a field in it keeps the caret.
        let rest = (!rest.is_empty()).then(|| {
            let key = format!("{}-pieces", self.key);
            col().key(key).gap(DIALOG_APART).children(rest)
        });
        if asks {
            // As much of the words as on the web, where they are all there is.
            let most = least + DIALOG_GAP + QUESTION_HIGH + DIALOG_PAD;
            let most = rest.is_none().then_some(most);
            let head = col().gap(DIALOG_GAP).children(title).children(words);
            let all = col().gap(DIALOG_UNDER + DIALOG_OVER).child(head);
            let all = pad(all.children(rest)).pb(DIALOG_PAD);
            return [None, Some(self.scroller(paint, all, most)), None];
        }
        if words.is_none() && rest.is_none() {
            return [
                title.map(|title| pad(col().child(title)).pb(DIALOG_PAD)),
                None,
                None,
            ];
        }
        let over = match (&title, &words) {
            (None, _) => DIALOG_PAD,
            (_, Some(_)) => DIALOG_GAP,
            _ => DIALOG_UNDER + DIALOG_OVER,
        };
        let all = col().gap(DIALOG_UNDER + DIALOG_OVER);
        let all = all.children(words).children(rest);
        let all = all.px(DIALOG_PAD).pt(over).pb(under);
        // One line of it always stays, and what is longer gives way too.
        let title = title.map(|title| gives_way(pad(col().child(title)), least));
        [title, Some(self.scroller(paint, all, None)), None]
    }

    /// What scrolls, at most so high.
    fn scroller(&self, paint: Paint, all: El, most: Option<f32>) -> El {
        let scrolls = fades(self.inside(), all);
        let scrolls = match most {
            Some(most) => scrolls.max_h(most),
            None => scrolls,
        };
        // Without a line over the buttons, a body that ends between two of its pieces looks whole.
        if self.bar || self.bare {
            barred(paint, scrolls)
        } else {
            scrolls
        }
    }

    fn foot(&mut self, paint: Paint) -> Option<El> {
        // While one is at work, the others are not pressed.
        let works = self.acts.iter().any(|act| act.busy);
        let acts = std::mem::take(&mut self.acts).into_iter();
        let acts: Vec<El> = acts.map(|act| act.build(paint, works)).collect();
        let left = self.left.take();
        if left.is_none() && self.foot.is_empty() && acts.is_empty() {
            return None;
        }
        let left = left.map(|left| [left, el().grow(1.0)]);
        // An error that comes over it moves it in the tree, and a press under way would be lost.
        let [line, over, under] = if self.bare {
            [0.0, DIALOG_BARE_OVER, DIALOG_PAD]
        } else {
            [1.0, DIALOG_FOOT, DIALOG_FOOT]
        };
        let foot = row()
            .key(format!("{}-foot", self.key))
            .flex_wrap()
            .justify_end()
            .gap(DIALOG_FOOT_GAP)
            .px(DIALOG_PAD)
            .pt(over)
            .pb(under)
            .border_sides([line, 0.0, 0.0, 0.0], paint.line)
            .border_layout()
            .children(left.into_iter().flatten())
            .children(std::mem::take(&mut self.foot))
            .children(acts);
        Some(foot)
    }

    fn cross(&mut self, paint: Paint) -> Option<El> {
        let (key, glyph) = self.cross.take()?;
        let edge = Some(DIALOG_CROSS);
        let deletes = !self.asks() && !self.acts.is_empty() && self.foot.is_empty();
        let first = self.at_cross || deletes;
        let cross = IconButton::new(glyph, "Close")
            .size(Square::Lg)
            .build(paint)
            .key(key)
            .pin(None, edge, edge, None)
            .on_press(self.crossed.take().unwrap_or_else(|| self.close.clone()))
            .press_on_return();
        Some(if first {
            // A hint shows at once at what the keyboard is on. Here nobody went to it, so the dialog
            // would open with "Close" over it. Its name stays for a screen reader.
            cross.help("").focusable(true).autofocus()
        } else {
            cross
        })
    }

    /// Where a dialog has an act, the keyboard begins at what says no: Rune would give it to the
    /// first stop of Tab, which can be the act. What the body gives it to itself comes before. Gives
    /// back what takes it where nothing says no.
    fn begins_at_no(&mut self) -> Option<El> {
        if self.asks() || self.acts.is_empty() || self.in_body {
            return None;
        }
        let mut foot = std::mem::take(&mut self.foot).into_iter();
        let no = foot.next().map(|no| no.focusable(true).autofocus());
        let none = no.is_none() && self.cross.is_none();
        self.foot = no.into_iter().chain(foot).collect();
        none.then(|| {
            let key = format!("{}-start", self.key);
            let start = el().key(key).label(self.title.as_str());
            let start = start.absolute(0.0, 0.0).size(1.0, 1.0);
            start.focusable(true).tab_index(-1).autofocus()
        })
    }

    /// The card alone, as a part of its page: it is as high as what it says, and the page has the keys.
    fn in_page(mut self, paint: Paint) -> El {
        let described = self.words.is_some().then(|| self.said());
        let inner = self.inner(paint).into_iter().flatten();
        let cross = self.cross(paint);
        let foot = self.foot(paint);
        let card = Self::face(paint, self.key, self.role, self.title, self.wide);
        let card = card.children(inner).children(foot).children(cross);
        match described {
            Some(said) => card.described_by(said),
            None => card,
        }
    }

    /// The card with nothing in it.
    fn face(paint: Paint, key: String, role: &'static str, title: String, wide: f32) -> El {
        col()
            .key(key)
            .role(role)
            .label(title)
            .w(wide)
            .max_w_full()
            .radius(DIALOG_ROUND)
            .fill(paint.raised)
            .border(1.0, paint.line)
            .border_layout()
    }

    fn build(mut self, paint: Paint) -> El {
        let start = self.begins_at_no();
        let scrolls = match &self.plain {
            Some((_, inside)) => inside.clone(),
            None => self.inside(),
        };
        let described = self.words.is_some().then(|| self.said());
        let inner = self.inner(paint).into_iter().flatten();
        let cross = self.cross(paint);
        let foot = self.foot(paint);
        let waits = std::mem::take(&mut self.waits);
        let aloud = self.aloud.take();
        let grows = Transition::scale(DIALOG_SMALLER).combined(Transition::opacity());
        let named = self.key.clone();
        // On the card, not on the ground: the next of several requests comes on the same one.
        let [came, went] = [(); 2].map(|()| runtime_slot(Open::default, None));
        let pages: Hears = Box::new(move |event, tx| {
            let pages = match &event.key {
                Key::PageUp => -1,
                Key::PageDown => 1,
                Key::Text(letter) if !letter.trim().is_empty() => {
                    for one in &waits {
                        one.borrow_mut().typed(tx.clock());
                    }
                    return false;
                }
                _ => return false,
            };
            // Rune gives these keys to whatever scrolls behind the dialog where nothing in it does.
            let (card, first) = (named.clone(), scrolls.clone());
            tx.read_elements_erased(move |_, shown, tx| {
                tx.scroll_page(pages_in(shown, &card, first, pages > 0), pages);
                tx.live_only();
            });
            tx.live_only();
            true
        });
        let card = Self::face(paint, self.key, self.role, self.title, self.wide)
            .max_h_full()
            .on_mount_any(move |_: &mut Tx| {
                let mut open = came.borrow_mut();
                open.cards += 1;
                open.came += 1;
            })
            .on_unmount_any(move |_: &mut Tx| {
                let mut open = went.borrow_mut();
                open.cards = open.cards.saturating_sub(1);
            })
            .box_shadow(paint.float())
            .transition(grows)
            .transition_motion(even(DIALOG), even(DIALOG))
            .modal_handler(self.outside, self.close);
        // A modal hears no key outside of itself.
        let card = match self.keys {
            Some(keys) => keys(card, pages),
            None => card.on_key_any(pages),
        };
        let mut card = card
            .children(start)
            .children(inner)
            .children(foot)
            .children(cross);
        if let Some(said) = described {
            card = card.described_by(said);
        }
        // It wins over the words.
        if let Some(aloud) = aloud {
            card = card.description(aloud);
        }
        col()
            .key(self.over)
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .padding(DIALOG_MARGIN)
            .items_center()
            .justify_center()
            .fill(paint.kit.c.scrim)
            .transition(Transition::opacity())
            .transition_motion(even(DIALOG), even(DIALOG))
            .hit()
            .child(card)
    }
}

/// What Page Up and Page Down move in the card, as a path or a key: the innermost around the keyboard
/// that goes on that way, else that of the key `first`, else any. A form can have a list with its own
/// scrolling, and at the end of the list the form goes on.
fn pages_in(shown: &[ElementInfo], card: &str, first: String, down: bool) -> String {
    let inside = |one: &ElementInfo, of: &ElementInfo| {
        let rest = one.path.strip_prefix(of.path.as_str());
        rest.is_some_and(|rest| rest.starts_with('/'))
    };
    let there: Vec<&ElementInfo> = shown.iter().filter(|one| !one.exiting).collect();
    // By its role too: a button behind it can have the same key. The last one lies over the others.
    let is_card = |one: &&ElementInfo| {
        ["dialog", "alertdialog"].contains(&one.role) && one.key.as_deref() == Some(card)
    };
    let Some(card) = there.iter().copied().rfind(is_card) else {
        return first;
    };
    let scrolls = |one: &ElementInfo| one.scroll_axes[1] && inside(one, card);
    let scrollers: Vec<&ElementInfo> = there.iter().copied().filter(|one| scrolls(one)).collect();
    let goes_on = |one: &ElementInfo| {
        let [_, top, _, high] = one.rect;
        there.iter().any(|it| {
            let [_, y, _, long] = it.rect;
            let past = match down {
                true => y + long > top + high + 1.0,
                false => y < top - 1.0,
            };
            // What lies in another one inside it is cut by that, and is no more of this one.
            let cut = |inner: &&ElementInfo| inside(inner, one) && inside(it, inner);
            past && inside(it, one) && !scrollers.iter().any(cut)
        })
    };
    let more: Vec<&ElementInfo> = scrollers
        .iter()
        .copied()
        .filter(|one| goes_on(one))
        .collect();
    let held = there.iter().find(|one| one.focused);
    let around =
        |one: &ElementInfo| held.is_some_and(|held| held.path == one.path || inside(held, one));
    // They come in the order of the tree: the last one around the keyboard is the innermost.
    let innermost = more.iter().rev().find(|one| around(one));
    let known = || more.iter().find(|one| one.key.as_ref() == Some(&first));
    match innermost.or_else(known).or(more.first()) {
        Some(one) => one.path.clone(),
        None => first,
    }
}

/// Something to fill in, to choose from or to read.
pub struct Dialog(Card);

impl Dialog {
    /// `over` is the key of the ground behind it, `key` that of the card. `close` is what Escape and
    /// the cross do.
    #[must_use]
    pub fn new<M>(
        over: impl Into<String>,
        key: impl Into<String>,
        title: impl Into<String>,
        close: impl IntoPressHandler<M>,
    ) -> Self {
        Self(Card {
            over: over.into(),
            key: key.into(),
            title: title.into(),
            titled: true,
            sign: None,
            role: "dialog",
            wide: DIALOG_WIDE,
            words: None,
            aloud: None,
            body: Vec::new(),
            plain: None,
            error: None,
            left: None,
            foot: Vec::new(),
            acts: Vec::new(),
            waits: Vec::new(),
            cross: None,
            crossed: None,
            at_cross: false,
            in_body: false,
            bar: false,
            bare: false,
            outside: false,
            keys: None,
            close: close.into_tx_handler(),
        })
    }

    /// As wide as its place on the web, which gives many a width of their own.
    #[must_use]
    pub fn wide(mut self, points: f32) -> Self {
        self.0.wide = points;
        self
    }

    /// The title is only said, not drawn: where the body begins with one of its own.
    #[must_use]
    pub fn untitled(mut self) -> Self {
        self.0.titled = false;
        self
    }

    /// A small picture before the heading.
    #[must_use]
    pub fn sign(mut self, sign: El) -> Self {
        self.0.sign = Some(sign);
        self
    }

    /// Under the heading: what it is for. It scrolls with the body.
    #[must_use]
    pub fn words(mut self, words: impl Into<String>) -> Self {
        self.0.words = Some(words.into());
        self
    }

    /// What it is about, piece under piece. It scrolls where the window is too low.
    #[must_use]
    pub fn body(mut self, pieces: impl IntoIterator<Item = El>) -> Self {
        self.0.body = pieces.into_iter().collect();
        self
    }

    /// A body with its own room and its own scrolling, from edge to edge, instead of
    /// [`Self::body`]. `scrolls` is the key of what Page Up and Page Down move in it, where the
    /// keyboard is in nothing that scrolls.
    #[must_use]
    pub fn plain(mut self, body: El, scrolls: impl Into<String>) -> Self {
        self.0.plain = Some((body, scrolls.into()));
        self
    }

    /// What went wrong, in red under the body.
    #[must_use]
    pub fn error(mut self, error: Option<String>) -> Self {
        self.0.error = error;
        self
    }

    /// What stands at the other end of the foot.
    #[must_use]
    pub fn left(mut self, left: El) -> Self {
        self.0.left = Some(left);
        self
    }

    /// A button that deletes or approves, with the guards of a question. It stands after those of
    /// [`Self::foot`], and the first of those is what says no: it has the keyboard when the dialog
    /// opens, else the cross. A field of the body that is to have it says `autofocus` itself.
    #[must_use]
    pub fn act(mut self, act: Act) -> Self {
        self.0.acts.push(act);
        self
    }

    /// The buttons, the one that does the thing last.
    #[must_use]
    pub fn foot(mut self, buttons: impl IntoIterator<Item = El>) -> Self {
        self.0.foot = buttons.into_iter().collect();
        self
    }

    /// A cross in the corner that closes it. Its key and its picture.
    #[must_use]
    pub fn cross(mut self, key: impl Into<String>, glyph: &'static Icon) -> Self {
        self.0.cross = Some((key.into(), glyph));
        self
    }

    /// What the cross does, where that is not what Escape does: as "Cancel", where that puts the
    /// keyboard into the message field.
    #[must_use]
    pub fn cross_does<M>(mut self, press: impl IntoPressHandler<M>) -> Self {
        self.0.crossed = Some(press.into_tx_handler());
        self
    }

    /// As [`Question::shows_bar`]: for a dialog that says what its act does.
    #[must_use]
    pub fn shows_bar(mut self) -> Self {
        self.0.bar = true;
        self
    }

    /// No line over the buttons, as the web app's wizards and forms have it (`variant="bare"`). A
    /// question has one. A bar beside the body says instead that more is below, where not all of it
    /// fits; a [`Self::plain`] body has it from [`scrolls`].
    #[must_use]
    pub fn bare(mut self) -> Self {
        self.0.bare = true;
        self
    }

    /// The cross has the keyboard when it opens: where there is nothing to fill in, and Return on the
    /// first button of the foot would do more than close it.
    #[must_use]
    pub fn begins_at_cross(mut self) -> Self {
        self.0.at_cross = true;
        self
    }

    /// The first field has the keyboard when it opens, also where there is an act: for one that is
    /// there to be filled in, and where Return in the field is what is wanted. `autofocus` on what
    /// the kit builds for a field does not do that, as it is the field's frame.
    #[must_use]
    pub fn begins_in_body(mut self) -> Self {
        self.0.in_body = true;
        self
    }

    /// A press beside it closes it. Not where something typed would be lost.
    #[must_use]
    pub fn closes_outside(mut self, closes: bool) -> Self {
        self.0.outside = closes;
        self
    }

    /// Keys while anything in the card but a text field has the keyboard, its buttons and the cross
    /// too: true takes the key. What is put on the built dialog hears none of them.
    #[must_use]
    pub fn on_key<S: 'static>(
        mut self,
        hears: impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static,
    ) -> Self {
        self.0.keys = Some(Box::new(move |card, own| {
            card.on_key(move |app: &mut S, event, tx| hears(app, event, tx) || own(event, tx))
        }));
        self
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        self.0.build(paint)
    }

    /// The card where the page has it, in the place of what it is about, as the web app's warning
    /// before Labs: nothing behind it is dimmed or held, Escape is the page's, and Tab goes on past
    /// it. Only for what has to be read before its page is there, never for an [`Act`].
    #[must_use]
    pub fn in_page(self, paint: Paint) -> El {
        debug_assert!(
            self.0.acts.is_empty(),
            "an act needs the ground of a dialog"
        );
        self.0.in_page(paint)
    }
}

/// Where an act stands and since when, and what the pointer did there.
struct Stood {
    place: Option<[f32; 4]>,
    since: f64,
    /// Its card came by itself, and nobody was waiting for it.
    alone: bool,
    /// Since when it is there to be read.
    came: f64,
    /// Where the pointer was first seen on it.
    at: Option<[f32; 2]>,
    /// The pointer went to it: it did not come to the pointer.
    meant: bool,
    /// A hand that went to it has pressed it, and was not heard.
    tried: bool,
    /// How much of it is seen.
    dim: Live<f32>,
}

impl Default for Stood {
    fn default() -> Self {
        Self {
            place: None,
            since: 0.0,
            alone: false,
            came: 0.0,
            at: None,
            meant: false,
            tried: false,
            dim: Live::new(1.0),
        }
    }
}

impl Stood {
    /// It came: whatever was before is over.
    fn came(&mut self, now: f64) {
        (self.place, self.came) = (None, now);
        self.begins(now);
    }

    /// A press from now on is a new one: of what was heard, a second one is not.
    fn begins(&mut self, now: f64) {
        (self.since, self.at) = (now, None);
        (self.meant, self.tried) = (false, false);
    }

    /// It stands at `place`: where that is another than before, everything begins anew.
    fn stands(&mut self, place: [f32; 4], now: f64) {
        let moved = |before: [f32; 4]| {
            { before.iter().zip(place) }.any(|(before, now)| (before - now).abs() > 0.5)
        };
        if self.place.is_some_and(moved) {
            self.came = now;
            self.begins(now);
        }
        self.place = Some(place);
    }

    /// The pointer is on it, at `place` of the window.
    fn points(&mut self, place: [f32; 2]) {
        let first = *self.at.get_or_insert(place);
        self.meant |= { first.iter().zip(place) }.any(|(first, now)| (first - now).abs() > STILL);
    }

    /// Whether what came by itself has been there for long enough.
    fn is_seen(&self, now: f64) -> bool {
        !self.alone || now - self.came >= ALONE
    }

    /// Somebody is still writing, and a word ends with a space, which presses what has the keyboard.
    fn typed(&mut self, now: f64) {
        if !self.is_seen(now) {
            self.came = now;
        }
    }

    /// Whether it hears a press of the pointer.
    fn hears(&self, now: f64, double_click: f64) -> bool {
        let wait = if self.meant {
            f64::from(DIALOG)
        } else {
            double_click.clamp(WAIT[0], WAIT[1])
        };
        now - self.since >= wait
    }

    /// It did not hear a press. `may`: only because it came too early.
    fn missed(&mut self, may: bool) {
        self.tried |= self.meant && may;
        self.dim.pulse(DIMMED, 1.0, DIM);
    }
}

/// The guard of the button with that key.
fn stood_of(key: &str) -> Rc<RefCell<Stood>> {
    let all = runtime_slot(HashMap::<String, Rc<RefCell<Stood>>>::default, None);
    let mut all = all.borrow_mut();
    Rc::clone(all.entry(key.to_owned()).or_default())
}

/// `press`, but not while its card is too new to have been read.
fn once_seen(stood: &Rc<RefCell<Stood>>, press: TxHandler) -> TxHandler {
    let stood = Rc::clone(stood);
    TxHandler::from_erased(move |state, tx: &mut Tx| {
        if stood.borrow().is_seen(tx.clock()) {
            press.call(state, tx);
        } else {
            stood.borrow_mut().missed(false);
            tx.live_only();
        }
    })
}

/// Tells `stood` when the button comes, where it stands, and when it becomes another: `what` is what
/// it says. One that could not be pressed is another too: it is not watched until it can.
fn watched(button: El, stood: &Rc<RefCell<Stood>>, what: &str) -> El {
    let [came, stands, turned] = [(); 3].map(|()| Rc::clone(stood));
    let mark = el().key(format!("act:{what}")).absolute(0.0, 0.0);
    let dim = stood.borrow().dim.smooth_with(even(HOVER));
    button
        .child(mark.on_mount_any(move |tx: &mut Tx| {
            turned.borrow_mut().begins(tx.clock());
            tx.live_only();
        }))
        .on_mount_any(move |tx: &mut Tx| {
            came.borrow_mut().came(tx.clock());
            tx.live_only();
        })
        .on_layout_any(move |place, tx: &mut Tx| {
            stands.borrow_mut().stands(place, tx.clock());
            tx.live_only();
        })
        .live_opacity(dim.rest_with(even(USUAL)))
}

/// What a question does when it is agreed to, or a dialog that deletes or approves.
pub struct Act {
    key: String,
    words: String,
    variant: Variant,
    disabled: bool,
    busy: bool,
    /// It has the keyboard when its card opens.
    first: bool,
    press: TxHandler,
    stood: Rc<RefCell<Stood>>,
}

impl Act {
    /// Made while the window is drawn. `press` is told only of a press that was meant for it. No two
    /// acts of a window that are seen at once have the same key.
    #[must_use]
    pub fn new<A: 'static>(
        key: impl Into<String>,
        words: impl Into<String>,
        press: impl Fn(&mut A, &mut Tx) + 'static,
    ) -> Self {
        Self::when(key, words, |_, _| true, press)
    }

    /// `may_of` is what the app knows besides: false for a press of the pointer that belongs to an
    /// earlier one at the same place. It is not asked again once a hand has moved on the button and
    /// pressed it too early: the earlier press was that one.
    #[must_use]
    pub fn when<A: 'static>(
        key: impl Into<String>,
        words: impl Into<String>,
        may_of: impl Fn(&A, &Tx) -> bool + 'static,
        press: impl Fn(&mut A, &mut Tx) + 'static,
    ) -> Self {
        let key = key.into();
        let stood = stood_of(&key);
        let guard = Rc::clone(&stood);
        let press = move |app: &mut A, tx: &mut Tx| {
            let now = tx.clock();
            let mut heard = guard.borrow().is_seen(now);
            let mut may = heard;
            if let Some(at) = tx.press_point() {
                let mut guard = guard.borrow_mut();
                guard.points([at.window_x, at.window_y]);
                may = heard && (guard.tried || may_of(app, tx));
                heard = may && guard.hears(now, tx.double_click_interval());
            }
            if !heard {
                guard.borrow_mut().missed(may);
                tx.live_only();
                return;
            }
            // Where the card stays open, a second press of this one is none either.
            guard.borrow_mut().begins(now);
            press(app, tx);
        };
        Self {
            key,
            words: words.into(),
            variant: Variant::Default,
            disabled: false,
            busy: false,
            first: false,
            press: TxHandler::new(press),
            stood,
        }
    }

    #[must_use]
    pub fn variant(mut self, variant: Variant) -> Self {
        self.variant = variant;
        self
    }

    /// Seen dimmed, and neither pressed nor reached by the keyboard.
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// What it does goes on: something turns in it, it keeps the keyboard, and neither it nor another
    /// act of the card is pressed. What says no and Escape are still heard: the caller says whether
    /// they stop the work, leave it going on, or do nothing until it is over.
    #[must_use]
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    /// The button alone, for a card that stands at the side and came by itself: there is no dialog
    /// to put it into.
    #[must_use]
    pub fn aside(self, paint: Paint, size: Size) -> El {
        self.stood.borrow_mut().alone = true;
        self.sized(paint, false, size)
    }

    /// `works`: one of the card's is at work.
    fn build(self, paint: Paint, works: bool) -> El {
        self.sized(paint, works, Size::Default)
    }

    fn sized(self, paint: Paint, works: bool, size: Size) -> El {
        let on = !self.disabled && !works;
        let built = Button::new(self.words.as_str())
            .variant(self.variant)
            .size(size)
            .disabled(!on && !self.busy)
            .loading(self.busy)
            .build(paint)
            // As a button of a web page: Return presses the one that has the keyboard.
            .press_on_return()
            // Not as there: a press leaves the keyboard where it is, mostly at what says no.
            .preserve_focus_on_press(true)
            .key(self.key);
        if !on {
            return built;
        }
        let built = if self.first {
            built.focusable(true).autofocus()
        } else {
            built
        };
        let points = Rc::clone(&self.stood);
        watched(built, &self.stood, &self.words)
            .on_pointer_move_any(move |at: PointerEvent, tx: &mut Tx| {
                points.borrow_mut().points([at.window_x, at.window_y]);
                tx.live_only();
            })
            .on_press(self.press)
    }
}

/// Asks before something is done. The button that says no has the keyboard when it opens, so that
/// Return does nothing; a press beside the card does nothing either.
pub struct Question {
    card: Card,
    no: (String, String),
    /// What the button does, where that is not what Escape does.
    declines: Option<TxHandler>,
    alone: bool,
    /// Nobody can say no just now.
    held: bool,
    /// The keyboard begins at the last act.
    at_act: bool,
}

impl Question {
    /// `over` is the key of the ground behind it, `key` that of the card. `close` is what Escape
    /// does and the button that says no: `no` is its key and its words.
    #[must_use]
    pub fn new<M>(
        over: impl Into<String>,
        key: impl Into<String>,
        title: impl Into<String>,
        close: impl IntoPressHandler<M>,
        no: (&str, &str),
    ) -> Self {
        let mut card = Dialog::new(over, key, title, close).0;
        (card.role, card.wide) = ("alertdialog", QUESTION_WIDE);
        Self {
            card,
            no: (no.0.to_owned(), no.1.to_owned()),
            declines: None,
            alone: false,
            held: false,
            at_act: false,
        }
    }

    /// It was not opened by a press just now: it came when a server had answered or a time was over.
    /// For 0.7 seconds, and as long as somebody writes on, neither what says no nor an act hears a
    /// press and Escape does nothing, whatever the hand does. Buttons in [`Self::body`] and
    /// [`Self::left`] are the caller's and are not held: such a question has none that matters there.
    #[must_use]
    pub fn by_itself(mut self, alone: bool) -> Self {
        self.alone = alone;
        self
    }

    /// What the button that says no does, where that is not what Escape does.
    #[must_use]
    pub fn declines<M>(mut self, press: impl IntoPressHandler<M>) -> Self {
        self.declines = Some(press.into_tx_handler());
        self
    }

    /// The button that says no is dimmed and does nothing, as long as a yes is on its way that cannot
    /// be stopped. It keeps the keyboard. What Escape does then is up to `close`.
    #[must_use]
    pub fn held(mut self, held: bool) -> Self {
        self.held = held;
        self
    }

    /// The keyboard begins at the last act and not at what says no, as the web has it before an
    /// update (`initialFocus: "confirm"`): Return agrees. Only where a person has just asked for the
    /// very thing and nothing is lost by it. An act that deletes, or that cannot be pressed when the
    /// card opens, does not get it, nor one of a card that came by itself.
    #[must_use]
    pub fn begins_at_act(mut self) -> Self {
        self.at_act = true;
        self
    }

    /// A small picture before the heading: whose question it is.
    #[must_use]
    pub fn sign(mut self, sign: El) -> Self {
        self.card.sign = Some(sign);
        self
    }

    /// Where not all of it fits, a bar says so for as long as that is so, whatever the system is set
    /// to: for what is agreed to unread otherwise. Without it, it only fades where it goes on.
    #[must_use]
    pub fn shows_bar(mut self) -> Self {
        self.card.bar = true;
        self
    }

    /// What it is about besides the words, piece under piece.
    #[must_use]
    pub fn body(mut self, pieces: impl IntoIterator<Item = El>) -> Self {
        self.card.body = pieces.into_iter().collect();
        self
    }

    /// What went wrong, in red under the words.
    #[must_use]
    pub fn error(mut self, error: Option<String>) -> Self {
        self.card.error = error;
        self
    }

    /// What stands at the other end of the foot.
    #[must_use]
    pub fn left(mut self, left: El) -> Self {
        self.card.left = Some(left);
        self
    }

    /// Under the heading: what will happen. Nothing where there is nothing to say.
    #[must_use]
    pub fn words(mut self, words: impl Into<String>) -> Self {
        self.card.words = Some(words.into()).filter(|words| !words.is_empty());
        self
    }

    /// What a screen reader says with the question instead of the words alone: these and what the
    /// body goes on with, where the words end in "lost:".
    #[must_use]
    pub fn aloud(mut self, words: impl Into<String>) -> Self {
        self.card.aloud = Some(words.into());
        self
    }

    /// Wider than the web's, where its buttons would not stand in one row.
    #[must_use]
    pub fn wide(mut self, points: f32) -> Self {
        self.card.wide = points;
        self
    }

    /// What agreeing does. Several stand in the order they are given.
    #[must_use]
    pub fn act(mut self, act: Act) -> Self {
        self.card.acts.push(act);
        self
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        let (mut card, (key, words)) = (self.card, self.no);
        let mut declines = self.declines.unwrap_or_else(|| card.close.clone());
        let stood = stood_of(&key);
        for act in &card.acts {
            act.stood.borrow_mut().alone = self.alone;
        }
        if self.alone {
            stood.borrow_mut().alone = true;
            declines = once_seen(&stood, declines);
            card.close = once_seen(&stood, card.close);
            card.waits = { card.acts.iter() }
                .map(|act| Rc::clone(&act.stood))
                .chain([Rc::clone(&stood)])
                .collect();
        }
        let mut at_act = false;
        if let Some(act) = card.acts.last_mut() {
            let harmless = matches!(act.variant, Variant::Default) && !act.disabled;
            at_act = self.at_act && !self.alone && harmless;
            act.first = at_act;
        }
        let no = Button::new(words)
            .variant(Variant::Secondary)
            .unavailable(self.held)
            .build(paint)
            .key(key)
            .focusable(true)
            .press_on_return();
        let no = if at_act { no } else { no.autofocus() };
        let no = if self.held { no } else { no.on_press(declines) };
        card.foot = vec![if self.alone {
            watched(no, &stood, "no")
        } else {
            no
        }];
        card.build(paint)
    }
}
