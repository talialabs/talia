//! Fonts, sizes, contrast and the width of the conversation: what this device chose and what that
//! comes to (the web app's `appearanceFonts.ts` and the client settings it keeps on the device).
//! Nothing of it is the server's: the web app keeps it in the browser.

use serde_json::Value;

use crate::preferences::Device;

/// Whether the message field, code and the terminal each have a font of their own. The web app
/// keeps it beside its settings (`t3code:typography-advanced`).
pub const SEPARATE: &str = "typographyAdvanced";
pub const CONTRAST: &str = "appearanceContrast";
pub const CHAT_WIDTH: &str = "chatWidth";
/// How wide an HTML preview in a conversation may grow beyond its messages; "chat" is not at all.
pub const HTML_PREVIEW_WIDTH: &str = "htmlPreviewWidth";
/// How long panels take to open and close, in milliseconds; zero is at once.
pub const PANEL_ANIMATION: &str = "panelAnimationDurationMs";
pub const PANEL_ANIMATION_RANGE: (u16, u16, u16) = (0, 400, 150);
pub const PANEL_ANIMATION_STEP: u16 = 25;
/// The light appearance with a black window and sidebar. The web app keeps it beside its settings
/// (`t3code:theme-black-chrome`).
pub const BLACK_CHROME: &str = "themeBlackChrome";
/// The finish of buttons, surfaces and the message field: the web app's "Style".
pub const SURFACE_STYLE: &str = "surfaceStyle";
/// Thinner grayscale text in place of the Mac's own smoothing; on unless switched off.
pub const FONT_SMOOTHING: &str = "fontSmoothing";

pub const CONTRAST_RANGE: (u16, u16, u16) = (50, 200, 100);
pub const CONTRAST_STEP: u16 = 5;

/// Text with a font and a size of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Face {
    /// Everything outside code and the terminal.
    Interface,
    /// The message field.
    Prompt,
    Code,
    Terminal,
}

impl Face {
    pub const ALL: [Self; 4] = [Self::Interface, Self::Prompt, Self::Code, Self::Terminal];

    #[must_use]
    pub const fn size_key(self) -> &'static str {
        match self {
            Self::Interface => "fontSizeInterface",
            Self::Prompt => "fontSizePrompt",
            Self::Code => "fontSizeCode",
            Self::Terminal => "fontSizeTerminal",
        }
    }

    #[must_use]
    pub const fn family_key(self) -> &'static str {
        match self {
            Self::Interface => "fontFamilySans",
            Self::Prompt => "fontFamilyComposer",
            Self::Code => "fontFamilyCode",
            Self::Terminal => "fontFamilyTerminal",
        }
    }

    /// The smallest and largest size, and the one of a device that chose none.
    #[must_use]
    pub const fn sizes(self) -> (u8, u8, u8) {
        match self {
            Self::Interface => (12, 20, 16),
            Self::Prompt => (12, 20, 14),
            Self::Code => (10, 18, 13),
            Self::Terminal => (8, 20, 12),
        }
    }
}

/// How wide the conversation and the message field grow.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Width {
    #[default]
    Comfortable,
    Wide,
    Full,
}

impl Width {
    pub const ALL: [Self; 3] = [Self::Comfortable, Self::Wide, Self::Full];

    #[must_use]
    pub const fn value(self) -> &'static str {
        match self {
            Self::Comfortable => "comfortable",
            Self::Wide => "wide",
            Self::Full => "full",
        }
    }

    /// The web app's `--chat-content-max-width` in points at the interface's own size; `None` is
    /// all there is.
    #[must_use]
    pub const fn points(self) -> Option<f32> {
        match self {
            Self::Comfortable => Some(720.0),
            Self::Wide => Some(1152.0),
            Self::Full => None,
        }
    }
}

/// How buttons, surfaces and the message field are finished (`SURFACE_STYLES`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Style {
    #[default]
    Standard,
    Flat,
    Soft,
    Gloss,
    AccentGloss,
    Outline,
}

impl Style {
    pub const ALL: [Self; 6] = [
        Self::Standard,
        Self::Flat,
        Self::Soft,
        Self::Gloss,
        Self::AccentGloss,
        Self::Outline,
    ];

    #[must_use]
    pub const fn value(self) -> &'static str {
        match self {
            Self::Standard => "gradient-rim",
            Self::Flat => "flat",
            Self::Soft => "soft-gradient",
            Self::Gloss => "aqua-gloss-full",
            Self::AccentGloss => "aqua-blue",
            Self::Outline => "gradient-rim-everywhere",
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Standard => "Standard",
            Self::Flat => "Flat",
            Self::Soft => "Soft",
            Self::Gloss => "Gloss",
            Self::AccentGloss => "Accent gloss",
            Self::Outline => "Outline",
        }
    }
}

#[must_use]
pub fn style(device: &Device) -> Style {
    let value = device.value(SURFACE_STYLE);
    Style::ALL
        .into_iter()
        .find(|style| value == style.value())
        .unwrap_or_default()
}

/// The "HTML preview width" that was chosen; `None` is "Match chat".
#[must_use]
pub fn html_preview_width(device: &Device) -> Option<Width> {
    match device.value(HTML_PREVIEW_WIDTH).as_str() {
        Some("wide") => Some(Width::Wide),
        Some("full") => Some(Width::Full),
        _ => None,
    }
}

/// Where an HTML preview lies that may be `widest` points (`resolveChatCanvasLayout`'s
/// `htmlPreview`), in a conversation `room` points wide whose messages are at most `column` wide
/// and keep `padding` from its sides: how far left of the messages it begins (nothing or less),
/// and its width. `None` where it is no wider than the messages.
#[must_use]
pub fn preview_lane(room: f32, column: f32, widest: f32, padding: f32) -> Option<(f32, f32)> {
    let lane = room - 2.0 * padding;
    let chat = column.min(lane).max(0.0);
    let width = widest.min(lane);
    if width <= chat {
        return None;
    }
    let chat_left = ((room - chat) / 2.0).max(padding);
    let left = (chat_left + (chat - width) / 2.0)
        .min(room - padding - width)
        .max(padding);
    Some((left - chat_left, width))
}

/// The size in force: what was chosen, rounded and held to its range.
#[must_use]
pub fn size(device: &Device, face: Face) -> u8 {
    let (min, max, default) = face.sizes();
    device.value(face.size_key()).as_f64().map_or(default, |n| {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "held to the range, which is small"
        )]
        let n = n.round().clamp(f64::from(min), f64::from(max)) as u8;
        n
    })
}

/// The family as it was written, a comma between two.
#[must_use]
pub fn family(device: &Device, face: Face) -> String {
    device
        .value(face.family_key())
        .as_str()
        .map_or_else(String::new, |name| name.trim().to_owned())
}

#[must_use]
pub fn black_chrome(device: &Device) -> bool {
    device.on(BLACK_CHROME)
}

#[must_use]
pub fn font_smoothing(device: &Device) -> bool {
    device.value(FONT_SMOOTHING) != false
}

#[must_use]
pub fn separate(device: &Device) -> bool {
    device.on(SEPARATE)
}

#[must_use]
pub fn contrast(device: &Device) -> u16 {
    let (min, max, default) = CONTRAST_RANGE;
    device
        .value(CONTRAST)
        .as_u64()
        .and_then(|n| u16::try_from(n).ok())
        .filter(|n| (min..=max).contains(n))
        .unwrap_or(default)
}

#[must_use]
pub fn panel_animation(device: &Device) -> u16 {
    let (min, max, default) = PANEL_ANIMATION_RANGE;
    device
        .value(PANEL_ANIMATION)
        .as_u64()
        .and_then(|n| u16::try_from(n).ok())
        .filter(|n| (min..=max).contains(n))
        .unwrap_or(default)
}

#[must_use]
pub fn chat_width(device: &Device) -> Width {
    let value = device.value(CHAT_WIDTH);
    Width::ALL
        .into_iter()
        .find(|width| value == width.value())
        .unwrap_or_default()
}

/// The names of a family list, without the quotes some have.
#[must_use]
pub fn names(list: &str) -> Vec<String> {
    list.split(',')
        .map(|name| name.trim().trim_matches(['"', '\'']).trim())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

/// What to keep for `value` of `key`: nothing when it is what it would be anyway.
#[must_use]
pub fn kept(key: &str, value: Value) -> Value {
    let face = Face::ALL.into_iter().find(|face| face.size_key() == key);
    let default = match (face, key) {
        (Some(face), _) => Value::from(face.sizes().2),
        (None, CONTRAST) => Value::from(CONTRAST_RANGE.2),
        (None, CHAT_WIDTH) => Value::from(Width::Comfortable.value()),
        (None, SURFACE_STYLE) => Value::from(Style::Standard.value()),
        (None, HTML_PREVIEW_WIDTH) => Value::from("chat"),
        (None, PANEL_ANIMATION) => Value::from(PANEL_ANIMATION_RANGE.2),
        (None, SEPARATE | BLACK_CHROME) => Value::from(false),
        (None, FONT_SMOOTHING) => Value::from(true),
        _ => Value::from(""),
    };
    if value == default { Value::Null } else { value }
}

/// What the choices come to. Sizes are in the points of a window drawn `scale` times as large,
/// which is what the interface's font size does: the web app's root font size carries everything
/// measured in `rem` with it, while code and the terminal are in pixels.
#[derive(Clone, Debug, PartialEq)]
pub struct Typography {
    /// What one point of the app is drawn as: the interface's size over 16.
    pub scale: f32,
    pub sans: Vec<String>,
    pub mono: Vec<String>,
    /// Of the message field; empty is the interface's.
    pub prompt_family: Vec<String>,
    pub prompt: f32,
    pub code: f32,
    /// Of the terminal; `None` is that of code.
    pub terminal_family: Option<Vec<String>>,
    pub terminal: f32,
    pub contrast: u16,
    pub width: Width,
}

impl Default for Typography {
    fn default() -> Self {
        Self::of(&Device::default())
    }
}

impl Typography {
    #[must_use]
    pub fn of(device: &Device) -> Self {
        let separate = separate(device);
        let scale = f32::from(size(device, Face::Interface)) / f32::from(Face::Interface.sizes().2);
        let points = |face| f32::from(size(device, face)) / scale;
        let list = |face| names(&family(device, face));
        Self {
            scale,
            sans: list(Face::Interface),
            mono: list(Face::Code),
            prompt_family: if separate {
                list(Face::Prompt)
            } else {
                Vec::new()
            },
            // Not of its own: the web app's `text-sm`, which grows with the interface.
            prompt: if separate {
                points(Face::Prompt)
            } else {
                f32::from(Face::Prompt.sizes().2)
            },
            code: points(Face::Code),
            terminal_family: separate.then(|| list(Face::Terminal)),
            terminal: points(if separate { Face::Terminal } else { Face::Code }),
            contrast: contrast(device),
            width: chat_width(device),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_preview_lies_where_the_web_app_puts_it() {
        let text = include_str!("../tests/upstream/expected/preview_lane.json");
        let cases: serde_json::Value = serde_json::from_str(text).expect("the expected lanes");
        let cases = cases.as_array().expect("cases");
        assert!(cases.len() > 20);
        let points = |value: &serde_json::Value| {
            #[expect(clippy::cast_possible_truncation, reason = "a width")]
            let points = value.as_f64().expect("a number") as f32;
            points
        };
        for case in cases {
            let [room, column, widest, padding, offset, width] =
                std::array::from_fn(|at| points(&case[at]));
            let got = super::preview_lane(room, column, widest, padding);
            // The web app gives the chat's own lane where the preview is no wider.
            let got = got.unwrap_or((0.0, column.min(room - 2.0 * padding).max(0.0)));
            assert!(
                (got.0 - offset).abs() < 0.01 && (got.1 - width).abs() < 0.01,
                "{room} {column} {widest}: {got:?}, not {offset} {width}"
            );
        }
    }

    use serde_json::json;

    use super::*;

    fn device(set: &[(&str, Value)]) -> Device {
        let mut device = Device::default();
        for (key, value) in set {
            device.set(key, value.clone());
        }
        device
    }

    #[test]
    fn nothing_chosen_is_the_web_apps_sizes() {
        let t = Typography::default();
        assert_eq!(
            (t.scale, t.prompt, t.code, t.terminal),
            (1.0, 14.0, 13.0, 13.0)
        );
        assert_eq!((t.contrast, t.width), (100, Width::Comfortable));
        assert!(t.sans.is_empty() && t.terminal_family.is_none());
    }

    #[test]
    fn the_interface_size_scales_everything_but_pixels_stay_pixels() {
        let t = Typography::of(&device(&[
            ("fontSizeInterface", json!(20)),
            ("fontSizeCode", json!(15)),
        ]));
        assert_eq!(t.scale, 1.25);
        // 15 pixels on the screen, so fewer points of a window that is drawn larger.
        assert_eq!(t.code * t.scale, 15.0);
        assert_eq!(t.terminal, t.code);
        // Not of its own, the message field grows with the rest.
        assert_eq!(t.prompt, 14.0);
    }

    #[test]
    fn separate_fonts_are_used_only_when_asked_for() {
        let chosen = [
            ("fontSizePrompt", json!(18)),
            ("fontSizeTerminal", json!(9)),
            ("fontFamilyComposer", json!("Courier New")),
            ("fontFamilyTerminal", json!(" 'Fira Code' , monospace")),
        ];
        let joined = Typography::of(&device(&chosen));
        assert_eq!((joined.prompt, joined.terminal), (14.0, 13.0));
        assert!(joined.prompt_family.is_empty() && joined.terminal_family.is_none());
        let mut chosen = chosen.to_vec();
        chosen.push((SEPARATE, json!(true)));
        let apart = Typography::of(&device(&chosen));
        assert_eq!((apart.prompt, apart.terminal), (18.0, 9.0));
        assert_eq!(apart.prompt_family, ["Courier New"]);
        assert_eq!(
            apart.terminal_family,
            Some(vec!["Fira Code".to_owned(), "monospace".to_owned()])
        );
    }

    #[test]
    fn a_style_is_the_one_chosen_and_the_standard_one_for_anything_else() {
        for one in Style::ALL {
            assert_eq!(style(&device(&[(SURFACE_STYLE, json!(one.value()))])), one);
        }
        let odd = device(&[(SURFACE_STYLE, json!("liquid"))]);
        assert_eq!(style(&odd), Style::Standard);
    }

    #[test]
    fn a_size_out_of_range_is_held_to_it() {
        let d = device(&[
            ("fontSizeInterface", json!(40)),
            ("fontSizeCode", json!(2)),
            ("fontSizePrompt", json!(15.6)),
            ("appearanceContrast", json!(500)),
            ("chatWidth", json!("huge")),
        ]);
        assert_eq!(size(&d, Face::Interface), 20);
        assert_eq!(size(&d, Face::Code), 10);
        assert_eq!(size(&d, Face::Prompt), 16);
        assert_eq!(contrast(&d), 100);
        assert_eq!(chat_width(&d), Width::Comfortable);
    }

    #[test]
    fn the_value_a_device_would_have_anyway_is_not_kept() {
        assert_eq!(kept("fontSizeInterface", json!(16)), Value::Null);
        assert_eq!(kept("fontSizeInterface", json!(18)), json!(18));
        assert_eq!(kept("chatWidth", json!("comfortable")), Value::Null);
        assert_eq!(kept(SEPARATE, json!(false)), Value::Null);
        assert_eq!(kept("fontFamilySans", json!("")), Value::Null);
        assert_eq!(kept(SURFACE_STYLE, json!("gradient-rim")), Value::Null);
        assert_eq!(kept(SURFACE_STYLE, json!("flat")), json!("flat"));
    }
}
