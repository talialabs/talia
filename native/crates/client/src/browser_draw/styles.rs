//! The looks of a picked element, changed before it is sent: what upstream's style panel shows and
//! sets (`syncStyleControls` and the controls of `PickPreload.ts`), and what the record says of it
//! (`previewAnnotationContextRecord`). The page is not trusted: what it tells is text, cut.

use serde_json::{Value, json};

use super::truncated;

pub const FONTS: [&str; 5] = ["inherit", "system-ui", "sans-serif", "serif", "monospace"];
pub const WEIGHTS: [&str; 7] = ["300", "400", "500", "600", "700", "800", "900"];
/// Opacity goes from none to all in this many steps.
pub const OPACITY_STEPS: u8 = 20;

/// `COMPOSER_CONTEXT_PREVIEW_STYLE_CHANGES_MAX`.
const CHANGES_MOST: usize = 200;
const SHORT_MOST: usize = 2_048;
const STYLES_MOST: usize = 8_000;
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

/// Puts the changes the page told of into the record, after its elements are in it: the lines a
/// person reads and each change by itself (`previewAnnotationContextRecord`).
pub fn put(record: &mut Value, told: &Value) {
    let mut lines = Vec::new();
    let mut details = Vec::new();
    for change in told.as_array().into_iter().flatten() {
        let word = |name: &str| change[name].as_str().unwrap_or_default();
        let (target, property, value) = (word("targetId"), word("property"), word("value"));
        if target.is_empty() || property.is_empty() {
            continue;
        }
        let previous = word("previousValue");
        // The element's selector as the record holds it, which has no token of a file.
        let at = (record["elementIds"].as_array())
            .and_then(|ids| ids.iter().position(|id| id == target));
        let selector = at.map_or(Value::Null, |at| record["elements"][at]["selector"].clone());
        let before = if previous.is_empty() {
            "(unset)"
        } else {
            previous
        };
        lines.push(Value::from(truncated(
            &format!("{property}: {before} → {value}"),
            SHORT_MOST,
        )));
        details.push(json!({
            "targetId": truncated(target, SHORT_MOST),
            "selector": selector,
            "property": truncated(property, SHORT_MOST),
            "previousValue": truncated(previous, STYLES_MOST),
            "value": truncated(value, STYLES_MOST),
        }));
        if details.len() == CHANGES_MOST {
            break;
        }
    }
    record["styleChanges"] = lines.into();
    record["styleChangeDetails"] = details.into();
}

#[cfg(test)]
mod tests {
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
                let said = match field {
                    Field::Font => &made.font,
                    Field::FontSize => &made.font_size,
                    Field::Weight => &made.weight,
                    Field::LineHeight => &made.line_height,
                    Field::TextColor => &made.text_color,
                    Field::Background => &made.background,
                    Field::Opacity => &made.opacity,
                    Field::Radius => &made.radius,
                    Field::BorderColor => &made.border_color,
                    Field::BorderWidth => &made.border_width,
                    Field::Width => &made.width,
                    Field::Height => &made.height,
                    Field::Padding => &made.padding,
                    Field::Margin => &made.margin,
                    Field::Gap => &made.gap,
                };
                assert_eq!(controls[label], said.as_str(), "{label}: {case}");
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
    fn the_record_says_the_changes_as_upstreams_does() {
        for case in recorded()["records"].as_array().expect("cases") {
            let mut record = case["record"].clone();
            put(&mut record, &case["changes"]);
            assert_eq!(record["styleChanges"], case["styleChanges"], "{case}");
            assert_eq!(
                record["styleChangeDetails"], case["styleChangeDetails"],
                "{case}"
            );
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
