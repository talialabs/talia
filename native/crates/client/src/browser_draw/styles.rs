//! The looks of a picked element, changed before it is sent: what upstream's style panel shows and
//! sets (`syncStyleControls` and the controls of `PickPreload.ts`). The page is not trusted: what
//! it tells is text, cut.

use serde_json::Value;

use super::truncated;

pub const FONTS: [&str; 5] = ["inherit", "system-ui", "sans-serif", "serif", "monospace"];
pub const WEIGHTS: [&str; 7] = ["300", "400", "500", "600", "700", "800", "900"];
/// Opacity goes from none to all in this many steps.
pub const OPACITY_STEPS: u8 = 20;

/// How much of one value of the page a field takes.
const FIELD_MOST: usize = 200;

/// A control of the panel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Field {
    Font,
    FontSize,
    Weight,
    LineHeight,
    TextColor,
    Background,
    Opacity,
    Radius,
    BorderColor,
    BorderWidth,
    Width,
    Height,
    Padding,
    Margin,
    Gap,
}

/// What the panel's controls say of an element.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Shown {
    pub font: String,
    pub font_size: String,
    pub weight: String,
    pub line_height: String,
    pub text_color: String,
    pub background: String,
    pub border_color: String,
    pub opacity: String,
    pub radius: String,
    pub border_width: String,
    pub width: String,
    pub height: String,
    pub padding: String,
    pub margin: String,
    pub gap: String,
    /// Width by height, which a held ratio keeps.
    pub aspect: f64,
}

impl Shown {
    /// What a control says.
    #[must_use]
    pub fn get(&self, field: Field) -> &str {
        match field {
            Field::Font => &self.font,
            Field::FontSize => &self.font_size,
            Field::Weight => &self.weight,
            Field::LineHeight => &self.line_height,
            Field::TextColor => &self.text_color,
            Field::Background => &self.background,
            Field::Opacity => &self.opacity,
            Field::Radius => &self.radius,
            Field::BorderColor => &self.border_color,
            Field::BorderWidth => &self.border_width,
            Field::Width => &self.width,
            Field::Height => &self.height,
            Field::Padding => &self.padding,
            Field::Margin => &self.margin,
            Field::Gap => &self.gap,
        }
    }
}

/// What setting a control does.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Set {
    /// The CSS properties and their values, in the order they are set.
    pub properties: Vec<(&'static str, String)>,
    /// With the ratio held, what the other side now says.
    pub other: Option<(Field, String)>,
}

/// JavaScript's `Math.round`.
fn round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// JavaScript's `parseFloat`: the number a text begins with.
fn leading(text: &str) -> Option<f64> {
    let text = text.trim_start();
    let end = text
        .find(|c: char| !(c.is_ascii_digit() || "+-.eE".contains(c)))
        .unwrap_or(text.len());
    (1..=end)
        .rev()
        .find_map(|end| text[..end].parse::<f64>().ok())
        .filter(|value| value.is_finite())
}

/// What the page told of the first selected element (`looks` in `pick_element.js`), as the
/// controls show it; none where it told nothing.
#[must_use]
pub fn shown(looks: &Value) -> Option<Shown> {
    looks.as_object()?;
    let word = |name: &str| truncated(looks[name].as_str().unwrap_or_default(), FIELD_MOST);
    let side = |name: &str| looks[name].as_f64().filter(|one| one.is_finite());
    let (width, height) = (side("rectWidth")?, side("rectHeight")?);
    // `Math.round(parseFloat(value)) || other`: nothing and zero are the other.
    let pixels = |name: &str, other: f64| {
        let value = leading(&word(name)).filter(|one| *one != 0.0);
        round(value.unwrap_or(other)).to_string()
    };
    let family = word("font-family");
    let weight = word("font-weight");
    let plain = !weight.is_empty() && weight.bytes().all(|b| b.is_ascii_digit());
    let gap = word("gap");
    Some(Shown {
        font: if FONTS.contains(&family.as_str()) {
            family
        } else {
            "inherit".to_owned()
        },
        font_size: pixels("font-size", 16.0),
        weight: if plain { weight } else { "400".to_owned() },
        line_height: word("line-height"),
        text_color: word("color"),
        background: word("background-color"),
        border_color: word("border-color"),
        opacity: word("opacity"),
        radius: pixels("border-radius", 0.0),
        border_width: pixels("border-width", 0.0),
        width: round(width).to_string(),
        height: round(height).to_string(),
        padding: word("padding"),
        margin: word("margin"),
        gap: if gap == "normal" {
            "0px".to_owned()
        } else {
            gap
        },
        aspect: if height > 0.0 { width / height } else { 1.0 },
    })
}

/// What a browser's number field holds for what was typed: the text where it is a number, else
/// nothing.
#[must_use]
pub fn number(typed: &str) -> Option<&str> {
    let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let rest = typed.strip_prefix('-').unwrap_or(typed);
    let (mantissa, exponent) = match rest.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (rest, None),
    };
    let mantissa_is = match mantissa.split_once('.') {
        Some((whole, part)) => (whole.is_empty() || digits(whole)) && digits(part),
        None => digits(mantissa),
    };
    let exponent_is = exponent.is_none_or(|e| digits(e.strip_prefix(['+', '-']).unwrap_or(e)));
    (mantissa_is && exponent_is && typed.parse::<f64>().is_ok_and(f64::is_finite)).then_some(typed)
}

/// What a control that was set to `value` does. `held` is the ratio of the sides where it is held.
/// A value the control does not take does nothing.
#[must_use]
pub fn sets(field: Field, value: &str, held: Option<f64>) -> Set {
    let one = |property: &'static str, value: String| Set {
        properties: vec![(property, value)],
        other: None,
    };
    let words = |property| {
        let value = value.trim();
        if value.is_empty() {
            Set::default()
        } else {
            one(property, value.to_owned())
        }
    };
    let pixels = |property| match number(value) {
        Some(value) => one(property, format!("{value}px")),
        None => Set::default(),
    };
    match field {
        Field::Font => words("font-family"),
        Field::FontSize => pixels("font-size"),
        Field::Weight => words("font-weight"),
        Field::LineHeight => words("line-height"),
        Field::TextColor => words("color"),
        Field::Background => words("background-color"),
        Field::Opacity => words("opacity"),
        Field::Radius => pixels("border-radius"),
        Field::BorderColor => words("border-color"),
        Field::BorderWidth => match number(value) {
            Some(value) => Set {
                properties: vec![
                    ("border-style", "solid".to_owned()),
                    ("border-width", format!("{value}px")),
                ],
                other: None,
            },
            None => Set::default(),
        },
        Field::Width | Field::Height => {
            let Some(side) = number(value)
                .and_then(|value| value.parse::<f64>().ok())
                .filter(|side| *side > 0.0)
            else {
                return Set::default();
            };
            let wide = field == Field::Width;
            let (own, other) = if wide {
                ("width", "height")
            } else {
                ("height", "width")
            };
            let mut set = one(own, format!("{side}px"));
            if let Some(ratio) = held.filter(|ratio| *ratio > 0.0) {
                let across = round(if wide { side / ratio } else { side * ratio }).max(1.0);
                set.properties.push((other, format!("{across}px")));
                let field = if wide { Field::Height } else { Field::Width };
                set.other = Some((field, across.to_string()));
            }
            set
        }
        Field::Padding => words("padding"),
        Field::Margin => words("margin"),
        Field::Gap => words("gap"),
    }
}

/// A colour in the words a page tells it in, or a person types as numbers: its sRGB channels and
/// its alpha. None for other words (a colour's name, `lab()`): the page says what those come to.
#[must_use]
pub fn colour(words: &str) -> Option<([u8; 3], f64)> {
    let words = words.trim().to_ascii_lowercase();
    if words == "transparent" {
        return Some(([0; 3], 0.0));
    }
    if let Some(digits) = words.strip_prefix('#') {
        return hex(digits);
    }
    let (function, inside) = words.strip_suffix(')')?.split_once('(')?;
    let mut parts = (inside.split(|c: char| c.is_whitespace() || c == ',' || c == '/'))
        .filter(|part| !part.is_empty());
    if function == "color" && parts.next() != Some("srgb") {
        return None;
    }
    let parts: Vec<&str> = parts.collect();
    let (&[first, second, third], alpha) = parts.split_first_chunk::<3>()?;
    let alpha = match alpha {
        [] => 1.0,
        [alpha] => part(alpha, 1.0)?,
        _ => return None,
    };
    let channels = match function {
        "rgb" | "rgba" => [
            part(first, 255.0)? / 255.0,
            part(second, 255.0)? / 255.0,
            part(third, 255.0)? / 255.0,
        ],
        "color" => [part(first, 1.0)?, part(second, 1.0)?, part(third, 1.0)?],
        "oklab" => from_oklab(part(first, 1.0)?, part(second, 0.4)?, part(third, 0.4)?),
        "oklch" => {
            let chroma = part(second, 0.4)?;
            let hue = part(third.strip_suffix("deg").unwrap_or(third), 360.0)?.to_radians();
            from_oklab(part(first, 1.0)?, chroma * hue.cos(), chroma * hue.sin())
        }
        _ => return None,
    };
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "held to a byte"
    )]
    let channels = channels.map(|channel| round(channel.clamp(0.0, 1.0) * 255.0) as u8);
    Some((channels, alpha.clamp(0.0, 1.0)))
}

/// One part of a colour function: a number, a percentage of `whole`, or `none`.
fn part(word: &str, whole: f64) -> Option<f64> {
    if word == "none" {
        return Some(0.0);
    }
    let value = match word.strip_suffix('%') {
        Some(percent) => number(percent)?.parse::<f64>().ok()? / 100.0 * whole,
        None => number(word)?.parse().ok()?,
    };
    Some(value)
}

/// `#rgb`, `#rgba`, `#rrggbb` and `#rrggbbaa`, without the `#`.
fn hex(digits: &str) -> Option<([u8; 3], f64)> {
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let wide: String = match digits.len() {
        3 | 4 => digits.chars().flat_map(|c| [c, c]).collect(),
        6 | 8 => digits.to_owned(),
        _ => return None,
    };
    let byte = |at: usize| u8::from_str_radix(wide.get(at..at + 2)?, 16).ok();
    let alpha = byte(6).map_or(1.0, |alpha| f64::from(alpha) / 255.0);
    Some(([byte(0)?, byte(2)?, byte(4)?], alpha))
}

/// `Oklab` to sRGB, by the matrices of CSS Color 4.
fn from_oklab(light: f64, a: f64, b: f64) -> [f64; 3] {
    let long = (light + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powi(3);
    let medium = (light - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powi(3);
    let short = (light - 0.089_484_177_5 * a - 1.291_485_548 * b).powi(3);
    let linear = [
        4.076_741_662_1 * long - 3.307_711_591_3 * medium + 0.230_969_929_2 * short,
        -1.268_438_004_6 * long + 2.609_757_401_1 * medium - 0.341_319_396_5 * short,
        -0.004_196_086_3 * long - 0.703_418_614_7 * medium + 1.707_614_701 * short,
    ];
    linear.map(|one| {
        if one <= 0.003_130_8 {
            12.92 * one
        } else {
            1.055 * one.powf(1.0 / 2.4) - 0.055
        }
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const FIELDS: [(&str, Field); 15] = [
        ("Font", Field::Font),
        ("Font size", Field::FontSize),
        ("Font weight", Field::Weight),
        ("Line height", Field::LineHeight),
        ("Text color", Field::TextColor),
        ("Background", Field::Background),
        ("Opacity", Field::Opacity),
        ("Radius", Field::Radius),
        ("Border color", Field::BorderColor),
        ("Border width", Field::BorderWidth),
        ("Width", Field::Width),
        ("Height", Field::Height),
        ("Padding", Field::Padding),
        ("Margin", Field::Margin),
        ("Gap", Field::Gap),
    ];

    fn recorded() -> Value {
        let recorded = include_str!("../../tests/upstream/expected/browser_styles.json");
        serde_json::from_str(recorded).expect("recorded")
    }

    /// Upstream's own answers: `tests/upstream/browser_styles.mjs`.
    #[test]
    fn the_controls_show_and_set_what_upstreams_do() {
        let recorded = recorded();
        for case in recorded["shown"].as_array().expect("cases") {
            let made = shown(&case["looks"]).expect("looks");
            let controls = &case["controls"];
            for (label, field) in FIELDS {
                assert_eq!(controls[label], made.get(field), "{label}: {case}");
            }
        }
        for case in recorded["sets"].as_array().expect("cases") {
            let label = case["field"].as_str().expect("a field");
            let field = FIELDS.iter().find(|(name, _)| *name == label);
            let (_, field) = field.expect("a known field");
            let held = case["held"].as_bool().filter(|held| *held);
            let ratio = held.and(case["aspect"].as_f64());
            let value = case["value"].as_str().expect("a value");
            let made = sets(*field, value, ratio);
            let properties: Vec<Value> = (made.properties.iter())
                .map(|(property, value)| json!([property, value]))
                .collect();
            assert_eq!(Value::from(properties), case["properties"], "{case}");
            let other = made.other.map(|(_, value)| value);
            assert_eq!(other.as_deref(), case["other"].as_str(), "{case}");
        }
    }

    #[test]
    fn a_pages_colours_are_read_as_it_shows_them() {
        let read = |words: &str| colour(words).map(|(rgb, alpha)| (rgb, (alpha * 100.0).round()));
        for (words, rgb, alpha) in [
            ("rgb(255, 255, 255)", [255, 255, 255], 100.0),
            ("rgba(37, 99, 235, 0.5)", [37, 99, 235], 50.0),
            ("rgba(0, 0, 0, 0)", [0, 0, 0], 0.0),
            ("rgb(1 2 3 / 25%)", [1, 2, 3], 25.0),
            ("#2563EB", [37, 99, 235], 100.0),
            ("#fa0", [255, 170, 0], 100.0),
            ("transparent", [0, 0, 0], 0.0),
            ("color(srgb 1 0.5 0 / 0.5)", [255, 128, 0], 50.0),
            // Tailwind's blue 500.
            ("oklch(0.623 0.214 259.815)", [43, 127, 255], 100.0),
            ("oklab(1 0 0)", [255, 255, 255], 100.0),
        ] {
            assert_eq!(read(words), Some((rgb, alpha)), "{words}");
        }
        // Words the page has to say the meaning of, and more than one colour.
        for words in [
            "red",
            "lab(50% 40 30)",
            "color(display-p3 1 0 0)",
            "rgb(0, 0, 0) rgb(1, 1, 1)",
            "rgb(0, 0)",
            "#12",
            "",
        ] {
            assert_eq!(colour(words), None, "{words:?}");
        }
    }

    #[test]
    fn a_number_field_takes_only_a_number() {
        for good in ["0", "-3", "1.5", ".5", "1e3", "2E-2"] {
            assert_eq!(number(good), Some(good), "{good}");
        }
        for bad in [
            "", "1.", "+1", " 1", "1 ", "px", "1px", "e3", "1e", "NaN", "inf",
        ] {
            assert_eq!(number(bad), None, "{bad:?}");
        }
    }
}
