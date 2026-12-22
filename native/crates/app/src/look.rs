//! Colours and type: those of the redesigned web app, as a [`Kit`] for the ready-made components and
//! a few more for what only this app has.

use rune::tok::TextStyle;
use rune::{Color, Shadow, hex};
use rune_kit::{Kit, MarkdownStyle, PaletteSeed};

pub struct Look {
    pub kit: Kit,
    /// Behind everything: the sidebar and the tabs lie on it.
    pub window: Color,
    /// The conversation.
    pub panel: Color,
    /// What lies on either: messages of the user, the open thread's card, the message field.
    pub raised: Color,
    pub raised_shadow: Shadow,
    /// Code and output.
    pub code: Color,
    pub text: Color,
    pub muted: Color,
    pub line: Color,
    pub hover: Color,
    pub working: Color,
    pub waiting: Color,
    pub done: Color,
    pub failed: Color,
    pub markdown: MarkdownStyle,
}

pub const BODY: TextStyle = TextStyle::new(14.0, 400.0);
pub const TITLE: TextStyle = TextStyle::new(14.0, 500.0);
pub const SMALL: TextStyle = TextStyle::new(13.0, 400.0);
pub const SMALL_MEDIUM: TextStyle = TextStyle::new(13.0, 500.0);
pub const TINY: TextStyle = TextStyle::new(12.0, 400.0);
pub const TINY_MEDIUM: TextStyle = TextStyle::new(12.0, 500.0);
pub const HEADING: TextStyle = TextStyle::new(18.0, 600.0);
pub const BADGE: TextStyle = TextStyle::new(8.0, 700.0);

/// The conversation's width, and the space beside it in a narrow window.
pub const COLUMN: f32 = 720.0;
pub const COLUMN_PAD: f32 = 24.0;

fn color(text: &str) -> Color {
    // Only the literals below come here; a wrong one shows as black in every picture.
    hex(text).unwrap_or(Color::BLACK)
}

impl Look {
    #[must_use]
    pub fn new(dark: bool) -> Self {
        let c = |light: &str, night: &str| color(if dark { night } else { light });
        let panel = c("#f5f5f5", "#161616");
        let text = c("#1c1c1e", "#ececec");
        let muted = c("#6b6b70", "#9a9a9e");
        let line = c("#e0e0e2", "#2a2a2c");
        let code = c("#ececed", "#1f1f20");
        let mut kit = Kit::from_palette(PaletteSeed {
            bg: panel,
            fg: text,
            accent: c("#1b4ed8", "#5b8cff"),
        });
        kit.dark = dark;
        let markdown = MarkdownStyle::from_kit(&kit)
            .body_font(BODY.lh(24.0))
            .link(c("#1b4ed8", "#7aa2ff"));
        Self {
            kit,
            window: c("#e2e2e2", "#0a0a0a"),
            panel,
            raised: c("#fdfdfd", "#222224"),
            raised_shadow: Shadow {
                y: 1.0,
                blur: 3.0,
                color: Color::BLACK.alpha(if dark { 0.35 } else { 0.06 }),
                ..Shadow::default()
            },
            code,
            text,
            muted,
            line,
            hover: text.alpha(0.06),
            working: c("#0284c7", "#38bdf8"),
            waiting: c("#b45309", "#fbbf24"),
            done: c("#047857", "#34d399"),
            failed: c("#c10007", "#ff6467"),
            markdown,
        }
    }

    /// The colours of a project's badge: always the same for the same name.
    #[must_use]
    pub fn badge(&self, name: &str) -> (Color, Color) {
        let hue = name.bytes().fold(7_u32, |hash, byte| {
            hash.wrapping_mul(31).wrapping_add(u32::from(byte))
        }) % 360;
        #[expect(clippy::cast_precision_loss, reason = "below 360")]
        let hue = hue as f32;
        if self.kit.dark {
            (rune::oklch(0.32, 0.09, hue), rune::oklch(0.82, 0.13, hue))
        } else {
            (rune::oklch(0.88, 0.07, hue), rune::oklch(0.5, 0.2, hue))
        }
    }
}
