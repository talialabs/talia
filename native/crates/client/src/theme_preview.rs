//! How a theme shows itself in a small circle (`packages/shared/src/themePreview.ts`): its ground,
//! mixed a little towards white or black, with two soft spots of its accent and of its action
//! colour. The numbers are the web app's; `tests/upstream/theme_preview.mjs` records its answers.

use crate::themes::{Mode, Theme, color};

/// The three colours of a circle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Colors {
    pub canvas: String,
    pub accent: String,
    pub action: String,
}

impl Colors {
    /// A theme's, or none where it has no such appearance.
    #[must_use]
    pub fn of(theme: &Theme, mode: Mode) -> Option<Self> {
        let held = theme.colors(mode)?;
        let of = |role: &str| held.get(role).to_owned();
        Some(Self {
            canvas: of("canvas"),
            accent: of("accent"),
            action: of("messageAction"),
        })
    }

    /// The app's own look, which its card shows in greys (`STANDARD_THEME_PREVIEW_COLORS`).
    #[must_use]
    pub fn standard(mode: Mode) -> Self {
        let [canvas, accent, action] = match mode {
            Mode::Light => ["#fcfcfc", "#f4f4f4", "#666666"],
            Mode::Dark => ["#0a0a0a", "#1c1c1c", "#a5a5a5"],
        };
        Self {
            canvas: canvas.to_owned(),
            accent: accent.to_owned(),
            action: action.to_owned(),
        }
    }
}

/// Where the spots lie in a circle of width 1, and how strong they are
/// (`THEME_PREVIEW_RENDER_SPECS`).
#[derive(Clone, Copy, Debug)]
pub struct Spec {
    /// What the ground is mixed towards.
    pub base_target: &'static str,
    /// How much of the ground stays.
    pub base_weight: f64,
    pub accent_center: [f32; 2],
    pub accent_middle: f32,
    pub accent_middle_opacity: f32,
    pub accent_end: f32,
    pub action_center: [f32; 2],
    pub action_opacity: f32,
    pub action_end: f32,
    pub scale: f32,
}

#[must_use]
pub fn spec(mode: Mode) -> Spec {
    let light = mode == Mode::Light;
    Spec {
        base_target: if light { "#ffffff" } else { "#09090b" },
        base_weight: 0.8,
        accent_center: if light { [0.72, 0.22] } else { [0.28, 0.78] },
        accent_middle: 0.28,
        accent_middle_opacity: if light { 0.72 } else { 0.62 },
        accent_end: 0.58,
        action_center: if light { [0.18, 0.82] } else { [0.82, 0.18] },
        action_opacity: 0.45,
        action_end: 0.55,
        scale: 1.1,
    }
}

/// From the centre of a spot to the farthest corner of the circle's box, as a part of its width:
/// what a CSS `radial-gradient(circle at x y, ..)` measures its stops in.
#[must_use]
pub fn reach(center: [f32; 2]) -> f32 {
    let [x, y] = center.map(|at| at.max(1.0 - at));
    x.hypot(y)
}

/// What each theme of a package is called beside the others: its name without the words that all
/// of them begin with (`collectionVariantLabels`).
#[must_use]
pub fn variant_labels(labels: &[&str]) -> Vec<String> {
    let words: Vec<Vec<&str>> = labels
        .iter()
        .map(|label| label.split_whitespace().collect())
        .collect();
    let Some(first) = words.first() else {
        return Vec::new();
    };
    let differs = |(at, word): (usize, &&str)| {
        words.iter().any(|one| {
            one.get(at)
                .is_none_or(|other| other.to_lowercase() != word.to_lowercase())
        })
    };
    let shared = first.iter().enumerate().position(differs);
    let shared = shared.unwrap_or_else(|| first.len().saturating_sub(1));
    words
        .iter()
        .zip(labels)
        .map(|(words, label)| {
            let short = words.get(shared..).unwrap_or_default().join(" ");
            if short.is_empty() {
                (*label).to_owned()
            } else {
                short
            }
        })
        .collect()
}

fn oklab(value: &str) -> Option<[f64; 3]> {
    let held = color::parse(value)?;
    let hue = held.h.to_radians();
    Some([held.l, held.c * hue.cos(), held.c * hue.sin()])
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "0 to 255 by the clamp"
)]
fn channel(value: f64) -> u8 {
    let encoded = if value <= 0.003_130_8 {
        12.92 * value
    } else {
        1.055 * value.powf(1.0 / 2.4) - 0.055
    };
    (encoded.clamp(0.0, 1.0) * 255.0).round() as u8
}

/// The ground of a circle as `#rrggbb` (`mixThemePreviewBase`); what is no colour stays as it is.
#[must_use]
pub fn base(canvas: &str, mode: Mode) -> String {
    let spec = spec(mode);
    let (Some(from), Some(to)) = (oklab(canvas), oklab(spec.base_target)) else {
        return canvas.to_owned();
    };
    let weight = spec.base_weight;
    let [l, a, b] = std::array::from_fn(|at| from[at] * weight + to[at] * (1.0 - weight));
    let long = (l + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
    let medium = (l - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
    let short = (l - 0.089_484_177_5 * a - 1.291_485_548 * b).powi(3);
    let red = channel(4.076_741_662_1 * long - 3.307_711_591_3 * medium + 0.230_969_929_2 * short);
    let green =
        channel(-1.268_438_004_6 * long + 2.609_757_401_1 * medium - 0.341_319_396_5 * short);
    let blue = channel(-0.004_196_086_3 * long - 0.703_418_614_7 * medium + 1.707_614_701 * short);
    format!("#{red:02x}{green:02x}{blue:02x}")
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    #[test]
    fn a_packages_themes_are_named_as_in_the_web_app() {
        let text = include_str!("../tests/upstream/expected/theme_preview.json");
        let expected: Value = serde_json::from_str(text).expect("the expected names");
        let cases = expected["variants"].as_array().expect("variants");
        assert!(cases.len() > 5);
        for case in cases {
            let strings = |value: &Value| -> Vec<String> {
                let all = value.as_array().expect("names").iter();
                all.map(|one| one.as_str().expect("a name").to_owned())
                    .collect()
            };
            let labels = strings(&case[0]);
            let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
            assert_eq!(variant_labels(&labels), strings(&case[1]), "{labels:?}");
        }
    }

    #[test]
    fn the_circles_are_those_of_the_web_app() {
        let text = include_str!("../tests/upstream/expected/theme_preview.json");
        let expected: Value = serde_json::from_str(text).expect("the expected circles");
        let mixed = expected["mixed"].as_array().expect("mixed");
        assert!(mixed.len() > 20);
        for one in mixed {
            let mode = if one["mode"] == "dark" {
                Mode::Dark
            } else {
                Mode::Light
            };
            let canvas = one["canvas"].as_str().expect("canvas");
            assert_eq!(base(canvas, mode), one["base"], "{canvas}");
        }
        for mode in Mode::BOTH {
            let spec = spec(mode);
            let held = &expected["specs"][mode.name()];
            assert_eq!(held["baseTarget"], spec.base_target);
            assert_eq!(held["baseWeight"], spec.base_weight);
            let near = |value: &Value, got: f32| {
                assert!((value.as_f64().expect("number") - f64::from(got)).abs() < 1e-6);
            };
            near(&held["accent"]["center"][0], spec.accent_center[0]);
            near(&held["accent"]["center"][1], spec.accent_center[1]);
            near(&held["accent"]["middleOffset"], spec.accent_middle);
            near(&held["accent"]["middleOpacity"], spec.accent_middle_opacity);
            near(&held["accent"]["endOffset"], spec.accent_end);
            near(&held["action"]["center"][0], spec.action_center[0]);
            near(&held["action"]["center"][1], spec.action_center[1]);
            near(&held["action"]["startOpacity"], spec.action_opacity);
            near(&held["action"]["endOffset"], spec.action_end);
            near(&held["scale"], spec.scale);
            let standard = Colors::standard(mode);
            let held = &expected["standard"][mode.name()];
            assert_eq!(held["canvas"], standard.canvas);
            assert_eq!(held["accent"], standard.accent);
            assert_eq!(held["messageAction"], standard.action);
        }
    }
}
