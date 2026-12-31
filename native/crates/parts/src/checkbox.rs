//! A checkbox (`components/ui/checkbox.tsx`). `rune-kit`'s own is not used: it draws one that is
//! switched off and ticked without its fill, fills one that is ticked for some, has one size of
//! mark, and its ring lies outside. What a press and the keys do is `rune-headless`'s, as the kit
//! has it. The boxes inside the kit's own parts are still its own: [`dress`] gives them the colours.
//!
//! Not made: the web's soft shadow of a point under the box, and the gap of the ground's colour
//! between the fill of a ticked box and the keyboard's ring.

use rune::{Color, El, Icon, Tx, col, el, icon, row, text};
use rune_kit::{Acts, CheckboxColors, Kit, headless};

use crate::Paint;
use crate::values::{self, CHECK_DARK, CHECK_ICON, CHECKBOX, DIMMED, KBD, RING};

/// Between a box and its words, and the height of a line of them: as the kit's checkbox has them,
/// and as the app's rows are made for. The web app has no such row.
const GAP: f32 = 12.0;
const LINE: f32 = 24.0;

pub(crate) static TICK: Icon = Icon {
    name: "parts-tick",
    view: 24.0,
    body: values::TICK,
};
static DASH: Icon = Icon {
    name: "parts-dash",
    view: 24.0,
    body: values::DASH,
};

/// Gives the kit's boxes their look: filled with `words` and the mark in `ground` when ticked, the
/// `ground` inside a `line` when not.
pub fn dress(kit: &mut Kit, words: Color, ground: Color, line: Color) {
    kit.metrics.checkbox = Some(CheckboxColors {
        fill: words,
        border: words,
        mark: ground,
        unchecked_fill: Some(ground),
        unchecked_border: Some(line),
        size: CHECKBOX,
        radius: KBD,
        border_width: 1.0,
    });
}

/// The box itself: filled when ticked; inside its edge a dash, when ticked for some, or nothing.
/// The fill and the mark ease as the kit's do, when the app's own press turns it.
fn square(paint: Paint, on: bool, mixed: bool) -> El {
    let ticked = on && !mixed;
    let glyph = if mixed { &DASH } else { &TICK };
    let ink = if mixed { paint.words } else { paint.ground };
    let mark = icon(glyph, CHECK_ICON)
        .color(ink)
        .opacity(if on || mixed { 1.0 } else { 0.0 })
        .key("mark");
    let square = el()
        .size(CHECKBOX, CHECKBOX)
        .radius(KBD)
        .center()
        .motion(paint.kit.motion.control)
        .child(mark);
    if ticked {
        return square.fill(paint.words);
    }
    let fill = if paint.kit.dark {
        paint.input.alpha(paint.input.a * CHECK_DARK)
    } else {
        paint.ground
    };
    square.fill(fill).border(1.0, paint.input)
}

/// The box alone, for a row that is itself the checkbox (`CheckboxMark`): the row says what it is.
#[must_use]
pub fn mark(paint: Paint, on: bool) -> El {
    square(paint, on, false).a11y_hidden()
}

/// A checkbox with its words, built as `rune-kit`'s is.
pub struct Checkbox {
    on: bool,
    mixed: bool,
    disabled: bool,
    aria_disabled: bool,
    wrap: bool,
    words: Option<String>,
    hide_words: bool,
    acts: Acts,
}

impl Checkbox {
    #[must_use]
    pub fn new(on: bool) -> Self {
        Self {
            on,
            mixed: false,
            disabled: false,
            aria_disabled: false,
            wrap: false,
            words: None,
            hide_words: false,
            acts: Acts::default(),
        }
    }

    /// Ticked for some and not for others: a dash.
    #[must_use]
    pub fn mixed(self, mixed: bool) -> Self {
        Self { mixed, ..self }
    }

    /// Seen dimmed, and neither ticked nor reached by the keyboard.
    #[must_use]
    pub fn disabled(self, disabled: bool) -> Self {
        Self { disabled, ..self }
    }

    /// Seen dimmed and not ticked, but still reached by the keyboard.
    #[must_use]
    pub fn aria_disabled(self, aria_disabled: bool) -> Self {
        Self {
            aria_disabled,
            ..self
        }
    }

    /// The words beside the box, which are also its name.
    #[must_use]
    pub fn label(self, words: impl Into<String>) -> Self {
        Self {
            words: Some(words.into()),
            ..self
        }
    }

    /// The words are its name alone.
    #[must_use]
    pub fn hide_label(self) -> Self {
        Self {
            hide_words: true,
            ..self
        }
    }

    /// The words go on to further lines.
    #[must_use]
    pub fn wrap(self) -> Self {
        Self { wrap: true, ..self }
    }

    #[must_use]
    pub fn on_toggle<S: 'static>(mut self, toggle: impl Fn(&mut S) + 'static) -> Self {
        self.acts.press(toggle);
        self
    }

    #[must_use]
    pub fn on_toggle_tx<S: 'static>(mut self, toggle: impl Fn(&mut S, &mut Tx) + 'static) -> Self {
        self.acts.press_tx(toggle);
        self
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        let kit = paint.kit;
        let mut square = square(paint, self.on, self.mixed)
            .key("control")
            .focus_ring(RING, -RING, paint.ring());
        if self.disabled || self.aria_disabled {
            square = square.opacity(DIMMED);
        }
        let mut root = row().center_y().child(square.a11y_hidden());
        if self.wrap {
            root = root.shrink();
        }
        if let Some(words) = self.words.as_deref().filter(|_| !self.hide_words) {
            let font = kit.ty.text_small.lh(kit.text_size(LINE));
            let mut words = text(words).key("label").font(font).color(kit.c.std_text);
            if self.wrap {
                words = words.wrap();
            }
            let mut content = col().key("content").shrink().a11y_hidden().child(words);
            if self.wrap {
                content = content.min_w(0.0);
            }
            root = root.gap(GAP).child(content);
        }
        let mut check = headless::Checkbox::new(self.on, root)
            .indeterminate(self.mixed)
            .disabled(self.disabled)
            .aria_disabled(self.aria_disabled)
            .with_acts(self.acts);
        if let Some(words) = self.words {
            check = check.label(words);
        }
        check.build()
    }
}
