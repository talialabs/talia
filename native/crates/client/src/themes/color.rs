//! Literal CSS colours as the web app reads and writes them (`themeColors.ts`, which parses with
//! culori): what a theme file may hold, the `oklch()` it is kept as, and the sRGB it is drawn in.
//!
//! Of `color()`'s profiles culori's own `--hsv`, `--lab-d65` and `--lch-d65` are not read.

use crate::usage::format::fixed;

mod spaces;

/// A colour as a theme keeps it: lightness, chroma, hue and opacity.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklch {
    pub l: f64,
    pub c: f64,
    pub h: f64,
    pub alpha: f64,
}

/// An sRGB colour with channels of 0 to 255, not yet rounded.
pub type Rgb = [f64; 3];

/// No colour is written longer than this; a longer string is not looked at.
const LONGEST: usize = 200;

/// A value of a colour function: a number, a percentage, an angle in degrees, or `none`.
#[derive(Clone, Copy)]
enum Value {
    Number(f64),
    Percent(f64),
    Angle(f64),
    Missing,
}

/// What a text says before it is brought to `oklch`.
enum Read {
    Rgb([Option<f64>; 3], f64),
    Oklab([f64; 3], f64),
    Oklch(Oklch),
}

/// The colour a text names, if it is a literal CSS colour.
#[must_use]
pub fn parse(input: &str) -> Option<Oklch> {
    let text = input.trim();
    if text.len() > LONGEST {
        return None;
    }
    let read = hex(text)
        .or_else(|| named(text))
        .or_else(|| legacy(text))
        .or_else(|| modern(text))
        .or_else(|| profile(text))?;
    let mut color = match read {
        Read::Rgb(rgb, alpha) => from_rgb(rgb, alpha),
        Read::Oklab([l, a, b], alpha) => from_oklab(l, a, b, alpha),
        Read::Oklch(color) => color,
    };
    // `/ none` is no opacity, not an absent one.
    if ends_in_no_alpha(text) {
        color.alpha = 0.0;
    }
    [color.l, color.c, color.h, color.alpha]
        .iter()
        .all(|one| one.is_finite())
        .then(|| Oklch {
            l: color.l.clamp(0.0, 1.0),
            c: color.c.max(0.0),
            h: color.h,
            alpha: color.alpha.clamp(0.0, 1.0),
        })
}

fn ends_in_no_alpha(text: &str) -> bool {
    let Some(inner) = text.strip_suffix(')') else {
        return false;
    };
    let inner = inner.trim_end().to_ascii_lowercase();
    let none = inner.strip_suffix("none");
    none.is_some_and(|before| before.trim_end().ends_with('/'))
}

fn hex(text: &str) -> Option<Read> {
    let digits = text.strip_prefix('#').unwrap_or(text);
    if !digits.bytes().all(|one| one.is_ascii_hexdigit()) {
        return None;
    }
    let value = u32::from_str_radix(digits, 16).ok()?;
    let at = |shift: u32, mask: u32| f64::from((value >> shift) & mask);
    let (channels, alpha) = match digits.len() {
        3 => (
            [at(8, 15), at(4, 15), at(0, 15)].map(|one| one * 17.0),
            None,
        ),
        4 => (
            [at(12, 15), at(8, 15), at(4, 15)].map(|one| one * 17.0),
            Some(at(0, 15) * 17.0),
        ),
        6 => ([at(16, 255), at(8, 255), at(0, 255)], None),
        8 => ([at(24, 255), at(16, 255), at(8, 255)], Some(at(0, 255))),
        _ => return None,
    };
    let rgb = channels.map(|one| Some(one / 255.0));
    Some(Read::Rgb(rgb, alpha.map_or(1.0, |one| one / 255.0)))
}

fn named(text: &str) -> Option<Read> {
    if text == "transparent" {
        return Some(Read::Rgb([Some(0.0); 3], 0.0));
    }
    let name = text.to_ascii_lowercase();
    let found = NAMED.binary_search_by_key(&name.as_str(), |(one, _)| one);
    let value = NAMED[found.ok()?].1;
    let at = |shift: u32| Some(f64::from((value >> shift) & 255) / 255.0);
    Some(Read::Rgb([at(16), at(8), at(0)], 1.0))
}

/// `rgb(1, 2, 3)` and `hsl(1, 2%, 3%)`, with commas.
fn legacy(text: &str) -> Option<Read> {
    let (name, rest) = text.split_once('(')?;
    let inner = rest.strip_suffix(')')?;
    let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
    if !(3..=4).contains(&parts.len()) {
        return None;
    }
    let value = |part: &str| {
        let (value, used) = number(part)?;
        (used == part.len()).then_some(value)
    };
    let values: Vec<Value> = parts
        .iter()
        .map(|part| value(part))
        .collect::<Option<_>>()?;
    let alpha = match values.get(3) {
        None => 1.0,
        Some(Value::Number(one)) => one.clamp(0.0, 1.0),
        Some(Value::Percent(one)) => (one / 100.0).clamp(0.0, 1.0),
        Some(_) => return None,
    };
    match name {
        "rgb" | "rgba" => {
            let numbers = values[..3].iter().map(|one| match one {
                Value::Number(one) => Some((false, one / 255.0)),
                Value::Percent(one) => Some((true, one / 100.0)),
                _ => None,
            });
            let numbers: Vec<(bool, f64)> = numbers.collect::<Option<_>>()?;
            // All numbers or all percentages.
            numbers
                .iter()
                .all(|one| one.0 == numbers[0].0)
                .then(|| Read::Rgb([0, 1, 2].map(|at| Some(numbers[at].1)), alpha))
        }
        "hsl" | "hsla" => {
            let hue = match values[0] {
                Value::Number(one) | Value::Angle(one) => one,
                _ => return None,
            };
            let (Value::Percent(s), Value::Percent(l)) = (values[1], values[2]) else {
                return None;
            };
            let (s, l) = ((s / 100.0).clamp(0.0, 1.0), (l / 100.0).clamp(0.0, 1.0));
            Some(Read::Rgb(from_hsl(hue, s, l).map(Some), alpha))
        }
        _ => None,
    }
}

/// The number a text starts with, its unit, and how much of the text that was.
fn number(text: &str) -> Option<(Value, usize)> {
    let bytes = text.as_bytes();
    let digits = |from: usize| {
        let more = bytes[from.min(bytes.len())..].iter();
        from + more.take_while(|one| one.is_ascii_digit()).count()
    };
    let signed = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let mut end = digits(signed);
    if bytes.get(end) == Some(&b'.') && bytes.get(end + 1).is_some_and(u8::is_ascii_digit) {
        end = digits(end + 1);
    }
    if !bytes[signed..end].iter().any(u8::is_ascii_digit) {
        return None;
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(bytes.get(end + 1), Some(b'+' | b'-')));
        if bytes.get(end + 1 + sign).is_some_and(u8::is_ascii_digit) {
            end = digits(end + 1 + sign);
        }
    }
    let value: f64 = text[..end].parse().ok()?;
    let rest = &text[end..];
    if rest.starts_with('%') {
        return Some((Value::Percent(value), end + 1));
    }
    let unit: String = rest
        .chars()
        .take_while(|one| one.is_alphanumeric() || *one == '_' || *one == '-' || !one.is_ascii())
        .collect();
    let degrees = match unit.as_str() {
        "" => return Some((Value::Number(value), end)),
        "deg" => 1.0,
        "rad" => 180.0 / std::f64::consts::PI,
        "grad" => 9.0 / 10.0,
        "turn" => 360.0,
        // A unit starting with a digit is the next number.
        _ if unit.starts_with(|one: char| one.is_ascii_digit()) => {
            return Some((Value::Number(value), end));
        }
        _ => return None,
    };
    Some((Value::Angle(value * degrees), end + unit.len()))
}

const SPACE: [char; 3] = [' ', '\n', '\t'];

/// The name and the values of `name(a b c / d)`. The closing bracket may be left out.
fn function(text: &str) -> Option<(&str, [Value; 3], Value)> {
    let (name, rest) = text.split_once('(')?;
    if !name.bytes().all(|one| one.is_ascii_alphabetic()) {
        return None;
    }
    let (values, alpha) = arguments(rest)?;
    Some((name, values, alpha))
}

/// Three values and an opacity, up to the closing bracket.
fn arguments(mut rest: &str) -> Option<([Value; 3], Value)> {
    let mut values = Vec::new();
    let mut alpha = None;
    loop {
        rest = rest.trim_start_matches(SPACE);
        if rest.is_empty() {
            break;
        }
        if let Some(after) = rest.strip_prefix(')') {
            if !after.trim_start_matches(SPACE).is_empty() {
                return None;
            }
            break;
        }
        // Nothing comes after the opacity, and nothing after the fourth value.
        if alpha.is_some() || values.len() > 3 {
            return None;
        }
        let slash = rest.strip_prefix('/');
        let part = slash.unwrap_or(rest).trim_start_matches(SPACE);
        let (value, used) = if let Some(used) = part.strip_prefix("none") {
            if used.starts_with(|one: char| one.is_ascii_alphanumeric() || one == '-') {
                return None;
            }
            (Value::Missing, 4)
        } else {
            number(part)?
        };
        if slash.is_some() {
            if matches!(value, Value::Angle(_)) {
                return None;
            }
            alpha = Some(value);
        } else {
            values.push(value);
        }
        rest = &part[used..];
    }
    let values: [Value; 3] = values.try_into().ok()?;
    Some((values, alpha.unwrap_or(Value::Missing)))
}

fn opacity(alpha: Value) -> f64 {
    match alpha {
        Value::Number(one) => one.clamp(0.0, 1.0),
        Value::Percent(one) => (one / 100.0).clamp(0.0, 1.0),
        _ => 1.0,
    }
}

/// `color(display-p3 1 0.5 0)`: a colour of another space, as sRGB (which it may lie outside).
fn profile(text: &str) -> Option<Read> {
    let rest = text.strip_prefix("color(")?.trim_start_matches(SPACE);
    let name_of = |one: char| one.is_ascii_alphanumeric() || one == '-' || one == '_';
    let end = rest.find(|one| !name_of(one)).unwrap_or(rest.len());
    let (space, rest) = rest.split_at(end);
    let (values, alpha) = arguments(rest)?;
    let mut given = [None; 3];
    for (into, value) in given.iter_mut().zip(values) {
        *into = match value {
            Value::Number(one) => Some(one),
            Value::Percent(one) => Some(one / 100.0),
            Value::Missing => None,
            Value::Angle(_) => return None,
        };
    }
    let all = given.map(|one| one.unwrap_or(0.0));
    let rgb = match space {
        "srgb" => given,
        "srgb-linear" => encoded_rgb(all).map(Some),
        "display-p3" => from_xyz65(spaces::p3(all)).map(Some),
        "a98-rgb" => from_xyz65(spaces::a98(all)).map(Some),
        "rec2020" => from_xyz65(spaces::rec2020(all)).map(Some),
        "prophoto-rgb" => from_xyz50(spaces::prophoto(all)).map(Some),
        "xyz" | "xyz-d65" => from_xyz65(all).map(Some),
        "xyz-d50" => from_xyz50(all).map(Some),
        _ => return None,
    };
    Some(Read::Rgb(rgb, opacity(alpha)))
}

/// The forms with spaces: `rgb()`, `hsl()`, `hwb()`, `lab()`, `lch()`, `oklab()`, `oklch()`.
fn modern(text: &str) -> Option<Read> {
    let (name, [a, b, c], alpha) = function(text)?;
    let alpha = opacity(alpha);
    // A number as it is, a percentage of `whole`; `none` is absent.
    let scaled = |value: Value, whole: f64| match value {
        Value::Number(one) => Some(Some(one)),
        Value::Percent(one) => Some(Some(one * whole / 100.0)),
        Value::Missing => Some(None),
        Value::Angle(_) => None,
    };
    let hue = |value: Value| match value {
        Value::Number(one) | Value::Angle(one) => Some(one),
        Value::Missing => Some(0.0),
        Value::Percent(_) => None,
    };
    // A share of a hundred, however it is written.
    let share = |value: Value| match value {
        Value::Number(one) | Value::Percent(one) => Some(one / 100.0),
        Value::Missing => Some(0.0),
        Value::Angle(_) => None,
    };
    match name {
        "rgb" | "rgba" => {
            let channel = |value: Value| match value {
                Value::Number(one) => Some(Some(one / 255.0)),
                Value::Percent(one) => Some(Some(one / 100.0)),
                Value::Missing => Some(None),
                Value::Angle(_) => None,
            };
            Some(Read::Rgb([channel(a)?, channel(b)?, channel(c)?], alpha))
        }
        "hsl" | "hsla" => {
            let rgb = from_hsl(hue(a)?, share(b)?, share(c)?);
            Some(Read::Rgb(rgb.map(Some), alpha))
        }
        "hwb" => {
            let rgb = from_hwb(hue(a)?, share(b)?, share(c)?);
            Some(Read::Rgb(rgb.map(Some), alpha))
        }
        "lab" => {
            // A number and a percentage of the lightness are the same.
            let l = match a {
                Value::Number(one) | Value::Percent(one) => one.clamp(0.0, 100.0),
                Value::Missing => 0.0,
                Value::Angle(_) => return None,
            };
            let a = scaled(b, 125.0)?.unwrap_or(0.0);
            let b = scaled(c, 125.0)?.unwrap_or(0.0);
            Some(Read::Rgb(from_lab(l, a, b).map(Some), alpha))
        }
        "lch" => {
            let l = match a {
                Value::Number(one) | Value::Percent(one) => one.clamp(0.0, 100.0),
                Value::Missing => 0.0,
                Value::Angle(_) => return None,
            };
            // culori takes an angle here for a percentage.
            let chroma = match b {
                Value::Number(one) => one,
                Value::Percent(one) | Value::Angle(one) => one * 150.0 / 100.0,
                Value::Missing => 0.0,
            };
            let chroma = chroma.max(0.0);
            let turn = hue(c)? / 180.0 * std::f64::consts::PI;
            let (a, b) = if chroma == 0.0 {
                (0.0, 0.0)
            } else {
                (chroma * turn.cos(), chroma * turn.sin())
            };
            Some(Read::Rgb(from_lab(l, a, b).map(Some), alpha))
        }
        "oklab" => {
            let l = scaled(a, 1.0)?.unwrap_or(0.0).clamp(0.0, 1.0);
            let a = scaled(b, 0.4)?.unwrap_or(0.0);
            let b = scaled(c, 0.4)?.unwrap_or(0.0);
            Some(Read::Oklab([l, a, b], alpha))
        }
        "oklch" => Some(Read::Oklch(Oklch {
            l: scaled(a, 1.0)?.unwrap_or(0.0).clamp(0.0, 1.0),
            c: scaled(b, 0.4)?.unwrap_or(0.0).max(0.0),
            h: hue(c)?,
            alpha,
        })),
        _ => None,
    }
}

fn from_hsl(h: f64, s: f64, l: f64) -> [f64; 3] {
    let h = h.rem_euclid(360.0);
    let high = l + s * if l < 0.5 { l } else { 1.0 - l };
    let middle = high - (high - l) * 2.0 * (((h / 60.0) % 2.0) - 1.0).abs();
    let low = 2.0 * l - high;
    sextant(h, high, middle, low)
}

fn from_hwb(h: f64, mut w: f64, mut b: f64) -> [f64; 3] {
    if w + b > 1.0 {
        let sum = w + b;
        w /= sum;
        b /= sum;
    }
    let h = h.rem_euclid(360.0);
    let v = 1.0 - b;
    let s = if b == 1.0 { 1.0 } else { 1.0 - w / (1.0 - b) };
    let f = (((h / 60.0) % 2.0) - 1.0).abs();
    sextant(h, v, v * (1.0 - s * f), v * (1.0 - s))
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a hue of 0 to 360"
)]
fn sextant(h: f64, high: f64, middle: f64, low: f64) -> [f64; 3] {
    match (h / 60.0).floor() as u8 {
        0 => [high, middle, low],
        1 => [middle, high, low],
        2 => [low, high, middle],
        3 => [low, middle, high],
        4 => [middle, low, high],
        _ => [high, low, middle],
    }
}

/// culori's curve of sRGB, from linear light; a channel outside 0 to 1 keeps its sign.
fn encoded_rgb(linear: [f64; 3]) -> [f64; 3] {
    linear.map(|c| {
        if c.abs() > 0.003_130_8 {
            c.signum() * (1.055 * c.abs().powf(1.0 / 2.4) - 0.055)
        } else {
            c * 12.92
        }
    })
}

fn times(matrix: [[f64; 3]; 3], [x, y, z]: [f64; 3]) -> [f64; 3] {
    matrix.map(|[a, b, c]| a * x + b * y + c * z)
}

fn from_xyz65(xyz: [f64; 3]) -> [f64; 3] {
    encoded_rgb(times(spaces::XYZ65_TO_LINEAR, xyz))
}

fn from_xyz50(xyz: [f64; 3]) -> [f64; 3] {
    encoded_rgb(times(spaces::XYZ50_TO_LINEAR, xyz))
}

fn from_lab(l: f64, a: f64, b: f64) -> [f64; 3] {
    let k = 29.0_f64.powi(3) / 3.0_f64.powi(3);
    let e = 6.0_f64.powi(3) / 29.0_f64.powi(3);
    let curve = |v: f64| {
        let cube = v.powi(3);
        if cube > e {
            cube
        } else {
            (116.0 * v - 16.0) / k
        }
    };
    let fy = (l + 16.0) / 116.0;
    let fx = a / 500.0 + fy;
    let fz = fy - b / 200.0;
    // The white of D50.
    let (x, z) = (0.3457 / 0.3585, (1.0 - 0.3457 - 0.3585) / 0.3585);
    from_xyz50([curve(fx) * x, curve(fy), curve(fz) * z])
}

/// culori's way from sRGB of 0 to 1.
fn from_rgb([r, g, b]: [Option<f64>; 3], alpha: f64) -> Oklch {
    let linear = |channel: Option<f64>| {
        let c = channel.unwrap_or(0.0);
        if c.abs() <= 0.04045 {
            c / 12.92
        } else {
            c.signum() * ((c.abs() + 0.055) / 1.055).powf(2.4)
        }
    };
    let grey = r == g && g == b;
    let (r, g, b) = (linear(r), linear(g), linear(b));
    let long =
        (0.412_221_469_470_763 * r + 0.536_332_537_261_734_8 * g + 0.051_445_993_267_502_2 * b)
            .cbrt();
    let medium =
        (0.211_903_495_817_825_2 * r + 0.680_699_550_645_234_4 * g + 0.107_396_953_536_940_6 * b)
            .cbrt();
    let short =
        (0.088_302_459_190_056_4 * r + 0.281_718_839_136_121_5 * g + 0.629_978_701_673_822_2 * b)
            .cbrt();
    let l = 0.210_454_268_309_314 * long + 0.793_617_774_702_305_4 * medium
        - 0.004_072_043_011_619_3 * short;
    let mut a = 1.977_998_532_431_168_4 * long - 2.428_592_242_048_58 * medium
        + 0.450_593_709_617_411 * short;
    let mut bb = 0.025_904_042_465_547_8 * long + 0.782_771_712_457_529_6 * medium
        - 0.808_675_754_923_077_4 * short;
    if grey {
        a = 0.0;
        bb = 0.0;
    }
    from_oklab(l, a, bb, alpha)
}

fn from_oklab(l: f64, a: f64, b: f64, alpha: f64) -> Oklch {
    let c = (a * a + b * b).sqrt();
    let h = if c == 0.0 {
        0.0
    } else {
        (b.atan2(a) * 180.0 / std::f64::consts::PI).rem_euclid(360.0)
    };
    Oklch { l, c, h, alpha }
}

/// `formatThemeColorNumber`: so many places, without the noughts at the end.
fn written(value: f64, places: usize) -> String {
    let tiny = 0.5 * 0.1_f64.powi(i32::try_from(places).unwrap_or(6));
    let value = if value.abs() < tiny { 0.0 } else { value };
    let mut text = fixed(value, places, false);
    if text.contains('.') {
        text.truncate(text.trim_end_matches('0').trim_end_matches('.').len());
    }
    text
}

/// The `oklch()` a theme keeps.
#[must_use]
pub fn format(color: Oklch) -> String {
    let hue = if color.c < 0.000_000_5 {
        0.0
    } else {
        ((color.h % 360.0) + 360.0) % 360.0
    };
    let body = format!(
        "{} {} {}",
        written(color.l, 6),
        written(color.c, 6),
        written(hue, 3)
    );
    if color.alpha < 1.0 {
        format!("oklch({body} / {})", written(color.alpha, 4))
    } else {
        format!("oklch({body})")
    }
}

/// `toCanonicalThemeColor`.
#[must_use]
pub fn canonical(input: &str) -> Option<String> {
    parse(input).map(format)
}

fn unclamped(color: Oklch) -> [f64; 3] {
    let turn = color.h * std::f64::consts::PI / 180.0;
    let a = color.c * turn.cos();
    let b = color.c * turn.sin();
    let l = (color.l + 0.396_337_777_4 * a + 0.215_803_757_3 * b).powf(3.0);
    let m = (color.l - 0.105_561_345_8 * a - 0.063_854_172_8 * b).powf(3.0);
    let s = (color.l - 0.089_484_177_5 * a - 1.291_485_548 * b).powf(3.0);
    [
        4.076_741_662_1 * l - 3.307_711_591_3 * m + 0.230_969_929_2 * s,
        -1.268_438_004_6 * l + 2.609_757_401_1 * m - 0.341_319_396_5 * s,
        -0.004_196_086_3 * l - 0.703_418_614_7 * m + 1.707_614_701 * s,
    ]
}

/// The colour with as much chroma as sRGB has for it.
#[must_use]
pub fn in_gamut(color: Oklch) -> Oklch {
    let fits = |c: f64| {
        let linear = unclamped(Oklch { c, ..color });
        linear.iter().all(|one| (-0.0001..=1.0001).contains(one))
    };
    if fits(color.c) {
        return color;
    }
    let (mut low, mut high) = (0.0, color.c);
    let resolution = 0.000_001_f64;
    let steps = (color.c.max(resolution).log2() - resolution.log2())
        .ceil()
        .max(1.0);
    let mut step = 0.0;
    while step < steps {
        let mid = f64::midpoint(low, high);
        if fits(mid) {
            low = mid;
        } else {
            high = mid;
        }
        step += 1.0;
    }
    Oklch { c: low, ..color }
}

fn encoded(channel: f64) -> f64 {
    let c = if channel <= 0.003_130_8 {
        channel * 12.92
    } else {
        1.055 * channel.powf(1.0 / 2.4) - 0.055
    };
    c.clamp(0.0, 1.0) * 255.0
}

/// `themeOklchToRgb`: in gamut by giving up chroma, in whole steps of 255.
#[must_use]
pub fn to_rgb(color: Oklch) -> Rgb {
    unclamped(in_gamut(color)).map(|one| encoded(one).round())
}

/// What the screen shows of an `oklch()` a theme holds: each channel cut off at its ends, as a
/// browser does. Red, green, blue and opacity of 0 to 1.
#[must_use]
pub fn painted(color: Oklch) -> [f64; 4] {
    let [r, g, b] = unclamped(color).map(|one| encoded(one) / 255.0);
    [r, g, b, color.alpha]
}

/// `#rrggbb`, or `#rrggbbaa` where it is not opaque (`themeColorToHex`).
#[must_use]
pub fn to_hex(input: &str) -> Option<String> {
    let color = parse(input)?;
    let mut hex = rgb_hex(to_rgb(color));
    if color.alpha < 1.0 {
        hex.push_str(&format!("{:02x}", byte(color.alpha * 255.0)));
    }
    Some(hex)
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to a byte"
)]
fn byte(value: f64) -> u8 {
    value.clamp(0.0, 255.0).round() as u8
}

#[must_use]
pub fn rgb_hex(rgb: Rgb) -> String {
    let [r, g, b] = rgb.map(byte);
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// The CSS colour names, sorted.
const NAMED: [(&str, u32); 148] = [
    ("aliceblue", 0xf0f8ff),
    ("antiquewhite", 0xfaebd7),
    ("aqua", 0x00ffff),
    ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff),
    ("beige", 0xf5f5dc),
    ("bisque", 0xffe4c4),
    ("black", 0x000000),
    ("blanchedalmond", 0xffebcd),
    ("blue", 0x0000ff),
    ("blueviolet", 0x8a2be2),
    ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887),
    ("cadetblue", 0x5f9ea0),
    ("chartreuse", 0x7fff00),
    ("chocolate", 0xd2691e),
    ("coral", 0xff7f50),
    ("cornflowerblue", 0x6495ed),
    ("cornsilk", 0xfff8dc),
    ("crimson", 0xdc143c),
    ("cyan", 0x00ffff),
    ("darkblue", 0x00008b),
    ("darkcyan", 0x008b8b),
    ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9),
    ("darkgreen", 0x006400),
    ("darkgrey", 0xa9a9a9),
    ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b),
    ("darkolivegreen", 0x556b2f),
    ("darkorange", 0xff8c00),
    ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000),
    ("darksalmon", 0xe9967a),
    ("darkseagreen", 0x8fbc8f),
    ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f),
    ("darkslategrey", 0x2f4f4f),
    ("darkturquoise", 0x00ced1),
    ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493),
    ("deepskyblue", 0x00bfff),
    ("dimgray", 0x696969),
    ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff),
    ("firebrick", 0xb22222),
    ("floralwhite", 0xfffaf0),
    ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff),
    ("gainsboro", 0xdcdcdc),
    ("ghostwhite", 0xf8f8ff),
    ("gold", 0xffd700),
    ("goldenrod", 0xdaa520),
    ("gray", 0x808080),
    ("green", 0x008000),
    ("greenyellow", 0xadff2f),
    ("grey", 0x808080),
    ("honeydew", 0xf0fff0),
    ("hotpink", 0xff69b4),
    ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082),
    ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c),
    ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5),
    ("lawngreen", 0x7cfc00),
    ("lemonchiffon", 0xfffacd),
    ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080),
    ("lightcyan", 0xe0ffff),
    ("lightgoldenrodyellow", 0xfafad2),
    ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90),
    ("lightgrey", 0xd3d3d3),
    ("lightpink", 0xffb6c1),
    ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa),
    ("lightskyblue", 0x87cefa),
    ("lightslategray", 0x778899),
    ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de),
    ("lightyellow", 0xffffe0),
    ("lime", 0x00ff00),
    ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6),
    ("magenta", 0xff00ff),
    ("maroon", 0x800000),
    ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd),
    ("mediumorchid", 0xba55d3),
    ("mediumpurple", 0x9370db),
    ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee),
    ("mediumspringgreen", 0x00fa9a),
    ("mediumturquoise", 0x48d1cc),
    ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970),
    ("mintcream", 0xf5fffa),
    ("mistyrose", 0xffe4e1),
    ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead),
    ("navy", 0x000080),
    ("oldlace", 0xfdf5e6),
    ("olive", 0x808000),
    ("olivedrab", 0x6b8e23),
    ("orange", 0xffa500),
    ("orangered", 0xff4500),
    ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa),
    ("palegreen", 0x98fb98),
    ("paleturquoise", 0xafeeee),
    ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5),
    ("peachpuff", 0xffdab9),
    ("peru", 0xcd853f),
    ("pink", 0xffc0cb),
    ("plum", 0xdda0dd),
    ("powderblue", 0xb0e0e6),
    ("purple", 0x800080),
    ("rebeccapurple", 0x663399),
    ("red", 0xff0000),
    ("rosybrown", 0xbc8f8f),
    ("royalblue", 0x4169e1),
    ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072),
    ("sandybrown", 0xf4a460),
    ("seagreen", 0x2e8b57),
    ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d),
    ("silver", 0xc0c0c0),
    ("skyblue", 0x87ceeb),
    ("slateblue", 0x6a5acd),
    ("slategray", 0x708090),
    ("slategrey", 0x708090),
    ("snow", 0xfffafa),
    ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4),
    ("tan", 0xd2b48c),
    ("teal", 0x008080),
    ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347),
    ("turquoise", 0x40e0d0),
    ("violet", 0xee82ee),
    ("wheat", 0xf5deb3),
    ("white", 0xffffff),
    ("whitesmoke", 0xf5f5f5),
    ("yellow", 0xffff00),
    ("yellowgreen", 0x9acd32),
];
