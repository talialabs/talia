//! Colours and type: those of the redesigned web app, as a [`Kit`] for the ready-made components and
//! a few more for what only this app has. The colours are the ones the web app comes out with on
//! the screen, measured in both themes (`native/looks` shows both).

use std::sync::Arc;

use rune::tok::{Family, TextStyle};
use rune::{Color, El, Shadow, hex};
use rune_kit::syntax::SyntaxTheme;
use rune_kit::{Kit, Markdown, MarkdownStyle, PaletteSeed, Spinner, TextAreaMetrics};
use talia_native_client::appearance::{self, Style, Typography};
use talia_native_client::preferences::Device;
use talia_native_client::themes::{self, Colors, Mode, color as theme_color};
use talia_native_parts::steps::{self, Inks, Step};
use talia_native_parts::{Paint, values};

use crate::app::theme_previews;
use crate::forge_signs;
use crate::page_look;
use crate::surface_style::{self, Finishes, Ground};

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
    /// The track of a switch that is off, and the edge of a checkbox.
    pub input: Color,
    /// The ground of a button that destroys (`--destructive`).
    pub(crate) red: Color,
    pub text: Color,
    /// Titles and names, a step brighter than running text.
    pub title: Color,
    pub muted: Color,
    /// Ages and other words that only say when.
    pub faint: Color,
    pub line: Color,
    /// [`Self::line`] around what is pressed or written in and is not chosen, which a theme that is
    /// not the app's own cannot make too faint to be seen (`themes::EDGE`).
    pub(crate) control: Color,
    /// The line of the sidebar's edge (`--sidebar-border`).
    pub(crate) sidebar_line: Color,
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
    /// What is changed, and the line of a file that a link points to (`--diff-modified`).
    pub modified: Color,
    pub removed: Color,
    pub markdown: MarkdownStyle,
    /// The colours of code that is not Markdown (`code_colours.rs`).
    pub(crate) code_theme: SyntaxTheme,
    /// The setting "Render math".
    pub math: bool,
    /// Another number after every change of the colours, for what is kept of a drawing
    /// ([`Self::versioned`]).
    pub(crate) stamp: u64,
    /// The user is in another app, as the last frame was told: signs that something runs hold still.
    /// They also do in a row that is out of sight, while that is drawn (`sight.rs`).
    pub(crate) away: std::cell::Cell<bool>,
    /// "Reduce motion" is on, as the last frame was told. Signs of work go on nevertheless.
    pub(crate) still: std::cell::Cell<bool>,
    /// A sign that moves was drawn with this look, at rest or not.
    pub(crate) signs: std::cell::Cell<bool>,
    /// Links, and the chips of quotes in the message field.
    pub link: Color,
    /// What one point of the app is drawn as, by the interface's font size.
    pub scale: f32,
    /// Code, diffs and files.
    pub code_font: TextStyle,
    pub terminal_font: TextStyle,
    /// A terminal's own ground, words, cursor and selection, which a theme can name.
    pub terminal_back: Color,
    pub terminal_text: Color,
    pub terminal_cursor: Color,
    pub terminal_selection: Color,
    /// How wide the conversation and the message field grow.
    pub column: f32,
    /// [`Self::kit`] with the message field's font.
    pub field: Kit,
    /// [`Self::kit`] as it is before the setting "Style", for the samples of the others.
    plain: Kit,
    /// The colours and fonts of the pages agents show, as CSS declarations.
    pub(crate) page: Arc<str>,
    /// What the styles are made from, and what the one that is worn comes to.
    ground: Ground,
    pub(crate) finishes: Option<Finishes>,
}

/// The sizes and weights are the web app's, by what the words are for (`values.rs`, and
/// `docs/design/design-system.md` for which one to take when).
pub const BODY: TextStyle = TextStyle::new(values::TEXT_BODY, values::NORMAL);
pub const TITLE: TextStyle = TextStyle::new(values::TEXT_LABEL, values::MEDIUM);
pub const SMALL: TextStyle = TextStyle::new(values::TEXT_CONTROL, values::NORMAL);
pub const SMALL_MEDIUM: TextStyle = TextStyle::new(values::TEXT_CONTROL, values::MEDIUM);
pub const TINY: TextStyle = TextStyle::new(values::TEXT_META, values::NORMAL);
pub const TINY_MEDIUM: TextStyle = TextStyle::new(values::TEXT_META, values::MEDIUM);
/// A line of the agent's work in the conversation (`text-xs leading-relaxed`).
pub const WORK: TextStyle = TINY.lh(19.5);
pub const WORK_MEDIUM: TextStyle = TINY_MEDIUM.lh(19.5);
/// Above and under a paragraph, a list, a code block or a table (`0.65rem`).
pub const PARAGRAPH: f32 = 10.4;
pub const HEADING: TextStyle = TextStyle::new(values::TEXT_HEADING, values::STRONG);
pub const BADGE: TextStyle = TextStyle::new(values::TEXT_LETTER, values::BOLD);
/// The letters on an account's tab: the web app keeps them at 9 px or more.
pub const ACCOUNT: TextStyle = TextStyle::new(9.0, values::BOLD);

/// The space beside the conversation in a narrow window.
pub const COLUMN_PAD: f32 = 24.0;

/// The same beside a conversation and its message field in a pane this wide (`.chat-composer-lane`):
/// where the pane has room for it, enough for the marks of the user's messages (`TimelineMinimap`).
#[must_use]
pub fn lane_pad(wide: f32) -> f32 {
    if wide < 360.0 {
        COLUMN_PAD
    } else {
        2.0 * COLUMN_PAD
    }
}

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
        // `Color` is in linear light; the web app mixes the numbers as they are written.
        let one = |bg: f32, line: f32, words: f32| {
            let (bg, line, words) = (encoded(bg), encoded(line), encoded(words));
            let mixed = bg + (1.0 - self.rim) * self.base * (line - bg) + self.rim * (words - bg);
            decoded(mixed.clamp(0.0, 1.0))
        };
        Color {
            r: one(ground.r, color.r, self.words_color.r),
            g: one(ground.g, color.g, self.words_color.g),
            b: one(ground.b, color.b, self.words_color.b),
            a: color.a,
        }
    }
}

/// A channel of linear light as sRGB writes it, and back.
fn encoded(light: f32) -> f32 {
    if light <= 0.003_130_8 {
        light * 12.92
    } else {
        1.055 * light.powf(1.0 / 2.4) - 0.055
    }
}

fn decoded(written: f32) -> f32 {
    if written <= 0.040_45 {
        written / 12.92
    } else {
        ((written + 0.055) / 1.055).powf(2.4)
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

/// A theme's colour as the screen shows it.
#[must_use]
pub fn painted(colors: &Colors, role: &str) -> Color {
    drawn(colors.get(role))
}

/// The same of one colour as it is written.
fn drawn(text: &str) -> Color {
    let held = theme_color::parse(text);
    let shares = held.map_or([0.0, 0.0, 0.0, 1.0], theme_color::painted);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "0 to 255 by the clamp"
    )]
    let [r, g, b, a] = shares.map(|share| (share.clamp(0.0, 1.0) * 255.0).round() as u8);
    // A theme says sRGB, of which the browser draws eight bits; a `Color` is in linear light.
    Color::srgba_u8(r, g, b, a)
}

/// `share` of `color` and the rest of `other`, in Oklab, as `color-mix` does.
pub(crate) fn mixed(other: Color, color: Color, share: f32) -> Color {
    let (a, b) = (other.to_oklab(), color.to_oklab());
    Color::from_oklab_mapped(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * share))
}

/// The parts of the ready-made components that a theme names.
fn dress(kit: &mut Kit, colors: &Colors, contrast: &Contrast, [control, input]: [Color; 2]) {
    let of = |role: &str| painted(colors, role);
    let words = |role: &str| contrast.words(of(role));
    let lines = |role: &str| contrast.line(of(role));
    kit.c.text_muted = words("mutedForeground");
    kit.c.icon_muted = words("iconMuted");
    kit.c.text_faint = words("placeholder");
    kit.c.text_accent = words("accent");
    kit.c.icon_accent = of("accent");
    // The ring of its fields and buttons.
    kit.c.border_base = control;
    kit.c.border_muted = lines("border");
    kit.c.border_strong = input;
    kit.c.border_focus = of("focus");
    kit.c.layer_01 = of("surface");
    kit.c.layer_02 = of("surfaceRaised");
    kit.c.layer_03 = of("surfaceOverlay");
    kit.c.surface_base = of("surfaceOverlay");
    kit.c.surface_weak = of("surface");
    kit.c.surface_raised = of("surfaceRaised");
    kit.c.surface_raised_base = of("surfaceRaised");
    kit.c.submit_fg = of("messageActionForeground");
    kit.c.submit_icon = of("messageActionForeground");
    kit.c.danger.fg = words("errorForeground");
    kit.c.warning.fg = words("warningForeground");
}

fn color(text: &str) -> Color {
    // Only the literals below come here; a wrong one shows as black in every picture.
    hex(text).unwrap_or(Color::BLACK)
}

impl Look {
    /// What the shared parts draw with.
    #[must_use]
    pub fn paint(&self) -> Paint<'_> {
        Paint {
            kit: &self.kit,
            ground: self.panel,
            raised: self.raised,
            words: self.text,
            muted: self.muted,
            line: self.line,
            edge: self.control,
            hover: self.hover,
            input: self.input,
            red: self.red,
            styled: self.finishes.is_some(),
        }
    }

    /// The steps of a window that has several, of which `now` is the present one.
    pub(crate) fn steps(&self, key: &str, now: usize, all: impl IntoIterator<Item = Step>) -> El {
        let inks = Inks {
            done: self.done,
            now: self.working,
        };
        steps::steps(self.paint(), inks, key, now, all)
    }

    /// The sign that something is under way. Rune's own takes 30 steps a second.
    pub(crate) fn spinner(&self, size: f32, color: Color) -> El {
        let spinner = Spinner::new().size(size).color(color).fps(10.0);
        spinner.build(&self.kit)
    }

    /// The same, which holds still while the user is in another app. Not for a row that is kept from
    /// one drawing to the next: it would stay as it was then.
    pub(crate) fn resting_spinner(&self, size: f32, color: Color) -> El {
        if self.away.get() {
            // Another element, as one that only loses its movement goes on asking Rune for frames.
            rune::icon(&crate::icons::SPINNER_RESTS, size)
                .color(color)
                .key("rests")
        } else {
            self.spinner(size, color).key("turns")
        }
    }

    /// `version` of something drawn with this look, as another one after every change of the
    /// colours. A `memo` and a long list keep what they built while their version stays, so
    /// without this they would go on showing the old colours.
    #[must_use]
    pub(crate) fn versioned(&self, version: u64) -> u64 {
        // The light and the dark look count apart: the system changes between them on its own.
        let worn = self.stamp.wrapping_mul(2) + u64::from(self.kit.dark);
        version.wrapping_add(worn.wrapping_mul(0x9E37_79B9_7F4A_7C15))
    }

    /// The colours of code, for what is not Markdown.
    #[must_use]
    pub fn syntax_theme(&self) -> SyntaxTheme {
        self.code_theme
    }

    /// The look of the window and the sidebar under "Black chrome": the app's own dark one,
    /// whatever theme is chosen (`:root.black-chrome [data-chrome-scope]` of the web app's sheet).
    #[must_use]
    pub fn chrome(device: &Device) -> Self {
        let [_, dark] = Self::wearing(device, [(true, None, None), (true, None, None)]);
        dark
    }

    /// The light and the dark look, as this device chose.
    #[must_use]
    pub fn both(device: &Device) -> [Self; 2] {
        let worn = Mode::BOTH.map(|mode| {
            let theme = themes::chosen(device, mode)?;
            Some((theme.colors(mode)?.clone(), theme.syntax.clone()))
        });
        let [light, night] = worn.each_ref().map(|worn| {
            let colors = worn.as_ref().map(|worn| &worn.0);
            (colors, worn.as_ref().and_then(|worn| worn.1.as_ref()))
        });
        Self::wearing(
            device,
            [(false, light.0, light.1), (true, night.0, night.1)],
        )
    }

    /// The looks while a theme is edited: its colours for the light and the dark screen, or those
    /// of `only` for both.
    #[must_use]
    pub fn preview(
        device: &Device,
        colors: &[Colors; 2],
        only: Option<Mode>,
        syntax: Option<&serde_json::Value>,
    ) -> [Self; 2] {
        let of = |mode: Mode| {
            let mode = only.unwrap_or(mode);
            let dark = mode == Mode::Dark;
            (dark, Some(&colors[usize::from(dark)]), syntax)
        };
        Self::wearing(device, Mode::BOTH.map(of))
    }

    fn wearing(
        device: &Device,
        both: [(bool, Option<&Colors>, Option<&serde_json::Value>); 2],
    ) -> [Self; 2] {
        let typography = Typography::of(device);
        use_families(&typography);
        both.map(|(dark, colors, syntax)| {
            let mut look = Self::styled(dark, &typography, colors);
            // Tailwind's blue and orange, as the web app's "Blue & orange" of the diff colours.
            if device.value("diffColorScheme") == "blue-orange" {
                let c = |light: &str, night: &str| color(if dark { night } else { light });
                look.added = c("#155dfc", "#51a2ff");
                look.removed = c("#f54900", "#ff8904");
                look.kit.roles.added = Some(look.added);
                look.kit.roles.removed = Some(look.removed);
            }
            look.math = device.value("mathRenderingEnabled") == true;
            crate::code_colours::wear(&mut look, syntax);
            let mode = if dark { Mode::Dark } else { Mode::Light };
            look.ground.classic = colors.is_some()
                && themes::chosen(device, mode)
                    .is_some_and(|theme| theme.id == theme_previews::CLASSIC);
            look.wear(appearance::style(device));
            // After the style, which changes the ground of what floats.
            let (menu, row) = talia_native_parts::menu::metrics(look.paint());
            look.kit.metrics.menu = Some(menu);
            look.kit.metrics.popup_row = Some(row);
            look
        })
    }

    /// Puts the setting "Style" on the buttons, the surfaces, menus and dialogs.
    fn wear(&mut self, style: Style) {
        let Some(finishes) = surface_style::finishes(style, self.ground) else {
            return;
        };
        surface_style::dress(&mut self.kit, &finishes);
        self.raised = finishes.card.middle();
        self.strip = finishes.tray;
        self.bubble = finishes.bubble.middle();
        self.raised_shadow = finishes.popover.edge();
        self.finishes = Some(finishes);
    }

    /// The ready-made components as `style` has them, whichever is worn.
    pub(crate) fn sample(&self, style: Style) -> Kit {
        let mut kit = self.plain.clone();
        if let Some(finishes) = surface_style::finishes(style, self.ground) {
            surface_style::dress(&mut kit, &finishes);
        }
        kit
    }

    /// A card of the settings: `element` on the raised ground.
    pub(crate) fn card_face(&self, element: El) -> El {
        match &self.finishes {
            Some(finishes) => finishes.settings.cover(element),
            None => element.fill(self.raised),
        }
    }

    pub(crate) fn is_dark(&self) -> bool {
        self.ground.dark
    }

    /// The sidebar's open row.
    pub(crate) fn open_face(&self, row: El) -> El {
        match &self.finishes {
            Some(finishes) => finishes.open.cover(row),
            None => row.fill(self.card).box_shadow(self.raised_shadow),
        }
    }

    /// What a person said.
    pub(crate) fn bubble_face(&self, element: El) -> El {
        match &self.finishes {
            Some(finishes) => finishes.bubble.cover(element),
            None => element.fill(self.bubble),
        }
    }

    /// Where a message is written.
    pub(crate) fn composer_face(&self, element: El) -> El {
        match &self.finishes {
            Some(finishes) => finishes.composer.cover(element),
            None => element.fill(self.raised).box_shadow(self.raised_shadow),
        }
    }

    /// What every Markdown of the app gets for its `words`: a source-control host's mark before a
    /// link to it, and math typeset or left as words, as the setting "Render math" says (Rune
    /// typesets on its own otherwise).
    #[must_use]
    pub fn typeset(&self, mut markdown: Markdown, words: &str) -> Markdown {
        // The web app wraps inside a word when nothing else fits; tables keep their widths.
        markdown = crate::broadcast_view::written(markdown).wrap_anywhere(true);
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
        Self::styled(dark, &Typography::default(), None)
    }

    fn styled(dark: bool, typography: &Typography, theme: Option<&Colors>) -> Self {
        let c = |light: &str, night: &str| color(if dark { night } else { light });
        // A theme's colour of this role; without a theme, the app's own.
        let of = |role: &str, light: &str, night: &str| match theme {
            Some(colors) => painted(colors, role),
            None => c(light, night),
        };
        let panel = of("canvas", "#f5f5f5", "#151515");
        let words = of("text", "#252525", "#d4d4d4");
        let contrast = Contrast::new(typography.contrast, dark, panel, words);
        let text = contrast.words(words);
        let muted_words = of("mutedForeground", "#636363", "#8a8a8a");
        let muted = contrast.words(muted_words);
        let line = contrast.line(of("border", "#e2e2e2", "#2b2b2b"));
        // A theme from elsewhere shows at least that there is a control.
        let others = theme.filter(|colors| !themes::is_shipped(colors));
        let seen = |role: &str, least: f64| {
            others.map(|colors| contrast.line(drawn(&themes::seen(colors, role, least))))
        };
        let control = seen("border", themes::EDGE).unwrap_or(line);
        let input = seen("input", themes::BOX).unwrap_or_else(|| {
            contrast.line(match theme {
                Some(colors) => painted(colors, "input"),
                None if dark => Color::WHITE.alpha(values::INPUT_DARK),
                None => color(values::INPUT),
            })
        });
        let code = of("codeBackground", "#efefef", "#1e1e1e");
        let edge = contrast.line(of("border", "#d4d4d4", "#303030"));
        // Titles stand out further and ages fade, as the web app's sheet mixes them.
        let title = match theme {
            Some(_) => mixed(if dark { Color::WHITE } else { Color::BLACK }, words, 0.45),
            None => c("#18181b", "#f2f3f7"),
        };
        let faint = match theme {
            Some(_) => mixed(panel, muted_words, 0.84),
            None => c("#7f7f7f", "#666666"),
        };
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
            accent: of("messageAction", "#1b4ed8", "#5b8cff"),
        });
        kit.dark = dark;
        kit.c.scrim = Color::BLACK.alpha(if dark {
            values::SCRIM_DARK
        } else {
            values::SCRIM
        });
        if let Some(colors) = theme {
            dress(&mut kit, colors, &contrast, [control, input]);
        }
        talia_native_parts::checkbox::dress(&mut kit, text, panel, others.map_or(edge, |_| input));
        let code_head = of("codeBackground", "#efefef", "#171717");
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
            .table_rules(of("border", "#dbdbdb", "#2b2b2b"))
            .table_column_rules(Some(of("border", "#eaeaea", "#212121")))
            .table_cell_padding(12.0, 6.5)
            .table_margin(PARAGRAPH, PARAGRAPH);
        let themed = theme.is_some();
        let ground = Ground {
            dark,
            background: panel,
            primary: kit.c.bg_contrast,
            words: text,
            // The web app's `--ring`, the same in the light and the dark.
            ring: if themed {
                kit.c.border_focus
            } else {
                color("#8aa4ff")
            },
            themed,
            classic: false,
        };
        let mut field = kit.clone();
        let mut written = lined(typography.prompt, 13.0, 13.0 * 1.35);
        written.family = named(&typography.prompt_family, Family::Sans);
        field.metrics.text_area = Some(TextAreaMetrics {
            style: written,
            padding: TextAreaMetrics::kit(&kit).padding,
        });
        let mut look = Self {
            icons: crate::app::favicons::Icons::default(),
            page: Arc::default(),
            scale: typography.scale,
            code_theme: SyntaxTheme::from_kit(&kit),
            code_font,
            terminal_font,
            column: typography.width.points().unwrap_or(100_000.0),
            field,
            plain: kit.clone(),
            ground,
            finishes: None,
            kit,
            terminal_back: of("terminalBackground", "#f5f5f5", "#151515"),
            terminal_text: match theme {
                Some(colors) => painted(colors, "terminalForeground"),
                None => text,
            },
            terminal_cursor: of("terminalCursor", "#373737", "#cbcbcb"),
            terminal_selection: match theme {
                Some(colors) => painted(colors, "terminalSelection"),
                None => c("#3e3e3e", "#cbcbcb").alpha(if dark { 0.25 } else { 0.2 }),
            },
            window: of("sidebar", "#e3e3e3", "#030303"),
            panel,
            raised: of("surfaceRaised", "#fcfcfc", "#1e1e1e"),
            strip: of("surface", "#fafafa", "#191919"),
            card: of("sidebarRowActive", "#f8f8f8", "#161616"),
            bubble: of("messageSurface", "#fdfdfd", "#252525"),
            raised_shadow: Shadow {
                y: 1.0,
                blur: 3.0,
                color: Color::BLACK.alpha(if dark { 0.35 } else { 0.06 }),
                ..Shadow::default()
            },
            code,
            code_head,
            edge,
            input,
            red: of("error", values::RED, values::RED_DARK),
            text,
            title: contrast.words(title),
            muted,
            faint: contrast.words(faint),
            line,
            control,
            sidebar_line: contrast.line(of("sidebarBorder", "#0000001a", "#ffffff14")),
            hover: text.alpha(0.06),
            section: contrast.words(of("sidebarMutedForeground", "#71717a", "#a3a3a3")),
            claude: color("#d97757"),
            working: c("#002dcc", "#97b2ff"),
            waiting: of("warningForeground", "#784b00", "#e6ac3d"),
            done: c("#006a0f", "#5ed56b"),
            failed: of("errorForeground", "#ab0000", "#ff786c"),
            added: c("#006a0f", "#5ed56b"),
            modified: c("#002acc", "#6e8cff"),
            removed: c("#ab0000", "#ff786c"),
            math: false,
            stamp: 0,
            away: false.into(),
            still: false.into(),
            signs: false.into(),
            markdown,
            link,
        };
        look.page = page_look::variables(&look, theme, typography).into();
        look
    }

    /// One of the web app's eighteen project colours: Tailwind's 600 in the light, its 400 in the
    /// dark.
    #[must_use]
    pub fn project(&self, index: usize) -> Color {
        let (light, dark) = PROJECT[index % PROJECT.len()];
        color(if self.kit.dark { dark } else { light })
    }
}
