//! A few choices side by side (`components/ui/toggle-group.tsx`): [`Segmented`], where one of them
//! is on, and [`Chips`], where several can be. Where they have no room they go on to a next line,
//! and words that are longer than a line wrap: nothing is cut.
//!
//! `rune-kit`'s `SegmentedControl` is not used: its segments are all as wide as its room divided,
//! cut their words, and never go on to a next line. What the keys do is `rune-headless`'s, as the
//! kit has it: Tab comes in once, at the one that is on, and the arrows, Home and End go from one to
//! the next. Going there chooses nothing, as in the web app: Space and Enter do.
//! [`Segmented::arrows_choose`] is for a choice that only shows something.
//!
//! The box is the web app's; the flat grounds are refurnish's, as a button's are. The words are 13
//! as a button's beside it, and as the web app's own wider one (`segmented-wide`).

use rune::tok::TextStyle;
use rune::{Align, Color, Cursor, El, Icon, Shadow, Spring, Tx, icon, row, text};
use rune_kit::{Acts, headless};

use crate::Paint;
use crate::values::{
    CHIP_GAP, CHIP_PAD, CONTROL_HIGH, DIMMED, HOVER, ITEM, RING, SEGMENT_DOWN, SEGMENT_GAP,
    SEGMENT_HIGH, SEGMENT_INK, SEGMENT_ON_DARK, SEGMENT_OVER, SEGMENT_OVER_DARK, SEGMENT_PAD,
    SEGMENT_SIGN, SEGMENT_SOFT, SEGMENT_TRACK, SEGMENTS, SIGN, TEXT_CONTROL, TEXT_META, even,
};

/// A line of the words: no taller than what is left of a segment with a little room, so that only
/// words that wrap make it higher.
const LINE: f32 = 16.0;

/// The line around a segment, a chip and a card, which the web app has also where it is not seen.
/// Rune draws a line inside and gives it no room.
pub(crate) const EDGE: f32 = 1.0;

/// One of the few.
pub struct Choice {
    key: String,
    words: String,
    sign: Option<&'static Icon>,
    said: Option<String>,
    on: bool,
    help: Option<String>,
    disabled: bool,
    unavailable: bool,
    acts: Acts,
}

/// How one is drawn.
struct Dress {
    rest: Color,
    /// Its ground under the pointer.
    over: Color,
    line: Option<Color>,
    shadow: Option<Shadow>,
    high: f32,
    pad: f32,
    /// How large its words are.
    size: f32,
}

impl Choice {
    /// `words` are seen, and are its name.
    #[must_use]
    pub fn new(key: impl Into<String>, words: impl Into<String>, on: bool) -> Self {
        Self {
            key: key.into(),
            words: words.into(),
            sign: None,
            said: None,
            on,
            help: None,
            disabled: false,
            unavailable: false,
            acts: Acts::default(),
        }
    }

    /// Seen instead of the words, which are its name and its tooltip then.
    #[must_use]
    pub fn sign(mut self, sign: &'static Icon) -> Self {
        self.help = Some(self.words.clone());
        self.sign = Some(sign);
        self
    }

    /// Its name for what reads the screen aloud, where the words that are seen say too little.
    #[must_use]
    pub fn label(mut self, name: impl Into<String>) -> Self {
        self.said = Some(name.into());
        self
    }

    /// The words of its tooltip, which are read aloud after its name.
    #[must_use]
    pub fn help(mut self, words: impl Into<String>) -> Self {
        self.help = Some(words.into());
        self
    }

    /// Seen dimmed, and neither chosen nor reached by the keyboard.
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// It cannot be chosen, and `why` is said: seen dimmed, but reached by the keyboard.
    #[must_use]
    pub fn unavailable(mut self, why: impl Into<String>) -> Self {
        self.unavailable = true;
        self.help(why)
    }

    /// What a press does, and with [`Segmented::arrows_choose`] an arrow that comes to it.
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

    /// The box and the words. `off`: all of them are switched off.
    fn draw(&self, paint: Paint, dress: &Dress, off: bool) -> El {
        let kit = paint.kit;
        let live = !(off || self.disabled || self.unavailable);
        let font = TextStyle {
            size: kit.text_size(dress.size),
            line_height: kit.text_size(LINE),
            ..kit.ty.ui_medium
        };
        let ink = if self.on { paint.words } else { paint.muted };
        let mut words = match self.sign {
            Some(sign) => icon(sign, SIGN).color(ink),
            None => text(self.words.as_str())
                .font(font)
                .color(ink)
                .align(Align::Center)
                .wrap()
                .shrink(),
        };
        if live && !self.on {
            words = words.group_color(paint.words);
        }
        let pad = dress.pad - self.sign.map_or(0.0, |_| SEGMENT_SIGN);
        let ease = even(HOVER);
        let mut one = row()
            .key(self.key.as_str())
            .min_h(dress.high)
            .max_w_full()
            .px(pad)
            .py((dress.high - LINE) / 2.0)
            .center()
            .radius(ITEM)
            .fill(dress.rest)
            .motion(Spring::new(HOVER, 0.0))
            .hover_motion(ease, ease)
            .focus_ring(RING, -RING, paint.ring())
            .child(words);
        if let Some(line) = dress.line {
            one = one.border(EDGE, line);
        }
        if let Some(shadow) = dress.shadow {
            one = one.box_shadow(shadow);
        }
        if let Some(help) = &self.help {
            one = one.help(help.as_str());
        }
        if !live {
            return one.opacity(DIMMED).cursor(Cursor::NotAllowed);
        }
        one.hover_group_pointer()
            .hover_fill(dress.over)
            .cursor(Cursor::Pointer)
    }
}

/// One of a few, all seen: a track with the chosen one raised in it. For two to five.
///
/// In a column it stretches as everything does: put it in a row where it has to be only as wide as
/// its words.
pub struct Segmented {
    key: String,
    name: String,
    all: Vec<Choice>,
    fill: bool,
    follows: bool,
    autofocus: bool,
    disabled: bool,
    snug: bool,
}

impl Segmented {
    /// `name`: what is chosen, for what reads the screen aloud.
    #[must_use]
    pub fn new(key: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            name: name.into(),
            all: Vec::new(),
            fill: false,
            follows: false,
            snug: false,
            autofocus: false,
            disabled: false,
        }
    }

    #[must_use]
    pub fn choice(mut self, one: Choice) -> Self {
        self.all.push(one);
        self
    }

    #[must_use]
    pub fn choices(mut self, all: impl IntoIterator<Item = Choice>) -> Self {
        self.all.extend(all);
        self
    }

    /// As wide as its room, and each of them the same part of it: in a form.
    #[must_use]
    pub fn fill(mut self) -> Self {
        self.fill = true;
        self
    }

    /// An arrow that comes to one chooses it, as with radios. Only where a choice does nothing but
    /// show something: on the way to the last one all between are chosen.
    #[must_use]
    pub fn arrows_choose(mut self) -> Self {
        self.follows = true;
        self
    }

    /// For a bar whose own words have little room: the same with smaller words and less beside them.
    #[must_use]
    pub fn snug(mut self) -> Self {
        self.snug = true;
        self
    }

    /// A dialog that opens puts the keyboard on the chosen one.
    #[must_use]
    pub fn autofocus(mut self) -> Self {
        self.autofocus = true;
        self
    }

    /// All of them are switched off, as while what they decide is being done. The keyboard stays
    /// where it is, and still reaches them.
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        let input = |share: f32| paint.input.alpha(paint.input.a * share);
        let (on, over) = if paint.kit.dark {
            (input(SEGMENT_ON_DARK), input(SEGMENT_OVER_DARK))
        } else {
            (paint.raised, paint.raised.alpha(SEGMENT_OVER))
        };
        let raised = Shadow {
            y: SEGMENT_DOWN,
            blur: SEGMENT_SOFT,
            color: Color::BLACK.alpha(SEGMENT_INK),
            ..Shadow::default()
        };
        let mut track = row()
            .flex_wrap()
            .max_w_full()
            .shrink()
            .padding(SEGMENT_GAP)
            .gap(SEGMENT_GAP)
            .radius(SEGMENTS)
            .fill(input(SEGMENT_TRACK));
        if self.fill {
            track = track.w_full();
        }
        let (fill, disabled, autofocus) = (self.fill, self.disabled, self.autofocus);
        let (pad, size) = if self.snug {
            (CHIP_PAD, TEXT_META)
        } else {
            (SEGMENT_PAD + EDGE, TEXT_CONTROL)
        };
        let all = self.all.into_iter().map(|one| {
            let dress = Dress {
                rest: if one.on { on } else { Color::TRANSPARENT },
                over: if one.on { on } else { over },
                line: None,
                shadow: one.on.then_some(raised),
                high: SEGMENT_HIGH,
                pad,
                size,
            };
            let drawn = one.draw(paint, &dress, disabled);
            // One that only grows is never narrower than its longest word: then it goes to the next
            // line.
            let drawn = if fill {
                drawn.grow(1.0)
            } else {
                drawn.shrink()
            };
            let drawn = if autofocus && one.on {
                drawn.autofocus()
            } else {
                drawn
            };
            headless::RadioItem::new(one.key, one.said.unwrap_or(one.words))
                .checked(one.on)
                .disabled(one.disabled)
                .aria_disabled(one.unavailable)
                .with_acts(one.acts)
                .visual(drawn)
        });
        let group = headless::RadioGroup::new(self.key)
            .label(self.name)
            .aria_disabled(disabled)
            .container(track)
            .items(all);
        if self.follows {
            group.build()
        } else {
            group.no_focus_follows().build()
        }
    }
}

/// Several of a few, each on or off by itself: chips with a line around them.
pub struct Chips {
    key: String,
    name: String,
    all: Vec<Choice>,
}

impl Chips {
    /// `name`: what is chosen, for what reads the screen aloud.
    #[must_use]
    pub fn new(key: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            name: name.into(),
            all: Vec::new(),
        }
    }

    #[must_use]
    pub fn choices(mut self, all: impl IntoIterator<Item = Choice>) -> Self {
        self.all.extend(all);
        self
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        let [over, on] = paint.grounds();
        let all = self.all.into_iter().map(|one| {
            let dress = Dress {
                rest: if one.on { on } else { Color::TRANSPARENT },
                over: if one.on { on } else { over },
                line: Some(paint.line),
                shadow: None,
                high: CONTROL_HIGH,
                pad: CHIP_PAD,
                size: TEXT_CONTROL,
            };
            let drawn = one.draw(paint, &dress, false).shrink();
            headless::Checkbox::new(one.on, drawn)
                .label(one.said.unwrap_or(one.words))
                .disabled(one.disabled)
                .aria_disabled(one.unavailable)
                .with_acts(one.acts)
                .build()
        });
        row()
            .key(self.key)
            .role("group")
            .label(self.name)
            .focus_group()
            .flex_wrap()
            .max_w_full()
            .gap(CHIP_GAP)
            .children(all)
    }
}
