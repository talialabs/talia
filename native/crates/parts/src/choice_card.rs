//! A choice with a picture or a sentence: a card that is pressed as a whole, one of a few or one of
//! several (the web app's cards to add a provider, `settings/AddProviderInstanceDialog.tsx`). The
//! chosen one has a line in the colour of the keyboard's ring and a tick at its right top, whose
//! place is there before, so that nothing moves when it comes.
//!
//! The cards stand as their place wants them, in a column or in lines; [`one_of`] goes around all of
//! them. Long words wrap, one without a space too, and the card
//! grows.

use rune::tok::TextStyle;
use rune::{Color, Cursor, El, Spring, Tx, col, el, icon, row, text};
use rune_kit::{Acts, headless};

use crate::Paint;
use crate::checkbox::TICK;
use crate::choices::EDGE;
use crate::values::{
    CARD, CHOICE_APART, CHOICE_GAP, CHOICE_HIGH, CHOICE_PAD_HIGH, CHOICE_PAD_WIDE, DIMMED, HOVER,
    RING, SIGN, SIGN_LARGE, TEXT_LABEL, TEXT_META, even,
};

/// A line of its name, which the tick and what stands before the name are in the middle of.
const NAME: f32 = 20.0;
/// A line of what is said about it.
const ABOUT: f32 = 16.0;
/// At least a little less than half, so that no third one comes into the line. The card grows from there,
/// and the rest is for the gap.
const HALF: f32 = 0.48;

/// The cards of one choice: what they are to who hears the screen, one stop for Tab, and the arrows,
/// Home and End from card to card. Going to a card chooses it, as in the web app; where it is not to,
/// add `no_focus_follows()`, and Space and Enter choose.
#[must_use]
pub fn one_of(name: impl Into<String>, around: El) -> El {
    around.role("radiogroup").label(name).focus_group()
}

/// The cards two beside each other, all of the same width, for names that are short. They keep one
/// place in the tree at every width, so the keyboard stays on a card when the list changes.
#[must_use]
pub fn two_across(cards: impl IntoIterator<Item = El>) -> El {
    let half = |card: El| card.min_w_frac(HALF).grow(1.0);
    let mut cards: Vec<El> = cards.into_iter().map(half).collect();
    if cards.len() % 2 == 1 {
        // The last one is not wider than the others: its room is shared with an empty place, which has
        // the same at its sides as a card, since what grows starts from that.
        cards.push(half(el().px(CHOICE_PAD_WIDE + EDGE)));
    }
    row().flex_wrap().gap(CHOICE_APART).children(cards)
}

/// A card without its key.
pub struct ChoiceCard {
    words: String,
    about: Option<String>,
    said: Option<String>,
    before: Option<El>,
    below: Option<El>,
    on: bool,
    many: bool,
    disabled: bool,
    unavailable: bool,
    dimmed: bool,
    acts: Acts,
}

impl ChoiceCard {
    #[must_use]
    pub fn new(words: impl Into<String>, on: bool) -> Self {
        Self {
            words: words.into(),
            about: None,
            said: None,
            before: None,
            below: None,
            on,
            many: false,
            disabled: false,
            unavailable: false,
            dimmed: false,
            acts: Acts::default(),
        }
    }

    /// Under its name, muted.
    #[must_use]
    pub fn about(mut self, words: impl Into<String>) -> Self {
        self.about = Some(words.into());
        self
    }

    /// Its name for what reads the screen aloud. By itself that is its words and what is said about
    /// it.
    #[must_use]
    pub fn label(mut self, words: impl Into<String>) -> Self {
        self.said = Some(words.into());
        self
    }

    /// Its sign or picture, before the words.
    #[must_use]
    pub fn before(mut self, sign: El) -> Self {
        self.before = Some(sign);
        self
    }

    /// Something of its own under the words.
    #[must_use]
    pub fn below(mut self, one: El) -> Self {
        self.below = Some(one);
        self
    }

    /// Others can be chosen with it: it is a checkbox, and not to be put in [`one_of`].
    #[must_use]
    pub fn many(mut self) -> Self {
        self.many = true;
        self
    }

    /// Seen dimmed, and neither chosen nor reached by the keyboard.
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Seen dimmed and not chosen, but reached by the keyboard, so that one hears why: say it with
    /// [`ChoiceCard::about`].
    #[must_use]
    pub fn unavailable(mut self, unavailable: bool) -> Self {
        self.unavailable = unavailable;
        self
    }

    /// Seen dimmed, but pressed all the same: something is to be done before it can be chosen, and the
    /// press leads there.
    #[must_use]
    pub fn dimmed(mut self, dimmed: bool) -> Self {
        self.dimmed = dimmed;
        self
    }

    /// What a press does, and an arrow that comes to it in [`one_of`].
    #[must_use]
    pub fn on_press<S: 'static>(mut self, press: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(press);
        self
    }

    #[must_use]
    pub fn on_press_tx<S: 'static>(mut self, press: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.acts.press_tx(press);
        self
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        let kit = paint.kit;
        let said = self.said.unwrap_or_else(|| match &self.about {
            Some(about) => format!("{}, {about}", self.words),
            None => self.words.clone(),
        });
        let name = TextStyle {
            size: kit.text_size(TEXT_LABEL),
            line_height: kit.text_size(NAME),
            ..kit.ty.ui_medium
        };
        let small = TextStyle {
            size: kit.text_size(TEXT_META),
            line_height: kit.text_size(ABOUT),
            ..kit.ty.ui
        };
        let slot = || row().h(kit.text_size(NAME)).center();
        let about = self
            .about
            .map(|about| text(about).font(small).color(paint.muted).wrap_anywhere());
        let words = col()
            .grow(1.0)
            .min_w(0.0)
            .gap(2.0)
            .child(
                text(self.words)
                    .font(name)
                    .color(paint.words)
                    .wrap_anywhere(),
            )
            .children(about)
            .children(self.below);
        let tick = self.on.then(|| icon(&TICK, SIGN).color(paint.words));
        let inside = row()
            .grow(1.0)
            .min_w(0.0)
            .gap(CHOICE_GAP)
            .items_start()
            .children(self.before.map(|sign| slot().child(sign)))
            .child(words)
            .child(slot().w(SIGN_LARGE).children(tick));
        let [over, _] = paint.grounds();
        let (line, ground) = if self.on {
            (paint.ring(), over)
        } else {
            (paint.line, Color::TRANSPARENT)
        };
        let ease = even(HOVER);
        let mut card = row()
            .min_h(CHOICE_HIGH)
            .px(CHOICE_PAD_WIDE + EDGE)
            .py(CHOICE_PAD_HIGH + EDGE)
            .items_center()
            .radius(CARD)
            .border(EDGE, line)
            .fill(ground)
            .motion(Spring::new(HOVER, 0.0))
            .hover_motion(ease, ease)
            .focus_ring(RING, -RING, paint.ring())
            .child(inside);
        let off = self.disabled || self.unavailable;
        if off || self.dimmed {
            card = card.opacity(DIMMED);
        }
        card = if off {
            card.cursor(Cursor::NotAllowed)
        } else {
            card.hover_fill(over).cursor(Cursor::Pointer)
        };
        if self.many {
            return headless::Checkbox::new(self.on, card)
                .label(said)
                .disabled(self.disabled)
                .aria_disabled(self.unavailable)
                .with_acts(self.acts)
                .build();
        }
        headless::RadioItem::new("", said)
            .checked(self.on)
            .disabled(self.disabled)
            .aria_disabled(self.unavailable)
            .with_acts(self.acts)
            .visual(card)
            .build()
    }
}
