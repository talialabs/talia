use rune::{Color, Shadow};
use rune_kit::Kit;

use crate::values::{FLOAT, FLOAT_DARK};

/// The colours a part draws with. They are the app's, which a theme can change.
#[derive(Clone, Copy)]
pub struct Paint<'a> {
    pub kit: &'a Kit,
    /// The ground the part lies on, and that of what floats over it.
    pub ground: Color,
    pub raised: Color,
    pub words: Color,
    pub muted: Color,
    pub line: Color,
    pub hover: Color,
}

impl Paint<'_> {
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
