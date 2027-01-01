//! The steps of a window that has several (`components/ui/wizard.tsx`, `WizardSteps`): each a circle
//! with its number and its name, the present one with a line around it, one that is done with a tick.
//! They show where one is, and a press goes there.
//!
//! On purpose other than the web app: in a narrow window the names stay, and without room a step goes
//! on to a next line. There only the circles are left, which say nothing but how many steps there are.
//! And what reads the screen aloud hears how many there are, not only which one it is at.

use rune::tok::TextStyle;
use rune::{Color, Current, Cursor, El, Tx, icon, row, text};
use rune_kit::Acts;

use crate::Paint;
use crate::checkbox::TICK;
use crate::choices::EDGE;
use crate::values::{
    HOVER, RING, STEP_AFTER, STEP_BEFORE, STEP_DONE, STEP_GAP, STEP_HIGH, STEP_LATER, STEP_NOW,
    STEP_SIGN, STEP_TICK, STEPS_APART, TEXT_META, TEXT_MICRO, even,
};

/// The app's colours for what is done and for what goes on.
#[derive(Clone, Copy, Debug)]
pub struct Inks {
    pub done: Color,
    pub now: Color,
}

/// One of them.
pub struct Step {
    key: String,
    words: String,
    chosen: Option<String>,
    disabled: bool,
    unavailable: bool,
    mark: Option<El>,
    acts: Acts,
}

impl Step {
    /// The key stays the same when another step is the present one: the keyboard then stays on it.
    #[must_use]
    pub fn new(key: impl Into<String>, words: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            words: words.into(),
            chosen: None,
            disabled: false,
            unavailable: false,
            mark: None,
            acts: Acts::default(),
        }
    }

    /// What was chosen in it, which is read aloud once it is done.
    #[must_use]
    pub fn chosen(mut self, words: Option<String>) -> Self {
        self.chosen = words;
        self
    }

    /// One cannot go there yet, and the keyboard passes it over.
    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// One cannot go there just now, as while something is saved: the keyboard stays where it is.
    #[must_use]
    pub fn unavailable(mut self, unavailable: bool) -> Self {
        self.unavailable = unavailable;
        self
    }

    /// Something of the app's that lies over it and is not seen, as what notes where it stands.
    #[must_use]
    pub fn mark(mut self, mark: El) -> Self {
        self.mark = Some(mark);
        self
    }

    /// Goes there. The present one is never pressed.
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

    /// The step `at` of `all`, where `now` is the present one.
    fn build(self, paint: Paint, inks: Inks, [at, now, all]: [usize; 3]) -> El {
        let kit = paint.kit;
        let (done, present) = (at < now, at == now);
        let font = |size| TextStyle {
            size: kit.text_size(size),
            line_height: 0.0,
            ..kit.ty.ui_medium
        };
        let live = !(present || self.disabled || self.unavailable);
        let (ink, ground) = if done {
            (inks.done, inks.done.alpha(STEP_DONE))
        } else if present {
            (inks.now, inks.now.alpha(STEP_NOW))
        } else {
            (paint.muted, paint.words.alpha(STEP_LATER))
        };
        let sign = if done {
            icon(&TICK, STEP_TICK).color(ink)
        } else {
            text((at + 1).to_string()).font(font(TEXT_MICRO)).color(ink)
        };
        let circle = row()
            .size(STEP_SIGN, STEP_SIGN)
            .shrink_by(0.0)
            .radius(STEP_SIGN / 2.0)
            .center()
            .fill(ground)
            .child(sign);
        let ink = if present { paint.words } else { paint.muted };
        let mut words = text(self.words.as_str())
            .font(font(TEXT_META))
            .color(ink)
            .min_w(0.0)
            .truncate();
        if live {
            words = words.group_color(paint.words);
        }
        let mut said = format!("{}, step {} of {all}", self.words, at + 1);
        if let Some(chosen) = self.chosen.filter(|_| done) {
            said = format!("{said}, {chosen}");
        }
        let ease = even(HOVER);
        let mut one = row()
            .key(self.key)
            .role("button")
            .label(said)
            .focusable(!self.disabled)
            .aria_disabled(self.disabled || self.unavailable)
            .press_on_return()
            .h(STEP_HIGH)
            .max_w_full()
            .pl(STEP_BEFORE + EDGE)
            .pr(STEP_AFTER + EDGE)
            .gap(STEP_GAP)
            .items_center()
            .radius(STEP_HIGH / 2.0)
            .hover_motion(ease, ease)
            .focus_ring(RING, -RING, paint.ring())
            .child(circle.a11y_hidden())
            .child(words.a11y_hidden())
            .children(self.mark);
        if present {
            one = one
                .current(Current::Step)
                .fill(paint.raised)
                .border(EDGE, paint.line);
        }
        if live {
            one = one.hover_group_pointer().cursor(Cursor::Pointer);
        }
        self.acts.apply(one, live)
    }
}

/// All of them, of which `now` is the present one, counted from nought.
#[must_use]
pub fn steps(
    paint: Paint,
    inks: Inks,
    key: impl Into<String>,
    now: usize,
    all: impl IntoIterator<Item = Step>,
) -> El {
    let all: Vec<Step> = all.into_iter().collect();
    let many = all.len();
    let each = all.into_iter().enumerate().map(|(at, one)| {
        let one = one.build(paint, inks, [at, now, many]);
        row().role("listitem").max_w_full().child(one)
    });
    row()
        .key(key.into())
        .role("list")
        .label("Setup progress")
        .flex_wrap()
        .gap(STEPS_APART)
        .children(each)
}
