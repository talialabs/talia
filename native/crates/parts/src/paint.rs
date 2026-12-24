use rune::{Color, Shadow};
use rune_kit::Kit;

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
        let (y, blur, part) = if self.kit.dark {
            (12.0, 32.0, 0.7)
        } else {
            (8.0, 24.0, 0.24)
        };
        Shadow {
            y,
            blur,
            spread: -12.0,
            color: Color::BLACK.alpha(part),
            ..Shadow::default()
        }
    }
}
