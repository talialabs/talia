//! How a theme and the choice of light and dark look before they are chosen (`ThemeWireframe.tsx`,
//! `ThemePreviewCircles.tsx`, the swatches of `ThemeImportDialog.tsx`). All of it stands still.

use rune::{Color, El, Shadow, col, el, icon, row};
use talia_native_client::theme_preview::{self, Colors};
use talia_native_client::themes::{self, Mode, Theme, color};

use crate::app::palette::Command;
use crate::app::{App, Main};
use crate::icons;
use crate::look::{Look, painted};

/// A circle of the list of themes.
pub(crate) const CIRCLE: f32 = 56.0;

fn hex(text: &str) -> Color {
    let held = color::parse(text);
    let shares = held.map_or([0.0, 0.0, 0.0, 1.0], color::painted);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "0 to 255 by the clamp"
    )]
    let [r, g, b, a] = shares.map(|share| (share.clamp(0.0, 1.0) * 255.0).round() as u8);
    Color::srgba_u8(r, g, b, a)
}

/// The soft round picture of one appearance of a theme, `size` wide.
pub(crate) fn spots(colors: &Colors, mode: Mode, size: f32) -> El {
    let spec = theme_preview::spec(mode);
    // The web app draws the spots a little larger than the circle, which cuts them off.
    let placed = |center: [f32; 2]| {
        let at = center.map(|at| 0.5 + (at - 0.5) * spec.scale);
        (at, theme_preview::reach(center) * size * spec.scale)
    };
    let round = || el().size(size, size).radius(size / 2.0);
    let accent = hex(&colors.accent);
    let action = hex(&colors.action);
    let (action_at, action_reach) = placed(spec.action_center);
    let (accent_at, accent_reach) = placed(spec.accent_center);
    round()
        .fill(hex(&theme_preview::base(&colors.canvas, mode)))
        .radial_gradient(
            action_at,
            action_reach,
            [
                (0.0, action.alpha(spec.action_opacity)),
                (spec.action_end, action.alpha(0.0)),
            ],
        )
        .child(round().absolute(0.0, 0.0).radial_gradient(
            accent_at,
            accent_reach,
            [
                (0.0, accent),
                (spec.accent_middle, accent.alpha(spec.accent_middle_opacity)),
                (spec.accent_end, accent.alpha(0.0)),
            ],
        ))
}

/// A circle with its rim, as the list of themes shows it.
pub(crate) fn circle(look: &Look, colors: &Colors, mode: Mode) -> El {
    let inner = CIRCLE - 4.0;
    let rim = match mode {
        Mode::Light => Color::BLACK.alpha(0.10),
        Mode::Dark => Color::WHITE.alpha(0.14),
    };
    el().size(CIRCLE, CIRCLE)
        .radius(CIRCLE / 2.0)
        .border(2.0, look.raised)
        .fill(look.raised)
        .box_shadow(Shadow {
            y: 1.0,
            blur: 2.0,
            color: Color::BLACK.alpha(if mode == Mode::Dark { 0.18 } else { 0.08 }),
            ..Shadow::default()
        })
        .center()
        .child(
            spots(colors, mode, inner).child(
                el().size(inner, inner)
                    .absolute(0.0, 0.0)
                    .radius(inner / 2.0)
                    .border(1.0, rim),
            ),
        )
}

/// The circles beside a theme of the palette's list (`CommandPaletteThemeItems.tsx`).
pub(crate) fn dots(main: &Main, command: &Command) -> Option<El> {
    let Command::Theme(id) = command else {
        return None;
    };
    let theme = themes::find(main.device(), id);
    let shown = Mode::BOTH.into_iter().filter_map(|mode| {
        let colors = if id.is_empty() {
            Colors::standard(mode)
        } else {
            Colors::of(theme.as_ref()?, mode)?
        };
        Some(spots(&colors, mode, 12.0))
    });
    Some(row().gap(4.0).children(shown))
}

/// One button of a card: its circle, the appearance it chooses the theme for.
pub(crate) struct Half<'a> {
    /// The card's part of the keys.
    pub key: &'a str,
    /// The theme's id; "" is the app's own look.
    pub id: &'a str,
    pub label: &'a str,
    pub mode: Mode,
    pub picked: bool,
    pub colors: &'a Colors,
}

/// The circle as a button: it chooses the theme for that appearance alone.
pub(crate) fn half(look: &Look, one: &Half<'_>) -> El {
    let mode = one.mode;
    let name = mode.name();
    let chosen = one.id.to_owned();
    let mut button = el()
        .key(format!("theme-half-{}-{name}", one.key))
        .size(64.0, 64.0)
        .radius(32.0)
        .center()
        .role("button")
        .focusable(true)
        .label(format!("Use {} {name} mode", one.label))
        .help(format!("Use for {name} mode only"))
        .checked(one.picked)
        .child(circle(look, one.colors, mode))
        .on_press(move |app: &mut App| app.choose_theme_half(&chosen, mode));
    if one.picked {
        let sign = if mode == Mode::Light {
            &icons::SUN
        } else {
            &icons::MOON
        };
        button = button
            .child(
                el().size(64.0, 64.0)
                    .absolute(0.0, 0.0)
                    .radius(32.0)
                    .border(2.0, look.muted),
            )
            .child(
                el().size(20.0, 20.0)
                    .absolute(42.0, 42.0)
                    .radius(10.0)
                    .center()
                    .fill(look.raised)
                    .border(1.0, look.line)
                    .child(icon(sign, 12.0).color(look.text)),
            );
    } else {
        button = button.hover_scale(1.05);
    }
    button
}

/// The four colours a theme of the import dialog is told by (`SWATCH_ROLES`).
pub(crate) fn swatch(look: &Look, theme: &Theme) -> El {
    let strips = ["canvas", "sidebar", "accent", "warning"]
        .into_iter()
        .map(|role| el().grow(1.0).h(22.0).fill(painted(&theme.colors, role)));
    row()
        .size(40.0, 24.0)
        .radius(6.0)
        .border(1.0, look.line)
        .clip_rounded(6.0)
        .children(strips)
}

/// What a tile of "Appearance mode" shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Frame {
    System,
    Light,
    /// Light, with the window and the sidebar black.
    BlackChrome,
    Dark,
}

/// The colours of a picture of the window: the web app's own, whatever theme is worn.
#[derive(Clone, Copy)]
struct Tone {
    chrome: Color,
    pane: Color,
    ink: Color,
}

fn tone(dark: bool) -> Tone {
    let [chrome, pane, ink] = if dark {
        ["#000000", "#151515", "#d4d4d4"]
    } else {
        ["#e4e4e4", "#f5f5f5", "#252525"]
    };
    Tone {
        chrome: hex(chrome),
        pane: hex(pane),
        ink: hex(ink),
    }
}

/// A picture of a window, `width` wide, in the measures of the web app's 188 points: `around` is
/// the tone of the window and its sidebar, `dark` that of the pane. A dark window around a light
/// pane is black chrome, whose tab is a notch cut into the pane.
fn window(around: bool, dark: bool, width: f32) -> El {
    let (chrome, pane) = (tone(around), tone(dark));
    let notch = around && !dark;
    let k = width / 188.0;
    let height = width * 120.0 / 188.0;
    let ink = move |alpha: f32| pane.ink.alpha(alpha);
    let shape = move |tone: Tone, x: f32, y: f32, w: f32, h: f32, alpha: f32| {
        el().absolute(x, y)
            .size(w, h)
            .radius((h / 2.0).min(4.0 * k))
            .fill(tone.ink.alpha(alpha))
    };
    let bar = move |x, y, w, h, alpha| shape(chrome, x, y, w, h, alpha);
    // The sidebar: the window's buttons, a search field, a project, threads, the foot.
    let side = 0.21 * width;
    let (left, inner) = (6.0 * k, side - 12.0 * k);
    let mut drawn: Vec<El> = (0..3)
        .map(|at| bar(left + 7.0 * k * at as f32, 6.0 * k, 4.0 * k, 4.0 * k, 0.25))
        .collect();
    drawn.push(bar(left, 15.0 * k, inner, 8.0 * k, 0.12));
    drawn.push(bar(left, 28.0 * k, inner, 10.0 * k, 0.10).radius(2.0 * k));
    for (at, part) in [0.8, 0.6, 0.7, 0.5].into_iter().enumerate() {
        let y = (43.0 + 7.0 * at as f32) * k;
        drawn.push(bar(left, y, inner * part, 2.0 * k, 0.20));
    }
    drawn.push(bar(left, height - 22.0 * k, inner * 0.6, 2.0 * k, 0.20));
    drawn.push(bar(left, height - 15.0 * k, inner, 8.0 * k, 0.10).radius(2.0 * k));
    let (x, y) = (side, 3.0 * k);
    let pane_width = width - side - 3.0 * k;
    let (tab_width, tab_height) = (0.42 * pane_width, 12.0 * k);
    let top = y + tab_height;
    let pane_height = height - 3.0 * k - top;
    let round = 6.0 * k;
    // A corner rounded from outside: `color` beyond a circle of `radius` around `center`.
    let corner = |x: f32, y: f32, radius: f32, center: [f32; 2], color: Color| {
        el().absolute(x, y).size(radius, radius).radial_gradient(
            center,
            radius + 0.5,
            [
                ((radius - 0.5) / (radius + 0.5), color.alpha(0.0)),
                (1.0, color),
            ],
        )
    };
    if notch {
        // The pane reaches the top, and the tab is the window's colour cut into it.
        drawn.push(
            el().absolute(x, y)
                .size(pane_width, tab_height + pane_height)
                .corners([0.0, round, round, round])
                .fill(pane.pane),
        );
        drawn.push(
            el().absolute(x, y)
                .size(tab_width, tab_height)
                .corners([0.0, 0.0, 4.0 * k, 0.0])
                .fill(chrome.chrome),
        );
        let cut = 6.0 * k;
        drawn.push(corner(x + tab_width, y, cut, [1.0, 1.0], chrome.chrome));
        drawn.push(corner(x, top, cut, [1.0, 1.0], chrome.chrome));
        drawn.push(bar(x + 5.0 * k, y + 4.0 * k, 4.0 * k, 4.0 * k, 0.40));
        drawn.push(bar(
            x + 13.0 * k,
            y + 5.0 * k,
            tab_width - 18.0 * k,
            2.0 * k,
            0.35,
        ));
    } else {
        // The pane, with its tab on the chrome above it.
        let ear = 3.0 * k;
        drawn.push(
            el().absolute(x, y)
                .size(tab_width, tab_height)
                .corners([ear, ear, 0.0, 0.0])
                .fill(pane.pane),
        );
        drawn.push(corner(x + tab_width, top - ear, ear, [1.0, 0.0], pane.pane));
        drawn.push(shape(
            pane,
            x + 5.0 * k,
            y + 4.0 * k,
            4.0 * k,
            4.0 * k,
            0.40,
        ));
        drawn.push(shape(
            pane,
            x + 13.0 * k,
            y + 5.0 * k,
            tab_width - 18.0 * k,
            2.0 * k,
            0.35,
        ));
        let sign = |glyph, at: f32| {
            el().absolute(at, y + 3.0 * k)
                .child(icon(glyph, 6.0 * k).color(chrome.ink.alpha(0.45)))
        };
        drawn.push(sign(&icons::PLUS, x + tab_width + 5.0 * k));
        drawn.push(sign(&icons::FILTER, x + pane_width - 10.0 * k));
        drawn.push(
            el().absolute(x, top)
                .size(pane_width, pane_height)
                .corners([0.0, round, round, round])
                .fill(pane.pane),
        );
    }
    // What the pane holds (`LayoutPaneSkeleton`, a chat).
    let (pad, body) = (x + 10.0 * k, pane_width - 20.0 * k);
    let mut at = top + 8.0 * k;
    let bar = move |x, y, w, h, alpha| shape(pane, x, y, w, h, alpha);
    drawn.push(bar(pad + body * 0.5, at, body * 0.5, 16.0 * k, 0.08).radius(round));
    at += 30.0 * k;
    for (part, alpha) in [(0.6, 0.14), (0.5, 0.11), (0.56, 0.11)] {
        drawn.push(bar(pad, at, body * part, 4.0 * k, alpha));
        at += 10.0 * k;
    }
    let composer = top + pane_height - 28.0 * k;
    drawn.push(
        el().absolute(pad, composer)
            .size(body, 18.0 * k)
            .radius(round)
            .fill(ink(0.04))
            .border(1.0, ink(0.08)),
    );
    drawn.push(bar(
        pad + body - 12.0 * k,
        composer + 5.0 * k,
        8.0 * k,
        8.0 * k,
        0.60,
    ));
    col()
        .size(width, height)
        .fill(chrome.chrome)
        .children(drawn)
}

/// How high the picture of a tile of "Appearance mode" is.
pub(crate) fn high(width: f32) -> f32 {
    width * 120.0 / 188.0
}

/// The picture of a tile of "Appearance mode": "System" is half light, half dark.
pub(crate) fn wireframe(frame: Frame, width: f32) -> El {
    let height = high(width);
    let shown = match frame {
        Frame::Light => window(false, false, width),
        Frame::BlackChrome => window(true, false, width),
        Frame::Dark => window(true, true, width),
        Frame::System => window(true, true, width).child(
            col()
                .absolute(0.0, 0.0)
                .size(width / 2.0, height)
                .clip_x()
                .child(window(false, false, width)),
        ),
    };
    // Light frames are rimmed in black and the others in white.
    let rim = match frame {
        Frame::Light => Color::BLACK.alpha(0.08),
        _ => Color::WHITE.alpha(0.08),
    };
    col()
        .size(width, height)
        .clip_rounded(8.0)
        .child(shown)
        .child(
            el().absolute(0.0, 0.0)
                .size(width, height)
                .radius(8.0)
                .border(1.0, rim),
        )
}
