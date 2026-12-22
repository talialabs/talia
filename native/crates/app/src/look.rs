//! Colours and type: those of the redesigned web app, as a [`Kit`] for the ready-made components and
//! a few more for what only this app has. The colours are the ones the web app comes out with on
//! the screen, measured in both themes (`native/looks` shows both).

use rune::tok::TextStyle;
use rune::{Color, Shadow, hex};
use rune_kit::{Kit, MarkdownStyle, PaletteSeed};

pub struct Look {
    pub kit: Kit,
    /// Behind everything: the sidebar and the tabs lie on it.
    pub window: Color,
    /// The conversation.
    pub panel: Color,
    /// What floats over the conversation: the message field, the details card, menus.
    pub raised: Color,
    pub raised_shadow: Shadow,
    /// The open thread's card in the sidebar.
    pub card: Color,
    /// A message of the user.
    pub bubble: Color,
    /// Output of a command.
    pub code: Color,
    /// The bar over a code block, and its edge and that of a table.
    pub code_head: Color,
    pub edge: Color,
    pub text: Color,
    /// Titles and names, a step brighter than running text.
    pub title: Color,
    pub muted: Color,
    /// Ages and other words that only say when.
    pub faint: Color,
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
        let panel = c("#f5f5f5", "#151515");
        let text = c("#252525", "#d4d4d4");
        let muted = c("#636363", "#8a8a8a");
        let line = c("#e2e2e2", "#2b2b2b");
        let code = c("#efefef", "#1e1e1e");
        let edge = c("#d4d4d4", "#303030");
        let link = c("#1b4ed8", "#7aa2ff");
        let mut kit = Kit::from_palette(PaletteSeed {
            bg: panel,
            fg: text,
            accent: c("#1b4ed8", "#5b8cff"),
        });
        kit.dark = dark;
        let markdown = MarkdownStyle::from_kit(&kit)
            .body_font(BODY.lh(24.0))
            .link(link);
        Self {
            kit,
            window: c("#e3e3e3", "#030303"),
            panel,
            raised: c("#fcfcfc", "#1e1e1e"),
            card: c("#f8f8f8", "#161616"),
            bubble: c("#fdfdfd", "#252525"),
            raised_shadow: Shadow {
                y: 1.0,
                blur: 3.0,
                color: Color::BLACK.alpha(if dark { 0.35 } else { 0.06 }),
                ..Shadow::default()
            },
            code,
            code_head: c("#efefef", "#171717"),
            edge,
            text,
            title: c("#18181b", "#f2f3f7"),
            muted,
            faint: c("#7f7f7f", "#666666"),
            line,
            hover: text.alpha(0.06),
            working: c("#0284c7", "#38bdf8"),
            waiting: c("#784b00", "#e6ac3d"),
            done: c("#006a0f", "#5ed56b"),
            failed: c("#ab0000", "#ff786c"),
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
