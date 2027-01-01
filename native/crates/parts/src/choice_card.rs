//! A choice with a picture or a sentence: a card that is pressed as a whole, one of a few or one of
//! several (the web app's cards to add a provider, `settings/AddProviderInstanceDialog.tsx`). The
//! chosen one has a line in the colour of the keyboard's ring and a tick at its right top, whose
//! place is there before, so that nothing moves when it comes. One that is chosen by its looks has a
//! large picture over its name ([`ChoiceCard::above`]), and the tick lies on the picture.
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
    CARD, CHOICE_APART, CHOICE_GAP, CHOICE_HIGH, CHOICE_PAD_HIGH, CHOICE_PAD_WIDE,
    CHOICE_PICTURE_GAP, CHOICE_PICTURE_PAD, CHOICE_PICTURES_APART, DIMMED, HOVER, RING, SIGN,
    SIGN_LARGE, TEXT_LABEL, TEXT_META, even,
};

/// A line of its name, which the tick and what stands before the name are in the middle of.
const NAME: f32 = 20.0;
/// A line of what is said about it.
const ABOUT: f32 = 16.0;
/// At least a little less than half, so that no third one comes into the line. The card grows from there,
/// and the rest is for the gap.
const HALF: f32 = 0.48;
/// The disc that the tick has on a picture, whose colours it cannot know.
const DISC: f32 = 20.0;
/// The disc from the picture's corner.
const DISC_IN: f32 = 6.0;
/// What the cards of a line are narrower than their share, all in all too little to be seen: a line that
/// is full to the last bit would break.
const SPARE: f32 = 0.01;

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

/// How wide each card of [`pictures`] is, with `across` of them in a line of this room.
#[must_use]
pub fn picture_card(across: u8, room: f32) -> f32 {
    let across = f32::from(across);
    (room - (across - 1.0) * CHOICE_PICTURES_APART) / across - SPARE
}

/// The room for the picture in a card that is so wide.
#[must_use]
pub fn picture_inside(card: f32) -> f32 {
    card - 2.0 * (CHOICE_PICTURE_PAD + EDGE)
}

/// How far down in its card the line with the name begins, under a picture that is so high.
#[must_use]
pub fn picture_name_top(high: f32) -> f32 {
    EDGE + CHOICE_PICTURE_PAD + high + CHOICE_PICTURE_GAP
}

/// Cards with a picture over their names, `across` of them in a line of this room. Like [`two_across`]
/// they keep one place in the tree when a narrower room has fewer in a line.
#[must_use]
pub fn pictures(across: u8, room: f32, cards: impl IntoIterator<Item = El>) -> El {
    let wide = picture_card(across, room);
    row()
        .flex_wrap()
        .gap(CHOICE_PICTURES_APART)
        .children(cards.into_iter().map(|card| card.w(wide)))
}

/// The line of a card, its ground, and that under the pointer. The chosen one has the stronger ground,
/// as a chip has: one under the pointer is not taken for it. One with a large picture stands on a page
/// (`raised`), and is raised from it as the page's other cards are.
fn colours(paint: Paint, on: bool, raised: bool) -> [Color; 3] {
    let [over, chosen] = paint.grounds();
    let (line, ground, over) = if on {
        (paint.ring(), chosen, chosen)
    } else {
        (paint.edge, Color::TRANSPARENT, over)
    };
    let under = |one| {
        if raised {
            rune_kit::over(one, paint.raised)
        } else {
            one
        }
    };
    [line, under(ground), under(over)]
}

/// The tick at the right top of a chosen card, over its picture.
fn tick_over(paint: Paint) -> El {
    let disc = row().size(DISC, DISC).radius(DISC / 2.0).center();
    let disc = disc
        .fill(paint.words)
        .child(icon(&TICK, SIGN).color(paint.ground));
    let line = row().absolute(0.0, 0.0).w_full().padding(DISC_IN);
    line.justify_end().child(disc)
}

/// The looks of a card with a picture for one that is not pressed as a whole, since it holds buttons of
/// its own or can be chosen in part. `face` is what is pressed to choose it, and the tick lies on it;
/// `rest` stands under it. Of the face only its key, its name and what a press does are the place's.
#[must_use]
pub fn framed(paint: Paint, on: bool, face: El, rest: impl IntoIterator<Item = El>) -> El {
    let [line, ground, _] = colours(paint, on, true);
    let [over, _] = paint.grounds();
    let ease = even(HOVER);
    let face = face
        .role("button")
        .focusable(true)
        .checked(on)
        .radius(CARD - EDGE)
        .hover_fill(over)
        .hover_motion(ease, ease)
        .cursor(Cursor::Pointer)
        .focus_ring(RING, -RING, paint.ring())
        .children(on.then(|| tick_over(paint)));
    col()
        .radius(CARD)
        .border(EDGE, line)
        .fill(ground)
        .motion(Spring::new(HOVER, 0.0))
        .child(face)
        .children(rest)
}

/// A card without its key.
pub struct ChoiceCard {
    words: String,
    about: Option<String>,
    said: Option<String>,
    above: Option<El>,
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
            above: None,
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

    /// What it looks like, large, over its name: [`picture_inside`] says how wide. What is said about it
    /// then stands at the end of the line with the name.
    #[must_use]
    pub fn above(mut self, picture: El) -> Self {
        self.above = Some(picture);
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
        let name = text(self.words)
            .font(name)
            .color(paint.words)
            .wrap_anywhere();
        let before = self.before.map(|sign| slot().child(sign));
        let pictured = self.above.is_some();
        let inside = if let Some(picture) = self.above {
            let disc = self.on.then(|| tick_over(paint));
            let line = row()
                .flex_wrap()
                .items_center()
                .gap(CHOICE_PICTURE_GAP)
                .children(before)
                .child(name.grow(1.0))
                .children(about);
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(CHOICE_PICTURE_GAP)
                .child(col().child(picture).children(disc))
                .child(line)
                .children(self.below)
        } else {
            let words = col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(name)
                .children(about)
                .children(self.below);
            let tick = self.on.then(|| icon(&TICK, SIGN).color(paint.words));
            row()
                .grow(1.0)
                .min_w(0.0)
                .gap(CHOICE_GAP)
                .items_start()
                .children(before)
                .child(words)
                .child(slot().w(SIGN_LARGE).children(tick))
        };
        let [line, ground, over] = colours(paint, self.on, pictured);
        let ease = even(HOVER);
        let card = if pictured {
            row().padding(CHOICE_PICTURE_PAD + EDGE).items_start()
        } else {
            row()
                .min_h(CHOICE_HIGH)
                .px(CHOICE_PAD_WIDE + EDGE)
                .py(CHOICE_PAD_HIGH + EDGE)
                .items_center()
        };
        let mut card = card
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
