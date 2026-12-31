//! Words alone that are pressed, without room or a ground around them (`InlineButton` in
//! `components/ui/button.tsx`): under the pointer they get a line, at once and without a movement.
//! They stand in a line of other words and are as large as those, so who asks for one gives the
//! [`font`](Link::font). For words with room around them there is [`crate::button::Button`].
//!
//! Who asks for one sets its key and what a press does, and whatever guards the place has against
//! a wrong press.

use rune::text::measure_line_metrics;
use rune::tok::TextStyle;
use rune::{Anim, Color, El, Icon, el, icon, row, text};

use crate::Paint;
use crate::values;

/// How thick the line under the words is: the web app says no number, and a browser draws one point.
const LINE: f32 = 1.0;

/// What the words are for.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Tone {
    /// As the words around them.
    #[default]
    Default,
    /// Muted until the pointer is there.
    Muted,
    /// They destroy something: red.
    Destructive,
    /// They open a list to choose from, and say what is chosen.
    Picker,
}

/// Words that are pressed, without what a press does. Where there is no room they are cut short.
#[derive(Clone)]
pub struct Link {
    words: String,
    name: Option<String>,
    tone: Tone,
    font: Option<TextStyle>,
    before: Option<&'static Icon>,
    after: Option<&'static Icon>,
    drawn: Option<f32>,
    inked: Option<Color>,
    written: Option<Color>,
    help: Option<String>,
    disabled: bool,
    unavailable: bool,
}

impl Link {
    #[must_use]
    pub fn new(words: impl Into<String>) -> Self {
        Self {
            words: words.into(),
            name: None,
            tone: Tone::default(),
            font: None,
            before: None,
            after: None,
            drawn: None,
            inked: None,
            written: None,
            help: None,
            disabled: false,
            unavailable: false,
        }
    }

    /// What the screen is read aloud with, where the words alone say too little.
    #[must_use]
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    #[must_use]
    pub fn tone(self, tone: Tone) -> Self {
        Self { tone, ..self }
    }

    /// That of the words around it. Without one it is 13 points and medium.
    #[must_use]
    pub fn font(self, font: TextStyle) -> Self {
        Self {
            font: Some(font),
            ..self
        }
    }

    /// Before the words.
    #[must_use]
    pub fn icon(self, glyph: &'static Icon) -> Self {
        Self {
            before: Some(glyph),
            ..self
        }
    }

    /// Behind the words, as the arrow of one that opens a list.
    #[must_use]
    pub fn trailing(self, glyph: &'static Icon) -> Self {
        Self {
            after: Some(glyph),
            ..self
        }
    }

    /// How large its icons are. Without it they are as large as the words.
    #[must_use]
    pub fn icon_size(self, size: f32) -> Self {
        Self {
            drawn: Some(size),
            ..self
        }
    }

    /// The colour of its icons, where that says something. It stays so under the pointer.
    #[must_use]
    pub fn icon_color(self, color: Color) -> Self {
        Self {
            inked: Some(color),
            ..self
        }
    }

    /// The colour of its words, where that says something, as the state of a pull request. It stays
    /// so under the pointer.
    #[must_use]
    pub fn ink(self, color: Color) -> Self {
        Self {
            written: Some(color),
            ..self
        }
    }

    /// The words of its tooltip, which are read aloud after the name, unless they are the name.
    #[must_use]
    pub fn help(mut self, words: impl Into<String>) -> Self {
        self.help = Some(words.into());
        self
    }

    /// Seen dimmed, and neither pressed nor reached by the keyboard.
    #[must_use]
    pub fn disabled(self, disabled: bool) -> Self {
        Self { disabled, ..self }
    }

    /// Seen dimmed and without a line, but the keyboard stays on it: for what is under way.
    #[must_use]
    pub fn unavailable(self, unavailable: bool) -> Self {
        Self {
            unavailable,
            ..self
        }
    }

    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        let off = self.disabled || self.unavailable;
        let (rest, lit) = match self.tone {
            Tone::Default | Tone::Picker => (paint.words, None),
            Tone::Muted => (paint.muted, Some(paint.words)),
            Tone::Destructive => (paint.red.alpha(values::LINK_RED), Some(paint.red)),
        };
        let lit = lit.filter(|_| !off);
        let (gap, under) = if self.tone == Tone::Picker {
            (values::LINK_PICKER_GAP, values::LINK_PICKER_UNDER)
        } else {
            (values::LINK_GAP, values::LINK_UNDER)
        };
        let font = self.font.unwrap_or(TextStyle {
            size: paint.kit.text_size(values::BUTTON_DEFAULT.words),
            line_height: 0.0,
            ..paint.kit.ty.ui_medium
        });
        let inked = |part: El| {
            let part = part.color(rest);
            match lit {
                Some(color) => at_once(part.group_color(color)),
                None => part,
            }
        };
        let sign = |glyph| {
            let sign = icon(glyph, self.drawn.unwrap_or(font.size));
            match self.inked {
                Some(color) => sign.color(color),
                None => inked(sign),
            }
        };
        let words = text(self.words.as_str()).font(font).truncate().min_w(0.0);
        let words = match self.written {
            Some(color) => words.color(color),
            None => inked(words),
        };
        let line = (!off).then(|| {
            // Every letter stands on the same, and one of them is measured once for all.
            let foot = measure_line_metrics("x", font, None);
            let foot = foot.first().map_or(font.size, |line| line.baseline);
            let edge = Some(0.0);
            let line = el()
                .pin(edge, Some((foot + under).round()), edge, None)
                .h(LINE)
                .fill(self.written.or(lit).unwrap_or(rest))
                .group_opacity(0.0, 1.0);
            // Not `inert`: Rune does not light such a one where it has a movement of its own.
            at_once(line)
        });
        let name = self.name.unwrap_or_else(|| self.words.clone());
        let link = row()
            .role("button")
            .focusable(!self.disabled)
            .min_w(0.0)
            .max_w_full()
            .gap(gap)
            .items_center()
            // Beside its box and not in it: it has no room for a ring.
            .focus_ring(values::RING, 0.0, paint.ring())
            .children(self.before.map(sign))
            .child(
                row()
                    .min_w(0.0)
                    .shrink()
                    .a11y_hidden()
                    .child(words)
                    .children(line),
            )
            .children(self.after.map(sign));
        let link = match self.help {
            // What is shown is read aloud too, but not twice.
            Some(help) if help == name => link.help(help).description(""),
            Some(help) => link.help(help),
            None => link,
        }
        .label(name);
        if self.disabled {
            link.disabled(true).opacity(values::DIMMED)
        } else if self.unavailable {
            link.aria_disabled(true).opacity(values::DIMMED)
        } else {
            link.hover_group_pointer()
        }
    }
}

/// Without a movement: the web app's has none.
fn at_once(part: El) -> El {
    part.group_motion(Anim::INSTANT, Anim::INSTANT)
}
