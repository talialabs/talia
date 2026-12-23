//! Colours and type: those of the redesigned web app, as a [`Kit`] for the ready-made components and
//! a few more for what only this app has. The colours are the ones the web app comes out with on
//! the screen, measured in both themes (`native/looks` shows both).

use rune::tok::{Family, TextStyle};
use rune::{Color, Shadow, hex};
use rune_kit::syntax::{Syntax, SyntaxTheme};
use rune_kit::{Kit, Markdown, MarkdownStyle, PaletteSeed, TextAreaMetrics};
use talia_native_client::appearance::Typography;
use talia_native_client::preferences::Device;

use crate::forge_signs;

pub struct Look {
    /// What stands for the projects (`app/favicons.rs`).
    pub(crate) icons: crate::app::favicons::Icons,
    pub kit: Kit,
    /// Behind everything: the sidebar and the tabs lie on it.
    pub window: Color,
    /// The conversation.
    pub panel: Color,
    /// What floats over the conversation: the message field, the details card, menus.
    pub raised: Color,
    /// Under the message field, where what it runs with is chosen.
    pub strip: Color,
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
    /// Headings of the sidebar's shelves.
    pub section: Color,
    /// Claude's own colour, of its sign.
    pub claude: Color,
    pub working: Color,
    pub waiting: Color,
    pub done: Color,
    pub failed: Color,
    /// Added and removed lines, and their counts.
    pub added: Color,
    pub removed: Color,
    pub markdown: MarkdownStyle,
    /// The setting "Render math".
    pub math: bool,
    /// Links, and the chips of quotes in the message field.
    pub link: Color,
    /// What one point of the app is drawn as, by the interface's font size.
    pub scale: f32,
    /// Code, diffs and files.
    pub code_font: TextStyle,
    pub terminal_font: TextStyle,
    /// How wide the conversation and the message field grow.
    pub column: f32,
    /// [`Self::kit`] with the message field's font.
    pub field: Kit,
}

pub const BODY: TextStyle = TextStyle::new(14.0, 400.0);
pub const TITLE: TextStyle = TextStyle::new(14.0, 500.0);
pub const SMALL: TextStyle = TextStyle::new(13.0, 400.0);
pub const SMALL_MEDIUM: TextStyle = TextStyle::new(13.0, 500.0);
pub const TINY: TextStyle = TextStyle::new(12.0, 400.0);
pub const TINY_MEDIUM: TextStyle = TextStyle::new(12.0, 500.0);
/// Above and under a paragraph, a list, a code block or a table (`0.65rem`).
pub const PARAGRAPH: f32 = 10.4;
pub const HEADING: TextStyle = TextStyle::new(18.0, 600.0);
pub const BADGE: TextStyle = TextStyle::new(8.0, 700.0);

/// The space beside the conversation in a narrow window.
pub const COLUMN_PAD: f32 = 24.0;

/// The colours of the web app's code, which it gets from Pierre's themes, darkened in the light.
const SYNTAX: [(Syntax, &str, &str); 11] = [
    (Syntax::Keyword, "#b12251", "#ff678d"),
    (Syntax::String, "#116a2d", "#5ecc71"),
    (Syntax::Number, "#0b5267", "#68cdf2"),
    (Syntax::Comment, "#5e5e5e", "#737373"),
    (Syntax::Type, "#912ba7", "#d568ea"),
    (Syntax::Function, "#693acf", "#9d6afb"),
    (Syntax::Property, "#8f4e17", "#ffa359"),
    (Syntax::Variable, "#8f4e17", "#ffa359"),
    (Syntax::Parameter, "#4b4b4b", "#a3a3a3"),
    (Syntax::Punctuation, "#4b4b4b", "#636363"),
    (Syntax::Operator, "#006781", "#08c0ef"),
];

/// Gray, red, orange, amber, yellow, lime, green, emerald, teal, cyan, sky, blue, indigo, violet,
/// purple, fuchsia, pink, rose.
const PROJECT: [(&str, &str); 18] = [
    ("#4a5565", "#99a1af"),
    ("#e7000b", "#ff6467"),
    ("#f54900", "#ff8904"),
    ("#e17100", "#ffb900"),
    ("#d08700", "#fdc700"),
    ("#5ea500", "#9ae600"),
    ("#00a63e", "#05df72"),
    ("#009966", "#00d492"),
    ("#009689", "#00d5be"),
    ("#0092b8", "#00d3f2"),
    ("#0084d1", "#00bcff"),
    ("#155dfc", "#51a2ff"),
    ("#4f39f6", "#7c86ff"),
    ("#7f22fe", "#a684ff"),
    ("#9810fa", "#c27aff"),
    ("#c800de", "#ed6aff"),
    ("#e60076", "#fb64b6"),
    ("#ec003f", "#ff637e"),
];

/// The web app's contrast (`appearanceContrast.ts` and the `--contrast-*` of its sheet): under
/// 100 the colours fade into what is behind them, over it words go towards black or white and lines
/// towards the words.
struct Contrast {
    base: f32,
    boost: f32,
    rim: f32,
    target: Color,
    ground: Color,
    words_color: Color,
}

impl Contrast {
    fn new(contrast: u16, dark: bool, ground: Color, words_color: Color) -> Self {
        let over = f32::from(contrast.saturating_sub(100)) / 100.0;
        Self {
            base: f32::from(contrast.min(100)) / 100.0,
            boost: over,
            rim: over / 4.0,
            target: if dark { Color::WHITE } else { Color::BLACK },
            ground,
            words_color,
        }
    }

    fn as_it_is(&self) -> bool {
        self.base >= 1.0 && self.boost <= 0.0
    }

    /// Of words and icons, mixed in Oklab.
    fn words(&self, color: Color) -> Color {
        if self.as_it_is() {
            return color;
        }
        let mix = |a: Color, b: Color, t: f32| {
            let (a, b) = (a.to_oklab(), b.to_oklab());
            Color::from_oklab_mapped(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t))
        };
        mix(mix(self.ground, color, self.base), self.target, self.boost)
    }

    /// Of a line, mixed in sRGB.
    fn line(&self, color: Color) -> Color {
        if self.as_it_is() {
            return color;
        }
        let ground = self.ground;
        let one = |bg: f32, line: f32, words: f32| {
            (bg + (1.0 - self.rim) * self.base * (line - bg) + self.rim * (words - bg))
                .clamp(0.0, 1.0)
        };
        Color {
            r: one(ground.r, color.r, self.words_color.r),
            g: one(ground.g, color.g, self.words_color.g),
            b: one(ground.b, color.b, self.words_color.b),
            a: color.a,
        }
    }
}

/// The slots of sans and mono: what was chosen, then what the app has anyway.
fn use_families(typography: &Typography) {
    let (sans, mono) = crate::FAMILIES;
    let stack = |chosen: &[String], otherwise: &str| {
        let names = chosen.iter().map(String::as_str).chain([otherwise]);
        names.collect::<Vec<_>>().join(", ")
    };
    rune::text::choose_families(
        &stack(&typography.sans, sans),
        &stack(&typography.mono, mono),
    );
}

/// A font's family by name; `otherwise` when none is chosen.
fn named(chosen: &[String], otherwise: Family) -> Family {
    chosen
        .first()
        .and_then(|name| Family::try_intern(name))
        .unwrap_or(otherwise)
}

/// The code font of a terminal with fonts of its own and none chosen: the default, not that of
/// code.
fn default_mono() -> Family {
    if cfg!(target_os = "macos") {
        Family::SystemMono
    } else {
        Family::intern("Liberation Mono")
    }
}

/// A font of `size` on the line a font of `of` has `line` for, whole halves of a point.
fn lined(size: f32, of: f32, line: f32) -> TextStyle {
    TextStyle::new(size, 400.0).lh((size * line / of * 2.0).round() / 2.0)
}

/// How high a line of code is, for who has no [`Look`] at hand.
pub(crate) fn code_line(device: &Device) -> f32 {
    lined(Typography::of(device).code, 13.0, 18.0).line_height
}

fn color(text: &str) -> Color {
    // Only the literals below come here; a wrong one shows as black in every picture.
    hex(text).unwrap_or(Color::BLACK)
}

impl Look {
    /// The colours of code, for what is not Markdown.
    #[must_use]
    pub fn syntax_theme(&self) -> SyntaxTheme {
        let dark = self.kit.dark;
        SYNTAX.iter().fold(
            SyntaxTheme::from_kit(&self.kit),
            |theme, (kind, light, night)| {
                theme.with(*kind, color(if dark { night } else { light }))
            },
        )
    }

    /// The light and the dark look, as this device chose.
    #[must_use]
    pub fn both(device: &Device) -> [Self; 2] {
        let typography = Typography::of(device);
        use_families(&typography);
        [false, true].map(|dark| {
            let mut look = Self::styled(dark, &typography);
            // Tailwind's blue and orange, as the web app's "Blue & orange" of the diff colours.
            if device.value("diffColorScheme") == "blue-orange" {
                let c = |light: &str, night: &str| color(if dark { night } else { light });
                look.added = c("#155dfc", "#51a2ff");
                look.removed = c("#f54900", "#ff8904");
                look.kit.roles.added = Some(look.added);
                look.kit.roles.removed = Some(look.removed);
            }
            look.math = device.value("mathRenderingEnabled") == true;
            look
        })
    }

    /// What every Markdown of the app gets for its `words`: a source-control host's mark before a
    /// link to it, and math typeset or left as words, as the setting "Render math" says (Rune
    /// typesets on its own otherwise).
    #[must_use]
    pub fn typeset(&self, mut markdown: Markdown, words: &str) -> Markdown {
        if words.contains("://") {
            let (dark, link) = (self.kit.dark, self.link);
            let icons = self.icons.clone();
            let arrived = icons.sites_arrived();
            markdown = markdown
                // A source-control host has its mark; another public site its own icon.
                .link_favicon(move |url| {
                    forge_signs::sign(url, dark, link).or_else(|| icons.site(url))
                })
                .link_favicon_key((dark, arrived));
        }
        // A renderer of its own keeps Rune from remembering a document, so only where it matters.
        if !["$", "\\(", "\\[", "latex", "math"]
            .iter()
            .any(|sign| words.contains(sign))
        {
            return markdown;
        }
        if self.math {
            // The web app shows a ```latex block as its source.
            markdown
                .math_allow_suffix(true)
                .fence_renderer("latex", |_, _| None)
        } else {
            markdown
                .math_renderer(|_, _| None)
                .inline_math_renderer(|_, _| None)
        }
    }

    /// With what the app knows of the projects' icons.
    pub(crate) fn with_icons(mut self, icons: &crate::app::favicons::Icons) -> Self {
        self.icons = icons.clone();
        self
    }

    /// As it is when this device chose nothing.
    #[must_use]
    pub fn new(dark: bool) -> Self {
        Self::styled(dark, &Typography::default())
    }

    fn styled(dark: bool, typography: &Typography) -> Self {
        let c = |light: &str, night: &str| color(if dark { night } else { light });
        let panel = c("#f5f5f5", "#151515");
        let words = c("#252525", "#d4d4d4");
        let contrast = Contrast::new(typography.contrast, dark, panel, words);
        let text = contrast.words(words);
        let muted = contrast.words(c("#636363", "#8a8a8a"));
        let line = contrast.line(c("#e2e2e2", "#2b2b2b"));
        let code = c("#efefef", "#1e1e1e");
        let edge = contrast.line(c("#d4d4d4", "#303030"));
        let code_font = lined(typography.code, 13.0, 18.0).mono();
        let terminal_font = {
            let mut font = lined(typography.terminal, 13.0, 17.0)
                .mono()
                .features("'liga' 0, 'calt' 0");
            if let Some(chosen) = &typography.terminal_family {
                let otherwise = if typography.mono.is_empty() {
                    Family::Mono
                } else {
                    default_mono()
                };
                font.family = named(chosen, otherwise);
            }
            font
        };
        let link = c("#1b4ed8", "#7aa2ff");
        let mut kit = Kit::from_palette(PaletteSeed {
            bg: panel,
            fg: text,
            accent: c("#1b4ed8", "#5b8cff"),
        });
        kit.dark = dark;
        let code_head = c("#efefef", "#171717");
        let markdown = MarkdownStyle::from_kit(&kit)
            .body_font(BODY.lh(22.75))
            .link(link)
            // Underlined only under the pointer, as in the web app.
            .link_underline(link.alpha(0.0))
            // A globe before a link to a web page, GitHub's mark for github.com.
            .link_icons(14.0, 3.0)
            // Text in a list starts 20 in, as in the web app.
            .list(20.0, 4.0)
            // The bar and the outline are drawn around it, in `rows.rs`.
            .code_block(panel, edge.alpha(0.0))
            .code_block_radius(0.0)
            .code_block_padding(14.0, 12.5)
            .code_block_font(code_font)
            .code_margin(PARAGRAPH, PARAGRAPH)
            .paragraph_margin(PARAGRAPH, PARAGRAPH)
            .list_margin(PARAGRAPH, PARAGRAPH)
            .inline_code_bg(c("#0000000a", "#ffffff10"))
            .inline_code_pad(6.0)
            .table_full_width(true)
            .table_radius(10.0)
            .table_outline(Some(edge))
            .table_header_fill(code_head)
            .table_header_weight(500.0)
            .table_rules(c("#dbdbdb", "#2b2b2b"))
            .table_column_rules(Some(c("#eaeaea", "#212121")))
            .table_cell_padding(12.0, 6.5)
            .table_margin(PARAGRAPH, PARAGRAPH);
        let markdown = SYNTAX.iter().fold(markdown, |style, (kind, light, night)| {
            style.syntax(*kind, c(light, night))
        });
        let mut field = kit.clone();
        let mut written = lined(typography.prompt, 13.0, 13.0 * 1.35);
        written.family = named(&typography.prompt_family, Family::Sans);
        field.metrics.text_area = Some(TextAreaMetrics {
            style: written,
            padding: TextAreaMetrics::kit(&kit).padding,
        });
        Self {
            icons: crate::app::favicons::Icons::default(),
            scale: typography.scale,
            code_font,
            terminal_font,
            column: typography.width.points().unwrap_or(100_000.0),
            field,
            kit,
            window: c("#e3e3e3", "#030303"),
            panel,
            raised: c("#fcfcfc", "#1e1e1e"),
            strip: c("#fafafa", "#191919"),
            card: c("#f8f8f8", "#161616"),
            bubble: c("#fdfdfd", "#252525"),
            raised_shadow: Shadow {
                y: 1.0,
                blur: 3.0,
                color: Color::BLACK.alpha(if dark { 0.35 } else { 0.06 }),
                ..Shadow::default()
            },
            code,
            code_head,
            edge,
            text,
            title: contrast.words(c("#18181b", "#f2f3f7")),
            muted,
            faint: contrast.words(c("#7f7f7f", "#666666")),
            line,
            hover: text.alpha(0.06),
            section: contrast.words(c("#71717a", "#a3a3a3")),
            claude: color("#d97757"),
            working: c("#002dcc", "#97b2ff"),
            waiting: c("#784b00", "#e6ac3d"),
            done: c("#006a0f", "#5ed56b"),
            failed: c("#ab0000", "#ff786c"),
            added: c("#006a0f", "#5ed56b"),
            removed: c("#ab0000", "#ff786c"),
            math: false,
            markdown,
            link,
        }
    }

    /// One of the web app's eighteen project colours: Tailwind's 600 in the light, its 400 in the
    /// dark.
    #[must_use]
    pub fn project(&self, index: usize) -> Color {
        let (light, dark) = PROJECT[index % PROJECT.len()];
        color(if self.kit.dark { dark } else { light })
    }
}
