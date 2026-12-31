//! A badge (`components/ui/badge.tsx`): a count, a state or a kind, in one or two words beside what it
//! is about. It is not pressed; what is pressed is a button.
//!
//! What it says is read where it stands, as any words. Its colour says nothing alone: the words have
//! to name the state too. Who asks for one sets its key, and a `label` or `help` where the words are
//! short for more.

use rune::tok::TextStyle;
use rune::{Color, Direction, El, Icon, icon, row, text};

use crate::Paint;
use crate::values::{
    BADGE, BADGE_GAP, BADGE_GROUND, BADGE_GROUND_DARK, BADGE_HIGH, BADGE_LIFT, BADGE_LOW,
    BADGE_PAD, BADGE_PAD_TALL, BADGE_SIGN, BADGE_TALL, BADGE_TINT, BADGE_TINT_DARK, BADGE_WIDE,
    LABEL_INK, LABEL_INK_DARK, LABEL_TINT, LABEL_TINT_DARK, MEDIUM, SIGN_SMALL, TEXT_CAPTION,
    TEXT_META, TEXT_MICRO,
};

/// What a badge's colour says.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub enum Tone {
    /// Nothing: a count, a kind, "Draft". Muted words, a little
    /// stronger than elsewhere, on a little grey.
    #[default]
    Plain,
    /// The same with a line around it, where the ground is grey already or several stand in a row. The
    /// line is the app's flat one, as that of a button.
    Outline,
    /// A state: words of this colour, on a little of it. The app has a colour for what is done, waits,
    /// failed or is linked, which reads on both grounds.
    Of(Color),
    /// A label somebody made, with a colour of their own, which may be any: the words keep most of the
    /// usual colour, so that they can be read. One without a colour looks as `Plain`.
    Label(Option<Color>),
}

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub enum Size {
    /// 16 high, in a row of small words.
    Small,
    /// 18 high.
    #[default]
    Default,
    /// 22 high, beside a title.
    Large,
}

impl Size {
    /// How high it is, the room beside its words, and their size.
    const fn bounds(self) -> [f32; 3] {
        match self {
            Self::Small => [BADGE_LOW, BADGE_PAD, TEXT_MICRO],
            Self::Default => [BADGE_HIGH, BADGE_PAD, TEXT_CAPTION],
            Self::Large => [BADGE_TALL, BADGE_PAD_TALL, TEXT_META],
        }
    }
}

#[derive(Clone)]
pub struct Badge {
    words: String,
    tone: Tone,
    size: Size,
    icon: Option<&'static Icon>,
}

impl Badge {
    /// A count is its number as words: one digit stands in a square.
    pub fn new(words: impl Into<String>) -> Self {
        Self {
            words: words.into(),
            tone: Tone::default(),
            size: Size::default(),
            icon: None,
        }
    }

    #[must_use]
    pub fn tone(self, tone: Tone) -> Self {
        Self { tone, ..self }
    }

    #[must_use]
    pub fn size(self, size: Size) -> Self {
        Self { size, ..self }
    }

    /// Before the words, and only for the eye: the words say it too.
    #[must_use]
    pub fn icon(self, icon: &'static Icon) -> Self {
        Self {
            icon: Some(icon),
            ..self
        }
    }

    /// It keeps its width beside what gives way; only a label from outside, which may be long, is cut
    /// where there is no room for it. The pointer then shows its whole name.
    #[must_use]
    pub fn build(self, paint: Paint) -> El {
        let [high, pad, size] = self.size.bounds();
        let (ground, ink) = colors(paint, self.tone);
        let style = TextStyle::new(size, MEDIUM);
        let whole = matches!(self.tone, Tone::Label(_)).then(|| self.words.clone());
        let mut words = text(self.words).font(style).color(ink);
        let mut badge = row()
            .h(high)
            .min_w(high)
            .px(pad)
            .gap(BADGE_GAP)
            .radius(BADGE)
            .center();
        if let Some(whole) = whole {
            // A name from right to left is cut at its own end, wherever the row stands.
            words = words.dir(Direction::Auto).min_w(0.0).truncate();
            words = words.help_when_truncated(whole);
            // Nothing gives way by itself.
            badge = badge.max_w(BADGE_WIDE).shrink_by(1.0);
        }
        badge = match ground {
            Some(ground) => badge.fill(ground),
            None => badge.border(1.0, paint.line),
        };
        badge
            .children(
                self.icon
                    .map(|sign| icon(sign, SIGN_SMALL).color(ink).opacity(BADGE_SIGN)),
            )
            .child(words)
    }
}

/// The ground, or none where a line stands for it, and the colour of the words.
fn colors(paint: Paint, tone: Tone) -> (Option<Color>, Color) {
    let dark = paint.kit.dark;
    let share = |light, night| if dark { night } else { light };
    let muted = rune_kit::over(paint.words.alpha(BADGE_LIFT), paint.muted);
    match tone {
        Tone::Plain | Tone::Label(None) => {
            let ground = if dark {
                Color::WHITE.alpha(BADGE_GROUND_DARK)
            } else {
                Color::BLACK.alpha(BADGE_GROUND)
            };
            (Some(ground), muted)
        }
        Tone::Outline => (None, muted),
        Tone::Of(color) => (Some(color.alpha(share(BADGE_TINT, BADGE_TINT_DARK))), color),
        Tone::Label(Some(color)) => {
            let ink = color.alpha(share(LABEL_INK, LABEL_INK_DARK));
            (
                Some(color.alpha(share(LABEL_TINT, LABEL_TINT_DARK))),
                rune_kit::over(ink, paint.words),
            )
        }
    }
}
