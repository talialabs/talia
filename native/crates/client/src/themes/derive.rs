//! The colours a guided theme comes out with from two of them, and what changes with one colour of
//! an advanced one (`createVividThemeColors` and `updateThemeColorFamily` of `themeColors.ts`).

use super::color::{self, Oklch, Rgb};
use super::{Colors, Mode};

const LIGHT_WORDS: Rgb = [255.0, 250.0, 255.0];
const DARK_WORDS: Rgb = [36.0, 21.0, 35.0];
const WHITE: Rgb = [255.0; 3];
const BLACK: Rgb = [0.0; 3];
/// At this luminance black and white words have the same contrast.
const MIDDLE: f64 = 0.179;

/// The same colour with another lightness.
fn lit(color: Oklch, l: f64) -> Oklch {
    Oklch { l, ..color }
}

fn solid(l: f64, c: f64, h: f64) -> Oklch {
    Oklch {
        l,
        c,
        h,
        alpha: 1.0,
    }
}

/// `themeRgbToOklch`.
fn oklch_of([r, g, b]: Rgb) -> Oklch {
    let linear = |channel: f64| {
        let c = channel / 255.0;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let (r, g, b) = (linear(r), linear(g), linear(b));
    let l = (0.412_221_470_8 * r + 0.536_332_536_3 * g + 0.051_445_992_9 * b).cbrt();
    let m = (0.211_903_498_2 * r + 0.680_699_545_1 * g + 0.107_396_956_6 * b).cbrt();
    let s = (0.088_302_461_9 * r + 0.281_718_837_6 * g + 0.629_978_700_5 * b).cbrt();
    let lightness = 0.210_454_255_3 * l + 0.793_617_785 * m - 0.004_072_046_8 * s;
    let a = 1.977_998_495_1 * l - 2.428_592_205 * m + 0.450_593_709_9 * s;
    let bb = 0.025_904_037_1 * l + 0.782_771_766_2 * m - 0.808_675_766 * s;
    solid(
        lightness,
        a.hypot(bb),
        bb.atan2(a) * 180.0 / std::f64::consts::PI,
    )
}

/// How an `oklch()` in gamut is written.
fn theme(color: Oklch) -> String {
    color::format(color::in_gamut(color))
}

fn written(rgb: Rgb) -> String {
    color::format(oklch_of(rgb))
}

fn rgb(color: Oklch) -> Rgb {
    color::to_rgb(color)
}

/// The sRGB of a colour as written, or `otherwise`.
fn read(value: &str, otherwise: Rgb) -> Rgb {
    color::parse(value).map_or(otherwise, rgb)
}

fn mix(base: Rgb, over: Rgb, amount: f64) -> Rgb {
    std::array::from_fn(|at| base[at] + (over[at] - base[at]) * amount)
}

fn luminance([r, g, b]: Rgb) -> f64 {
    let linear = |channel: f64| {
        let c = channel / 255.0;
        if c <= 0.03928 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
}

/// The contrast of two colours, as WCAG counts it.
#[must_use]
pub fn contrast(first: Rgb, second: Rgb) -> f64 {
    let (a, b) = (luminance(first), luminance(second));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The lightness nearest to the colour's own with `wanted` contrast against all of `against`.
fn solve(base: Oklch, against: &[Rgb], wanted: f64, lighter: bool) -> Oklch {
    let of = |one: Oklch| {
        let shown = rgb(one);
        let all = against.iter().map(|surface| contrast(shown, *surface));
        all.fold(f64::INFINITY, f64::min)
    };
    if of(base) >= wanted {
        return base;
    }
    let (mut low, mut high) = if lighter {
        (base.l, 1.0)
    } else {
        (0.0, base.l)
    };
    for _ in 0..18 {
        let mid = f64::midpoint(low, high);
        if (of(lit(base, mid)) >= wanted) == lighter {
            high = mid;
        } else {
            low = mid;
        }
    }
    lit(base, if lighter { high } else { low })
}

/// `readableThemeColorOn`: the colour, with another lightness where it is too dim on `surface`.
pub(super) fn readable_on(color_text: &str, surface: &str, wanted: f64) -> String {
    let (Some(color), Some(surface)) = (color::parse(color_text), color::parse(surface)) else {
        return color_text.to_owned();
    };
    let surface = rgb(surface);
    if contrast(rgb(color), surface) >= wanted {
        return color_text.to_owned();
    }
    let lighter = luminance(surface) < MIDDLE;
    color::rgb_hex(rgb(solve(color, &[surface], wanted, lighter)))
}

/// What an edge or a box of a control may lie on.
const GROUNDS: [&str; 4] = ["canvas", "surface", "surfaceRaised", "surfaceOverlay"];

/// The colour of `role` as it can be seen on each of the theme's surfaces: as written where its
/// contrast is at least `least`, else with the nearest lightness that has it, its hue kept.
///
/// The web app draws the rims of its boxes and switches in see-through black or white, whatever the
/// theme (`--well-rim`). Here they take the theme's own colour, which a file may leave out: then it is
/// that of another theme, and can come out as the surface it lies on.
#[must_use]
pub fn seen(colors: &Colors, role: &str, least: f64) -> String {
    let said = colors.get(role);
    let canvas = read(colors.get("canvas"), BLACK);
    let on = |text: &str, otherwise: Rgb| {
        let Some(color) = color::parse(text) else {
            return otherwise;
        };
        mix(canvas, rgb(color), color.alpha)
    };
    let grounds = GROUNDS.map(|ground| on(colors.get(ground), canvas));
    let Some(color) = color::parse(said) else {
        return said.to_owned();
    };
    let on_all = |ink: &dyn Fn(Rgb) -> Rgb| {
        let all = grounds.iter().map(|ground| contrast(ink(*ground), *ground));
        all.fold(f64::INFINITY, f64::min)
    };
    let own = rgb(color);
    if on_all(&|ground| mix(ground, own, color.alpha)) >= least {
        return said.to_owned();
    }
    let solid = oklch_of(mix(canvas, own, color.alpha));
    // The screen shows whole numbers.
    let shown = |l: f64| rgb(lit(solid, l)).map(f64::round);
    let toward = |lighter: bool| {
        let steps = (1..=200_i32).map(|step| f64::from(step) / 200.0);
        let ways = steps.map(|by| solid.l + if lighter { by } else { -by });
        let mut ways = ways.take_while(|l| (0.0..=1.0).contains(l)).map(shown);
        ways.find(|ink| on_all(&|_| *ink) >= least)
    };
    // Away from the canvas first, as lines are.
    let dark = luminance(canvas) < MIDDLE;
    let found = toward(dark).or_else(|| toward(!dark));
    found.map_or_else(|| said.to_owned(), color::rgb_hex)
}

/// The words of the app's own that read best on a surface.
fn words_on(background: Rgb) -> Rgb {
    let light = contrast(background, LIGHT_WORDS);
    let dark = contrast(background, DARK_WORDS);
    if light.max(dark) >= 4.5 {
        return if light >= dark {
            LIGHT_WORDS
        } else {
            DARK_WORDS
        };
    }
    if contrast(background, WHITE) >= contrast(background, BLACK) {
        WHITE
    } else {
        BLACK
    }
}

/// `foreground` faded into `background` as far as `amount`, but readable.
fn faded(background: Rgb, foreground: Rgb, amount: f64, wanted: f64) -> Rgb {
    let softened = mix(foreground, background, amount);
    if contrast(softened, background) >= wanted {
        return softened;
    }
    let mut readable = foreground;
    let (mut low, mut high) = (0.0, amount);
    for _ in 0..12 {
        let at = f64::midpoint(low, high);
        let candidate = mix(foreground, background, at);
        if contrast(candidate, background) >= wanted {
            readable = candidate;
            low = at;
        } else {
            high = at;
        }
    }
    readable
}

fn muted_words(background: Rgb, foreground: Rgb) -> Rgb {
    let wanted = if luminance(background) < MIDDLE {
        5.082
    } else {
        4.705
    };
    faded(background, foreground, 1.0, wanted)
}

/// The error and warning colours on a canvas.
fn status(colors: &mut Colors, canvas: Rgb) {
    let dark = luminance(canvas) < MIDDLE;
    let (error, error_words, warning, warning_words) = if dark {
        ("#fb414a", "#ff6467", "#fe9a00", "#ffb900")
    } else {
        ("#fb2c36", "#c10007", "#fe9a00", "#bb4d00")
    };
    let amount = if dark { 0.16 } else { 0.08 };
    for (role, standard, foreground) in [
        ("error", error, error_words),
        ("warning", warning, warning_words),
    ] {
        let surface = mix(canvas, read(standard, canvas), amount);
        let solved = solve(oklch_of(read(foreground, canvas)), &[surface], 4.6, dark);
        colors.set(role, color::canonical(standard).unwrap_or_default());
        colors.set(&format!("{role}Foreground"), theme(solved));
        colors.set(&format!("{role}Surface"), written(surface));
    }
}

/// The whole of a theme from its background and its accent; `defaults` fills what they do not say.
#[must_use]
pub(super) fn vivid(defaults: &Colors, mode: Mode, background: &str, accent_value: &str) -> Colors {
    let canvas_rgb = read(
        background,
        match mode {
            Mode::Dark => [24.0, 15.0, 27.0],
            Mode::Light => [250.0, 245.0, 250.0],
        },
    );
    let accent_rgb = read(accent_value, [168.0, 67.0, 112.0]);
    let canvas = oklch_of(canvas_rgb);
    let accent = oklch_of(accent_rgb);
    let dark = luminance(canvas_rgb) < MIDDLE;
    let hue = if accent.c < 0.02 { canvas.h } else { accent.h };
    let tint = (accent.c * 0.22).clamp(0.008, 0.045);
    let step = if dark { 1.0 } else { -1.0 };
    // A surface `by` away from the canvas, towards the words.
    let at = |by: f64, chroma: f64| solid((canvas.l + step * by).clamp(0.05, 0.98), chroma, hue);
    let pick = |night: f64, day: f64| if dark { night } else { day };
    let share = |most: f64, of: f64| (accent.c * of).min(most);

    let base = solid(pick(0.95, 0.2), (accent.c * 0.25).min(0.035), hue);
    let text = solve(base, &[canvas_rgb], 7.0, dark);
    let text_rgb = rgb(text);
    let soft_rgb = muted_words(canvas_rgb, text_rgb);
    let action = solid(
        (accent.l + pick(0.06, -0.02)).clamp(0.35, 0.85),
        (accent.c * 0.9).max(0.06),
        (hue + 50.0) % 360.0,
    );
    let action_rgb = rgb(action);

    let sidebar = at(0.045, tint * 1.4);
    let surface_raised = at(0.05, tint);
    let secondary = at(pick(0.1, 0.06), share(0.09, 0.5));
    let muted = at(pick(0.06, 0.04), share(0.06, 0.35));
    let accent_surface = at(pick(0.13, 0.08), share(0.11, 0.55));
    let message = at(pick(0.16, 0.1), share(0.13, 0.6));
    let update = at(pick(0.14, 0.09), share(0.12, 0.55));
    let on = |surface: Rgb| theme(solve(base, &[surface], 4.6, dark));
    let search = rgb(at(0.22, accent.c.min(0.12)));
    let search_active = rgb(at(0.4, accent.c.min(0.18)));
    let hover = lit(action, action.l + pick(0.06, -0.06));

    let mut colors = defaults.clone();
    status(&mut colors, canvas_rgb);
    let pairs = [
        ("canvas", written(canvas_rgb)),
        ("chrome", written(canvas_rgb)),
        ("toolbar", written(canvas_rgb)),
        ("toolbarForeground", written(text_rgb)),
        (
            "toolbarBorder",
            theme(at(pick(0.14, 0.1), share(0.08, 0.4))),
        ),
        ("toolbarControl", theme(at(pick(0.09, 0.05), tint * 1.3))),
        ("toolbarControlForeground", written(text_rgb)),
        (
            "toolbarControlHover",
            theme(at(pick(0.14, 0.09), tint * 1.6)),
        ),
        ("surface", theme(at(0.015, tint))),
        ("surfaceRaised", theme(surface_raised)),
        ("surfaceOverlay", theme(at(0.075, tint))),
        ("text", written(text_rgb)),
        ("textMuted", written(soft_rgb)),
        ("border", theme(at(pick(0.16, 0.12), share(0.07, 0.35)))),
        ("input", theme(at(pick(0.21, 0.16), share(0.08, 0.4)))),
        ("focus", written(accent_rgb)),
        ("accent", written(accent_rgb)),
        ("accentForeground", written(words_on(accent_rgb))),
        ("secondary", theme(secondary)),
        ("secondaryForeground", on(rgb(secondary))),
        ("muted", theme(muted)),
        (
            "mutedForeground",
            written(faded(rgb(muted), text_rgb, 1.0, 4.6)),
        ),
        (
            "placeholder",
            written(faded(rgb(surface_raised), text_rgb, 1.0, 4.6)),
        ),
        ("secondaryLabel", written(soft_rgb)),
        ("iconMuted", written(soft_rgb)),
        ("update", written(accent_rgb)),
        ("updateForeground", on(rgb(update))),
        ("updateSurface", theme(update)),
        ("accentSurface", theme(accent_surface)),
        ("accentSurfaceForeground", on(rgb(accent_surface))),
        ("messageSurface", theme(message)),
        ("messageForeground", on(rgb(message))),
        ("messageAction", written(action_rgb)),
        ("messageActionForeground", written(words_on(action_rgb))),
        ("messageActionHover", theme(hover)),
        ("codeBackground", theme(at(0.035, tint * 0.8))),
        ("codeForeground", written(text_rgb)),
        ("searchMatchBackground", written(search)),
        ("searchMatchForeground", written(words_on(search))),
        ("searchMatchActiveBackground", written(search_active)),
        (
            "searchMatchActiveForeground",
            written(words_on(search_active)),
        ),
        ("sidebar", theme(sidebar)),
        ("sidebarForeground", on(rgb(sidebar))),
        (
            "sidebarMutedForeground",
            written(muted_words(rgb(sidebar), text_rgb)),
        ),
        (
            "sidebarControlSurface",
            theme(at(pick(0.1, 0.07), tint * 1.5)),
        ),
        (
            "sidebarRowHover",
            theme(at(pick(0.08, 0.06), share(0.08, 0.45))),
        ),
        (
            "sidebarRowActive",
            theme(at(pick(0.12, 0.09), share(0.1, 0.55))),
        ),
        (
            "sidebarRowSelected",
            theme(at(pick(0.14, 0.1), share(0.11, 0.6))),
        ),
        (
            "sidebarBorder",
            theme(at(pick(0.17, 0.12), share(0.08, 0.4))),
        ),
        ("terminalBackground", written(canvas_rgb)),
        ("terminalForeground", written(text_rgb)),
        ("terminalCursor", written(accent_rgb)),
        (
            "terminalSelection",
            theme(at(pick(0.18, 0.12), share(0.12, 0.55))),
        ),
        ("terminalScrollbar", theme(at(pick(0.22, 0.16), tint))),
        ("terminalScrollbarHover", theme(at(pick(0.3, 0.22), tint))),
    ];
    for (role, value) in pairs {
        colors.set(role, value);
    }
    colors
}

/// The colours after `role` was given `value`, with those that go with it.
#[must_use]
pub fn changed(colors: &Colors, mode: Mode, role: &str, value: &str) -> Colors {
    let mut next = colors.clone();
    let Some(picked) = color::parse(value) else {
        next.set(role, value.to_owned());
        return next;
    };
    let normal = color::format(picked);
    let canvas = read(
        colors.get("canvas"),
        match mode {
            Mode::Dark => [24.0, 15.0, 27.0],
            Mode::Light => [250.0, 245.0, 250.0],
        },
    );
    let selected = rgb(picked);
    let over = |background: Rgb| mix(background, selected, picked.alpha);
    let on_canvas = over(canvas);
    let accent = read(colors.get("accent"), [168.0, 67.0, 112.0]);
    let canvas_dark = luminance(canvas) < MIDDLE;
    let terminal_dark = luminance(on_canvas) < MIDDLE;
    let words = |background: Rgb| written(words_on(background));
    let tone = |background: Rgb| {
        let lighter = luminance(background) < MIDDLE;
        // The picked colour's alpha is mixed into the surfaces; words are solid.
        let picked = Oklch {
            alpha: 1.0,
            ..picked
        };
        theme(solve(picked, &[background], 4.6, lighter))
    };
    let mut set = |role: &str, value: String| next.set(role, value);
    match role {
        "canvas" => {
            for one in ["canvas", "chrome", "toolbar"] {
                set(one, normal.clone());
            }
        }
        "text" => {
            for one in ["text", "toolbarForeground", "toolbarControlForeground"] {
                set(one, normal.clone());
            }
        }
        "mutedForeground" => {
            for one in [
                "textMuted",
                "mutedForeground",
                "placeholder",
                "secondaryLabel",
                "iconMuted",
                "sidebarMutedForeground",
            ] {
                set(one, normal.clone());
            }
        }
        "border" => {
            for one in ["border", "toolbarBorder", "sidebarBorder"] {
                set(one, normal.clone());
            }
        }
        "secondary" => {
            set("secondary", normal.clone());
            set("secondaryForeground", words(on_canvas));
            set("muted", normal.clone());
            set("toolbarControl", normal.clone());
        }
        "accentSurface" => {
            set("accentSurface", normal.clone());
            set("accentSurfaceForeground", words(on_canvas));
            set("toolbarControlHover", normal.clone());
        }
        "accent" => {
            let amount = if canvas_dark { 0.32 } else { 0.16 };
            let update = mix(canvas, on_canvas, amount);
            set("accent", normal.clone());
            set("accentForeground", words(on_canvas));
            set("focus", normal.clone());
            set("update", normal.clone());
            set("updateForeground", tone(update));
            set("updateSurface", written(update));
            set("terminalCursor", normal.clone());
        }
        "messageAction" => {
            let foreground = words_on(on_canvas);
            let away = if foreground == LIGHT_WORDS || foreground == WHITE {
                BLACK
            } else {
                WHITE
            };
            let hover = oklch_of(mix(selected, away, 0.12));
            set("messageAction", normal.clone());
            set("messageActionForeground", written(foreground));
            let hover = Oklch {
                alpha: picked.alpha,
                ..hover
            };
            set("messageActionHover", color::format(hover));
        }
        "messageSurface" => {
            set("messageSurface", normal.clone());
            set("messageForeground", words(on_canvas));
        }
        "searchMatchBackground" | "searchMatchActiveBackground" => {
            let foreground = role.replace("Background", "Foreground");
            set(role, written(on_canvas));
            set(&foreground, words(on_canvas));
        }
        "codeBackground" => {
            set("codeBackground", normal.clone());
            set("codeForeground", words(on_canvas));
        }
        "sidebar" => {
            set("sidebar", normal.clone());
            set("sidebarForeground", words(on_canvas));
        }
        "sidebarRowSelected" => {
            let sidebar = read(colors.get("sidebar"), canvas);
            let on_sidebar = over(sidebar);
            set("sidebarRowHover", written(mix(sidebar, on_sidebar, 0.5)));
            set("sidebarRowActive", written(mix(sidebar, on_sidebar, 0.8)));
            set("sidebarRowSelected", normal.clone());
        }
        "terminalBackground" => {
            let foreground = words_on(on_canvas);
            let pick = |night: f64, day: f64| if terminal_dark { night } else { day };
            set("terminalBackground", normal.clone());
            set("terminalForeground", written(foreground));
            set(
                "terminalSelection",
                written(mix(on_canvas, accent, pick(0.35, 0.18))),
            );
            set(
                "terminalScrollbar",
                written(mix(on_canvas, foreground, pick(0.42, 0.22))),
            );
            set(
                "terminalScrollbarHover",
                written(mix(on_canvas, foreground, pick(0.55, 0.32))),
            );
        }
        "error" | "warning" => {
            let amount = if canvas_dark { 0.16 } else { 0.08 };
            let surface = mix(canvas, on_canvas, amount);
            set(role, normal.clone());
            set(&format!("{role}Foreground"), tone(surface));
            set(&format!("{role}Surface"), written(surface));
        }
        _ => set(role, normal.clone()),
    }
    next
}
