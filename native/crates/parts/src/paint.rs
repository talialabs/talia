use rune::{Color, Shadow};
use rune_kit::Kit;

use crate::values::{
    FILL_ACTIVE, FILL_ACTIVE_DARK, FILL_HOVER, FILL_HOVER_DARK, FLOAT, FLOAT_DARK, FOCUS_INK,
};

/// The colours a part draws with. They are the app's, which a theme can change.
#[derive(Clone, Copy)]
pub struct Paint<'a> {
    pub kit: &'a Kit,
    /// The ground the part lies on, and that of what floats over it.
    pub ground: Color,
    pub raised: Color,
    pub words: Color,
    pub muted: Color,
    /// What divides, and the edge of what floats.
    pub line: Color,
    /// The edge of what is pressed or written in: a field, a button with an outline, a card that is
    /// not chosen. It is `line`, unless a theme's line can hardly be seen.
    pub edge: Color,
    pub hover: Color,
    /// The track of a switch that is off, and the edge of a box (`--input`).
    pub input: Color,
    /// The ground of a button that destroys (`--destructive`).
    pub red: Color,
    /// The setting "Style" dresses the kit's ready-made buttons: they keep that look.
    pub styled: bool,
}

impl Paint<'_> {
    /// The ring around what the keyboard is at (`--focus-ring`), as it looks on the ground. It has no
    /// see-through left: inside a box or a track filled with the words' colour it must still be seen.
    #[must_use]
    pub fn ring(&self) -> Color {
        rune_kit::over(self.words.alpha(FOCUS_INK), self.ground)
    }

    /// The grounds of what is pointed at or chosen (`--fill-hover`), and of what is held down, or is
    /// both (`--fill-active`).
    #[must_use]
    pub fn grounds(&self) -> [Color; 2] {
        let shares = if self.kit.dark {
            [FILL_HOVER_DARK, FILL_ACTIVE_DARK]
        } else {
            [FILL_HOVER, FILL_ACTIVE]
        };
        shares.map(|share| self.words.alpha(share))
    }

    /// Under everything that floats (`--float-shadow`).
    #[must_use]
    pub fn float(&self) -> Shadow {
        let [y, blur, spread, ink] = if self.kit.dark { FLOAT_DARK } else { FLOAT };
        Shadow {
            y,
            blur,
            spread,
            color: Color::BLACK.alpha(ink),
            ..Shadow::default()
        }
    }
}

/// A [`Paint`] for what is made after the page was, as the rows in sight of a long list.
pub struct Kept {
    kit: Kit,
    /// In the order of the fields.
    colors: [Color; 9],
    styled: bool,
}

impl Kept {
    #[must_use]
    pub fn of(paint: Paint) -> Self {
        Self {
            kit: paint.kit.clone(),
            colors: [
                paint.ground,
                paint.raised,
                paint.words,
                paint.muted,
                paint.line,
                paint.edge,
                paint.hover,
                paint.input,
                paint.red,
            ],
            styled: paint.styled,
        }
    }

    #[must_use]
    pub fn paint(&self) -> Paint<'_> {
        let [ground, raised, words, muted, line, edge, hover, input, red] = self.colors;
        Paint {
            kit: &self.kit,
            ground,
            raised,
            words,
            muted,
            line,
            edge,
            hover,
            input,
            red,
            styled: self.styled,
        }
    }
}
