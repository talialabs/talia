//! A dialog (`components/ui/dialog.tsx`) and a question before something is done
//! (`components/ui/alert-dialog.tsx`): a card in the middle of what it lies over, with a heading,
//! what is said or asked, and the buttons in its foot. The ground behind fades with it.
//!
//! The heading and the foot always stay; what is between them scrolls when the window is too low,
//! also by Page Up and Page Down from any button. Tab stays inside, Escape leaves, and what had the
//! keyboard before has it again afterwards: that is Rune's `modal`. rune-kit's `Dialog` is not used:
//! its room, its heading and the way it opens cannot be set from outside.
//!
//! What a question does when it is agreed to is an [`Act`]. It never takes a press of the pointer
//! that was meant for what was there before: one while the card opens, and, where the button came to
//! a pointer that rests, one within the time of a double click. A hand that goes to the button is
//! heard as soon as the card is open, and the keyboard and what reads the screen aloud at once: they
//! have to go to it on purpose. The web has no such guard. A press that is not heard is answered: the
//! button dims for a moment.
//!
//! Other than on the web, a narrow window keeps the card in the middle and the buttons in a row: the
//! web makes it a sheet at the bottom there, with what deletes as wide as the window and over
//! "Cancel". And the ground is the app's plain dark one: the web's blurs the whole window, which
//! is drawn anew with each frame that changes behind it.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use rune::tok::TextStyle;
use rune::{
    Color, El, Icon, IntoPressHandler, Key, KeyEvent, Live, PointerEvent, ScrollFade, ScrollSpec,
    Transition, Tx, TxHandler, col, row, runtime_slot, text,
};

use crate::Paint;
use crate::button::{Button, IconButton, Square, Variant};
use crate::values::{
    DIALOG, DIALOG_APART, DIALOG_CROSS, DIALOG_FADE, DIALOG_FOOT, DIALOG_FOOT_GAP, DIALOG_GAP,
    DIALOG_MARGIN, DIALOG_OVER, DIALOG_PAD, DIALOG_ROUND, DIALOG_SMALLER, DIALOG_TITLE,
    DIALOG_TITLE_LINE, DIALOG_UNDER, DIALOG_WIDE, DIALOG_WORDS, DIALOG_WORDS_LINE, DIMMED, HOVER,
    QUESTION_HIGH, QUESTION_WIDE, USUAL, even,
};

/// How dark the ground behind is: the app's own.
const GROUND: f32 = 0.35;
/// An act that came to a pointer at rest waits for as long as the system's double click takes,
/// within these.
const WAIT: [f64; 2] = [0.5, 1.0];
/// A hand that rests moves the pointer less than this, in points.
const STILL: f32 = 3.0;
/// How long an act stays dim that did not hear a press.
const DIM: Duration = Duration::from_millis(150);

/// The card and the ground behind it.
struct Card {
    over: String,
    key: String,
    title: String,
    role: &'static str,
    wide: f32,
    words: Option<String>,
    body: Vec<El>,
    foot: Vec<El>,
    cross: Option<(String, &'static Icon)>,
    outside: bool,
    close: TxHandler,
}

const PLAIN: ScrollSpec = ScrollSpec {
    stick_bottom: false,
};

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

    /// What Page Up and Page Down move.
    fn scrolls(&self) -> Option<String> {
        if !self.body.is_empty() {
            Some(self.inside())
        } else if self.asks() && self.words.is_some() {
            Some(self.said())
        } else {
            None
        }
    }

    /// The heading, and the words under it.
    fn head(&self, paint: Paint) -> El {
        let kit = paint.kit;
        let font = |size: f32, line: f32, face: TextStyle| TextStyle {
            size: kit.text_size(size),
            line_height: kit.text_size(line),
            ..face
        };
        let title = text(self.title.as_str())
            .font(font(DIALOG_TITLE, DIALOG_TITLE_LINE, kit.ty.ui_medium))
            .color(paint.words)
            .wrap_anywhere();
        // The web lets a long heading run under the cross.
        let title = if self.cross.is_some() {
            title.pr(DIALOG_CROSS + Square::Lg.bounds().high - DIALOG_PAD)
        } else {
            title
        };
        let words = self.words.as_deref().map(|words| {
            let words = text(words)
                .font(font(DIALOG_WORDS, DIALOG_WORDS_LINE, kit.ty.ui))
                .color(paint.muted)
                .wrap_anywhere();
            if !self.asks() {
                return words.key(self.said());
            }
            // What is asked about can be a path to copy, or a long list.
            col()
                .key(self.said())
                .scroll(PLAIN)
                .shrink()
                .min_h(0.0)
                .max_h(QUESTION_HIGH)
                .child(words.selectable(true))
        });
        let head = col()
            .padding(DIALOG_PAD)
            .gap(DIALOG_GAP)
            .child(title)
            .children(words);
        let head = if self.body.is_empty() {
            head
        } else {
            head.pb(DIALOG_UNDER)
        };
        if self.asks() {
            // The words give way in a low window, and the heading does not.
            let least = DIALOG_PAD + kit.text_size(DIALOG_TITLE_LINE);
            head.shrink().min_h(least)
        } else {
            head
        }
    }

    fn body(&mut self) -> Option<El> {
        if self.body.is_empty() {
            return None;
        }
        let pieces = col()
            .padding(DIALOG_PAD)
            .pt(DIALOG_OVER)
            .gap(DIALOG_APART)
            .children(std::mem::take(&mut self.body));
        let body = col()
            .key(self.inside())
            .scroll(PLAIN)
            .scroll_fade(ScrollFade::feather(DIALOG_FADE))
            .shrink()
            .min_h(0.0)
            .child(pieces);
        Some(body)
    }

    fn foot(&mut self, paint: Paint) -> Option<El> {
        if self.foot.is_empty() {
            return None;
        }
        let foot = row()
            .flex_wrap()
            .justify_end()
            .gap(DIALOG_FOOT_GAP)
            .px(DIALOG_PAD)
            .py(DIALOG_FOOT)
            .border_sides([1.0, 0.0, 0.0, 0.0], paint.line)
            .border_layout()
            .children(std::mem::take(&mut self.foot));
        Some(foot)
    }

    fn cross(&mut self, paint: Paint) -> Option<El> {
        let (key, glyph) = self.cross.take()?;
        let edge = Some(DIALOG_CROSS);
        let cross = IconButton::new(glyph, "Close")
            .size(Square::Lg)
            .build(paint)
            .key(key)
            .pin(None, edge, edge, None)
            .on_press(self.close.clone())
            .press_on_return();
        Some(cross)
    }

    fn build(mut self, paint: Paint) -> El {
        let scrolls = self.scrolls();
        let described = (self.asks() && self.words.is_some()).then(|| self.said());
        let head = self.head(paint);
        let (body, foot) = (self.body(), self.foot(paint));
        let cross = self.cross(paint);
        let grows = Transition::scale(DIALOG_SMALLER).combined(Transition::opacity());
        let mut card = col()
            .key(self.key)
            .role(self.role)
            .label(self.title)
            .w(self.wide)
            .max_w_full()
            .max_h_full()
            .radius(DIALOG_ROUND)
            .fill(paint.raised)
            .border(1.0, paint.line)
            .border_layout()
            .box_shadow(paint.float())
            .transition(grows)
            .transition_motion(even(DIALOG), even(DIALOG))
            .modal_handler(self.outside, self.close)
            // Rune gives these keys to whatever scrolls behind the dialog where nothing in it does.
            .on_key_any(move |event: &KeyEvent, tx: &mut Tx| {
                let pages = match event.key {
                    Key::PageUp => -1,
                    Key::PageDown => 1,
                    _ => return false,
                };
                if let Some(scrolls) = &scrolls {
                    tx.scroll_page(scrolls.clone(), pages);
                }
                tx.live_only();
                true
            })
            .child(head)
            .children(body)
            .children(foot)
            .children(cross);
        if let Some(said) = described {
            card = card.described_by(said);
        }
        col()
            .key(self.over)
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .padding(DIALOG_MARGIN)
            .items_center()
            .justify_center()
            .fill(Color::BLACK.alpha(GROUND))
            .transition(Transition::opacity())
            .transition_motion(even(DIALOG), even(DIALOG))
            .hit()
            .child(card)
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
            role: "dialog",
            wide: DIALOG_WIDE,
            words: None,
            body: Vec::new(),
            foot: Vec::new(),
            cross: None,
            outside: false,
            close: close.into_tx_handler(),
        })
    }

    /// As wide as its place on the web, which gives many a width of their own.
    #[must_use]
    pub fn wide(mut self, points: f32) -> Self {
        self.0.wide = points;
        self
    }

    /// Under the heading: what it is for.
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

    /// A press beside it closes it. Not where something typed would be lost.
    #[must_use]
    pub fn closes_outside(mut self, closes: bool) -> Self {
        self.0.outside = closes;
        self
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        self.0.build(paint)
    }
}

/// Where an act stands and since when, and what the pointer did there.
struct Stood {
    place: Option<[f32; 4]>,
    since: f64,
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
        self.place = None;
        self.begins(now);
    }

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
            self.begins(now);
        }
        self.place = Some(place);
    }

    /// The pointer is on it, at `place` of the window.
    fn points(&mut self, place: [f32; 2]) {
        let first = *self.at.get_or_insert(place);
        self.meant |= { first.iter().zip(place) }.any(|(first, now)| (first - now).abs() > STILL);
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

/// What a question does when it is agreed to.
pub struct Act {
    key: String,
    words: String,
    variant: Variant,
    disabled: bool,
    press: TxHandler,
    stood: Rc<RefCell<Stood>>,
}

impl Act {
    /// Made while the window is drawn. `press` is told only of a press that was meant for it.
    #[must_use]
    pub fn new<A: 'static>(
        key: impl Into<String>,
        words: impl Into<String>,
        press: impl Fn(&mut A, &mut Tx) + 'static,
    ) -> Self {
        Self::when(key, words, |_, _| true, press)
    }

    /// `may` is what the app knows besides: false for a press of the pointer that belongs to an
    /// earlier one at the same place. It is not asked again once a hand has gone to the button and
    /// pressed it too early: the earlier press was that one.
    #[must_use]
    pub fn when<A: 'static>(
        key: impl Into<String>,
        words: impl Into<String>,
        may: impl Fn(&A, &Tx) -> bool + 'static,
        press: impl Fn(&mut A, &mut Tx) + 'static,
    ) -> Self {
        let key = key.into();
        let all = runtime_slot(HashMap::<String, Rc<RefCell<Stood>>>::default, None);
        let stood = Rc::clone(all.borrow_mut().entry(key.clone()).or_default());
        let guard = Rc::clone(&stood);
        let press = move |app: &mut A, tx: &mut Tx| {
            if let Some(at) = tx.press_point() {
                let mut guard = guard.borrow_mut();
                guard.points([at.window_x, at.window_y]);
                let may = guard.tried || may(app, tx);
                if !may || !guard.hears(tx.clock(), tx.double_click_interval()) {
                    guard.missed(may);
                    tx.live_only();
                    return;
                }
            }
            press(app, tx);
        };
        Self {
            key,
            words: words.into(),
            variant: Variant::Default,
            disabled: false,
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

    fn build(self, paint: Paint) -> El {
        let built = Button::new(self.words)
            .variant(self.variant)
            .disabled(self.disabled)
            .build(paint)
            // As a button of a web page: Return presses the one that has the keyboard.
            .press_on_return();
        let [came, stands, points] = [(); 3].map(|()| Rc::clone(&self.stood));
        let built = built
            .key(self.key)
            .on_mount_any(move |tx: &mut Tx| {
                came.borrow_mut().came(tx.clock());
                tx.live_only();
            })
            .on_layout_any(move |place, tx: &mut Tx| {
                stands.borrow_mut().stands(place, tx.clock());
                tx.live_only();
            });
        if self.disabled {
            return built;
        }
        let dim = self.stood.borrow().dim.smooth_with(even(HOVER));
        built
            .live_opacity(dim.rest_with(even(USUAL)))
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
    no: (String, String, TxHandler),
    acts: Vec<Act>,
}

impl Question {
    /// `over` is the key of the ground behind it, `key` that of the card. `close` is what Escape
    /// does, and `no` the button that says no: its key, its words and what it does.
    #[must_use]
    pub fn new<C, N>(
        over: impl Into<String>,
        key: impl Into<String>,
        title: impl Into<String>,
        close: impl IntoPressHandler<C>,
        no: (&str, &str, impl IntoPressHandler<N>),
    ) -> Self {
        let mut card = Dialog::new(over, key, title, close).0;
        (card.role, card.wide) = ("alertdialog", QUESTION_WIDE);
        Self {
            card,
            no: (no.0.to_owned(), no.1.to_owned(), no.2.into_tx_handler()),
            acts: Vec::new(),
        }
    }

    /// Under the heading: what will happen. Nothing where there is nothing to say.
    #[must_use]
    pub fn words(mut self, words: impl Into<String>) -> Self {
        self.card.words = Some(words.into()).filter(|words| !words.is_empty());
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
        self.acts.push(act);
        self
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        let (mut card, (key, words, press)) = (self.card, self.no);
        let no = Button::new(words)
            .variant(Variant::Secondary)
            .build(paint)
            .key(key)
            .on_press(press)
            .press_on_return()
            .autofocus();
        let acts = self.acts.into_iter().map(|act| act.build(paint));
        card.foot = std::iter::once(no).chain(acts).collect();
        card.build(paint)
    }
}
