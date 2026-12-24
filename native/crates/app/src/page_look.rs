//! The colours and fonts of the pages agents show, when they are drawn here: `htmlRenderTheme` of
//! the web app (`packages/shared/src/htmlRender.ts`) for a theme a person chose. Without one the
//! web app takes its stock theme's, which are darker than what a page stands on; here a page gets
//! what the app itself is drawn with.
//!
//! What is not named here is as the server has it in front of every page.

use rune::Color;
use talia_native_client::appearance::Typography;
use talia_native_client::themes::color::{self, Rgb};
use talia_native_client::themes::{Colors, contrast};

use crate::look::Look;

/// The role of a theme each variable has.
const ROLES: [(&str, &str); 27] = [
    ("--background", "canvas"),
    ("--foreground", "text"),
    ("--muted", "muted"),
    ("--muted-foreground", "mutedForeground"),
    ("--card", "surface"),
    ("--card-foreground", "text"),
    ("--popover", "surfaceOverlay"),
    ("--popover-foreground", "text"),
    ("--secondary", "secondary"),
    ("--secondary-foreground", "secondaryForeground"),
    ("--border", "border"),
    ("--input", "input"),
    ("--ring", "focus"),
    ("--primary", "messageAction"),
    ("--primary-foreground", "messageActionForeground"),
    ("--accent-foreground", "accentForeground"),
    ("--accent-surface", "accentSurface"),
    ("--accent-surface-foreground", "accentSurfaceForeground"),
    ("--destructive", "error"),
    ("--destructive-foreground", "errorForeground"),
    ("--destructive-surface", "errorSurface"),
    ("--warning", "warning"),
    ("--warning-foreground", "warningForeground"),
    ("--warning-surface", "warningSurface"),
    ("--code-background", "codeBackground"),
    ("--code-foreground", "codeForeground"),
    // As the web app does, behind the roles: `--accent` is the brand's colour made visible.
    ("--accent", "accent"),
];

fn read(hex: &str) -> Option<Rgb> {
    let digits = hex.strip_prefix('#').filter(|digits| digits.len() == 6)?;
    let mut rgb = [0.0; 3];
    for (at, part) in rgb.iter_mut().enumerate() {
        let pair = digits.get(at * 2..at * 2 + 2)?;
        *part = f64::from(u8::from_str_radix(pair, 16).ok()?);
    }
    Some(rgb)
}

/// Moves a colour toward white or black until lines drawn with it stand out from what is behind
/// them (`graphicColorOn`).
fn visible(ink_hex: &str, paper_hex: &str) -> String {
    let (Some(ink), Some(paper)) = (read(ink_hex), read(paper_hex)) else {
        return ink_hex.to_owned();
    };
    if contrast(ink, paper) >= 3.0 {
        return ink_hex.to_owned();
    }
    let (white, black) = ([255.0; 3], [0.0; 3]);
    let is_dark = contrast(white, paper) >= contrast(black, paper);
    let target = if is_dark { 255.0 } else { 0.0 };
    let mut mixed = ink;
    for step in 1..=20_u8 {
        if contrast(mixed, paper) >= 3.0 {
            break;
        }
        let share = f64::from(step) / 20.0;
        mixed = ink.map(|value| (value + (target - value) * share).round());
    }
    color::rgb_hex(mixed)
}

/// A colour's bytes as the web writes them. A `Color` is in linear light.
pub(crate) fn bytes(colour: Color) -> [u8; 4] {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "clamped first"
    )]
    let byte = |part: f32| (part.clamp(0.0, 1.0) * 255.0).round() as u8;
    let [r, g, b, _] = colour.alpha(1.0).premul_srgb(1.0).map(byte);
    [r, g, b, byte(colour.a)]
}

pub(crate) fn css(colour: Color) -> String {
    let [r, g, b, a] = bytes(colour);
    format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
}

/// A list of fonts as CSS writes it.
fn families(chosen: &[String], otherwise: &str, generic: &str) -> String {
    let chosen = chosen.iter().map(String::as_str);
    let names = chosen.chain(otherwise.split(", "));
    let written = names.map(|name| {
        if matches!(
            name,
            "system-ui" | "ui-monospace" | "sans-serif" | "monospace"
        ) {
            name.to_owned()
        } else {
            // A name comes from the settings: it must not end the declaration.
            let plain = name
                .chars()
                .filter(|c| !matches!(c, '"' | '\\' | '<' | '\n'));
            format!("\"{}\"", plain.collect::<String>())
        }
    });
    written
        .chain([generic.to_owned()])
        .collect::<Vec<_>>()
        .join(", ")
}

/// Declarations for the page's `:root`.
pub(crate) fn variables(look: &Look, theme: Option<&Colors>, typography: &Typography) -> String {
    let mut all: Vec<(&str, String)> = if let Some(colors) = theme {
        let hex = |role: &str| {
            let written = colors.get(role);
            color::to_hex(written).unwrap_or_else(|| written.to_owned())
        };
        let mut all: Vec<_> = ROLES
            .iter()
            .filter(|(_, role)| !colors.get(role).is_empty())
            .map(|(name, role)| (*name, hex(role)))
            .collect();
        if let Some((_, accent)) = all.last_mut() {
            *accent = visible(accent, &hex("canvas"));
            let chart = accent.clone();
            all.push(("--chart-1", chart));
        }
        all
    } else {
        [
            ("--background", look.panel),
            ("--foreground", look.text),
            ("--muted", look.code),
            ("--muted-foreground", look.muted),
            ("--card", look.raised),
            ("--card-foreground", look.text),
            ("--popover", look.raised),
            ("--popover-foreground", look.text),
            ("--secondary", look.code),
            ("--secondary-foreground", look.text),
            ("--border", look.line),
            ("--input", look.edge),
            ("--accent-surface", look.hover),
            ("--accent-surface-foreground", look.text),
            ("--code-background", look.code),
            ("--code-foreground", look.text),
        ]
        .map(|(name, colour)| (name, css(colour)))
        .into()
    };
    let (sans, mono) = crate::FAMILIES;
    all.push((
        "--font-sans",
        families(&typography.sans, sans, "sans-serif"),
    ));
    all.push(("--font-mono", families(&typography.mono, mono, "monospace")));
    let written = all.iter().map(|(name, value)| format!("{name}:{value}"));
    written.collect::<Vec<_>>().join(";")
}
