//! What a script sets on a context before it draws.

use std::rc::Rc;

use anyrender::Paint;
use blitz_dom::{BaseDocument, Node, NodeId};
use blitz_vibey_script::HostValue;
use kurbo::{Affine, BezPath, Cap, Join, Rect, Shape as _, Stroke, Vec2};
use peniko::color::{AlphaColor, DynamicColor, Srgb};
use peniko::{
    BlendMode, Color, ColorStop, Compose, Extend, Fill, Gradient, ImageBrush,
    InterpolationAlphaSpace, Mix,
};

use super::LONGEST;
use super::path::FAR;
use super::pixels::Picture;
use super::text::{Baseline, Font};

/// More dashes than this are drawn as the whole line, as Chromium does it.
const MOST_DASHES: f64 = 100_000.0;
/// The most a shadow is blurred, which is what Chromium does at most.
const MOST_BLUR: f64 = 1_064.0;
/// Together with a canvas and the blur it is within the 65535 pixels a painter counts to.
const FARTHEST_SHADOW: f64 = 40_000.0;
/// How many clips lie in one another.
const MOST_CLIPS: usize = 256;
/// So far from its beginning a pattern's pixels are still told apart.
const FAR_IN_PATTERN: f64 = 4e6;

/// What lines and areas are drawn in.
#[derive(Clone)]
pub(super) enum Ink {
    /// Paints nothing.
    None,
    Plain(Color),
    /// With where it is
    Gradient(Box<Gradient>, Affine),
    Pattern(ImageBrush, Affine),
}

/// The colours of a gradient: five numbers each, the place and red, green, blue and alpha.
fn stops(numbers: &[f64]) -> Vec<ColorStop> {
    let stop = |[at, r, g, b, a]: [f64; 5]| ColorStop {
        offset: at as f32,
        color: DynamicColor::from_alpha_color(AlphaColor::<Srgb>::new([
            r as f32, g as f32, b as f32, a as f32,
        ])),
    };
    let all = numbers.as_chunks::<5>().0.iter().copied();
    let mut stops: Vec<_> = all.map(stop).collect();
    stops.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    // The first and the last colour go on to the ends.
    if let Some(first) = stops.first().copied().filter(|first| first.offset > 0.0) {
        stops.insert(
            0,
            ColorStop {
                offset: 0.0,
                ..first
            },
        );
    }
    if let Some(last) = stops.last().copied().filter(|last| last.offset < 1.0) {
        stops.push(ColorStop {
            offset: 1.0,
            ..last
        });
    }
    stops
}

impl Ink {
    pub(super) fn gradient(kind: &str, numbers: &[f64], colors: &[f64]) -> Self {
        let mut own = Affine::IDENTITY;
        let gradient = match (kind, numbers) {
            ("linear", &[x0, y0, x1, y1]) if (x0, y0) != (x1, y1) => {
                Gradient::new_linear((x0, y0), (x1, y1))
            }
            ("radial", &[x0, y0, r0, x1, y1, r1]) if (x0, y0, r0) != (x1, y1, r1) => {
                Gradient::new_two_point_radial((x0, y0), r0 as f32, (x1, y1), r1 as f32)
            }
            ("conic", &[angle, x, y]) => {
                own = Affine::translate((x, y)) * Affine::rotate(angle);
                Gradient::new_sweep((0.0, 0.0), 0.0, std::f32::consts::TAU)
            }
            _ => return Self::None,
        };
        let stops = stops(colors);
        if stops.is_empty() {
            return Self::None;
        }
        let mut gradient = gradient.with_stops(&*stops);
        gradient.interpolation_alpha_space = InterpolationAlphaSpace::Unpremultiplied;
        Self::Gradient(Box::new(gradient), own)
    }

    pub(super) fn pattern(of: Option<&Pattern>, transform: &[f64]) -> Self {
        let Some(of) = of else {
            return Self::None;
        };
        let (across, down) = of.repeats;
        let mut brush = of.picture.brush(1.0, true);
        let extend = |repeats| if repeats { Extend::Repeat } else { Extend::Pad };
        brush.sampler.x_extend = extend(across);
        brush.sampler.y_extend = extend(down);
        let own = <[f64; 6]>::try_from(transform).map_or(Affine::IDENTITY, Affine::new);
        Self::Pattern(brush, own * Affine::translate(of.shift))
    }

    /// The paint for a canvas with this alpha and transform, and the transform it has of its own.
    pub(super) fn paint(&self, alpha: f64, transform: Affine) -> Option<(Paint, Affine)> {
        let alpha = alpha as f32;
        Some(match self {
            Self::None => return None,
            Self::Plain(color) => (Paint::Solid(color.multiply_alpha(alpha)), Affine::IDENTITY),
            Self::Gradient(gradient, own) => (
                Paint::Gradient((**gradient).clone().multiply_alpha(alpha)),
                *own,
            ),
            Self::Pattern(brush, own) => {
                let place = (transform * *own).inverse();
                let part = place.transform_rect_bbox(Rect::new(0.0, 0.0, LONGEST, LONGEST));
                let mut sides = [part.x0, part.y0, part.x1, part.y1].into_iter();
                if !sides.all(|side| side.abs() <= FAR_IN_PATTERN) {
                    return None;
                }
                let mut brush = brush.clone();
                brush.sampler.alpha = alpha;
                (Paint::Image(brush), *own)
            }
        })
    }
}

/// A picture that is repeated.
pub(super) struct Pattern {
    pub(super) id: u32,
    /// With empty pixels around it where it is not repeated
    pub(super) picture: Picture,
    /// Where the picture begins without them.
    pub(super) shift: Vec2,
    /// To the side and down.
    pub(super) repeats: (bool, bool),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Align {
    Left,
    Center,
    Right,
}

pub(super) type Clip = (Rc<BezPath>, Fill);

/// Everything `save()` keeps. The canvas's own pixels are what the clips are in.
#[derive(Clone)]
pub(super) struct State {
    pub(super) transform: Affine,
    pub(super) clips: Rc<Vec<Clip>>,
    pub(super) fill: Ink,
    pub(super) stroke: Ink,
    pub(super) alpha: f64,
    pub(super) blend: BlendMode,
    line_width: f64,
    cap: Cap,
    join: Join,
    miter_limit: f64,
    pub(super) dashes: Rc<[f64]>,
    dash_offset: f64,
    shadow_color: Color,
    shadow_blur: f64,
    shadow_offset: Vec2,
    pub(super) font: Rc<Font>,
    align: String,
    is_rtl: bool,
    pub(super) baseline: Baseline,
    pub(super) is_smooth: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            transform: Affine::IDENTITY,
            clips: Rc::default(),
            fill: Ink::Plain(Color::BLACK),
            stroke: Ink::Plain(Color::BLACK),
            alpha: 1.0,
            blend: BlendMode::default(),
            line_width: 1.0,
            cap: Cap::Butt,
            join: Join::Miter,
            miter_limit: 10.0,
            dashes: Rc::default(),
            dash_offset: 0.0,
            shadow_color: Color::TRANSPARENT,
            shadow_blur: 0.0,
            shadow_offset: Vec2::ZERO,
            font: Rc::default(),
            align: "start".to_owned(),
            is_rtl: false,
            baseline: Baseline::default(),
            is_smooth: true,
        }
    }
}

/// A colour as contexts write it.
fn written(color: [f32; 4]) -> String {
    let byte = |level: f32| (level.clamp(0.0, 1.0) * 255.0).round() as u8;
    let [r, g, b, a] = color.map(byte);
    if a == 255 {
        return format!("#{r:02x}{g:02x}{b:02x}");
    }
    let alpha = f64::from(a) / 255.0;
    let short = (alpha * 100.0).round() / 100.0;
    let is_enough = (short * 255.0).round() as u8 == a;
    let alpha = if is_enough {
        short
    } else {
        (alpha * 1000.0).round() / 1000.0
    };
    format!("rgba({r}, {g}, {b}, {alpha})")
}

/// The ways of mixing by their names.
fn blend(name: &str) -> Option<BlendMode> {
    let compose = |compose| BlendMode::new(Mix::Normal, compose);
    let mix = |mix| BlendMode::new(mix, Compose::SrcOver);
    Some(match name {
        "source-over" => compose(Compose::SrcOver),
        "source-in" => compose(Compose::SrcIn),
        "source-out" => compose(Compose::SrcOut),
        "source-atop" => compose(Compose::SrcAtop),
        "destination-over" => compose(Compose::DestOver),
        "destination-in" => compose(Compose::DestIn),
        "destination-out" => compose(Compose::DestOut),
        "destination-atop" => compose(Compose::DestAtop),
        "lighter" => compose(Compose::Plus),
        "copy" => compose(Compose::Copy),
        "xor" => compose(Compose::Xor),
        "multiply" => mix(Mix::Multiply),
        "screen" => mix(Mix::Screen),
        "overlay" => mix(Mix::Overlay),
        "darken" => mix(Mix::Darken),
        "lighten" => mix(Mix::Lighten),
        "color-dodge" => mix(Mix::ColorDodge),
        "color-burn" => mix(Mix::ColorBurn),
        "hard-light" => mix(Mix::HardLight),
        "soft-light" => mix(Mix::SoftLight),
        "difference" => mix(Mix::Difference),
        "exclusion" => mix(Mix::Exclusion),
        "hue" => mix(Mix::Hue),
        "saturation" => mix(Mix::Saturation),
        "color" => mix(Mix::Color),
        "luminosity" => mix(Mix::Luminosity),
        _ => return None,
    })
}

/// Whether what is drawn in this way leaves everything beside it as it is.
pub(super) fn is_local(blend: BlendMode) -> bool {
    !matches!(
        blend.compose,
        Compose::Clear
            | Compose::Copy
            | Compose::SrcIn
            | Compose::DestIn
            | Compose::SrcOut
            | Compose::DestAtop
    )
}

/// A length in pixels; `em` is the size of the letters.
fn length(text: &str, em: f64) -> Option<f64> {
    let text = text.trim();
    let end = text
        .find(|c: char| !(c.is_ascii_digit() || "+-.".contains(c)))
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(end);
    let number: f64 = number.parse().ok()?;
    let unit = match unit.to_ascii_lowercase().as_str() {
        "px" => 1.0,
        "" if number == 0.0 => 1.0,
        "pt" => 4.0 / 3.0,
        "pc" => 16.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 9.6 / 2.54,
        "em" => em,
        "rem" => 16.0,
        "ex" | "ch" => em / 2.0,
        "%" => em / 100.0,
        _ => return None,
    };
    number.is_finite().then_some(number * unit)
}

/// The size a word stands for.
fn size(word: &str, em: f64) -> Option<f64> {
    let named = match word.to_ascii_lowercase().as_str() {
        "xx-small" => 9.0,
        "x-small" => 10.0,
        "small" => 13.0,
        "medium" => 16.0,
        "large" => 18.0,
        "x-large" => 24.0,
        "xx-large" => 32.0,
        "xxx-large" => 48.0,
        "smaller" => em / 1.2,
        "larger" => em * 1.2,
        _ => return length(word, em).filter(|size| *size >= 0.0 && word != "0"),
    };
    Some(named)
}

/// Whether what a script sets is to be read with the style of the canvas's own element.
pub(super) fn asks_the_element(name: &str, text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    let is_relative = |word: &str| {
        let is_length = word.starts_with(|c: char| c.is_ascii_digit() || c == '.');
        let has_unit = ["em", "ex", "ch", "%"]
            .iter()
            .any(|unit| word.ends_with(unit));
        matches!(word, "smaller" | "larger") || is_length && has_unit && !word.ends_with("rem")
    };
    match name {
        "font" => text.split([' ', '/']).any(is_relative),
        "fillStyle" | "strokeStyle" | "shadowColor" => text.contains("currentcolor"),
        _ => false,
    }
}

/// Reads the words of CSS's `font`, and says how a context writes them.
fn font(text: &str, em: f64, before: &Font) -> Option<(Font, String)> {
    let mut font = Font {
        letter_spacing: before.letter_spacing,
        word_spacing: before.word_spacing,
        ..Font::default()
    };
    // As browsers write it, whatever the order was: style, weight, letters and width.
    let mut words = [String::new(), String::new(), String::new(), String::new()];
    let mut rest = text.trim();
    loop {
        // The size may have a line's height behind it, with room around the stroke.
        let end = rest.find(|c: char| c.is_whitespace() || c == '/')?;
        let (word, after) = rest.split_at(end);
        if let Some(size) = size(word, em) {
            font.size = size;
            rest = after.trim_start();
            break;
        }
        let small = word.to_ascii_lowercase();
        if small == "normal" {
        } else if small == "small-caps" {
            words[2] = "small-caps ".to_owned();
        } else if small == "bolder" || small == "lighter" {
            let is_bolder = small == "bolder";
            font.weight = parley::FontWeight::new(if is_bolder { 700.0 } else { 100.0 });
            words[1] = if is_bolder { "bold " } else { "100 " }.to_owned();
        } else if let Some(style) = parley::FontStyle::parse_css(&small) {
            font.style = style;
            words[0] = "italic ".to_owned();
        } else if let Some(weight) = parley::FontWeight::parse_css(&small) {
            font.weight = weight;
            words[1] = match weight.value() {
                400.0 => String::new(),
                700.0 => "bold ".to_owned(),
                weight => format!("{weight} "),
            };
        } else {
            font.width = parley::FontWidth::parse_css(&small).filter(|_| !small.ends_with('%'))?;
            words[3] = format!("{small} ");
        }
        rest = after.trim_start();
    }
    if let Some(after) = rest.strip_prefix('/') {
        let after = after.trim_start();
        let (_, family) = after.split_at(after.find(char::is_whitespace)?);
        rest = family.trim_start();
    }
    let parts = || rest.split(',').map(str::trim);
    if rest.is_empty() || parts().any(|name| name.is_empty() || name.contains(['(', ')', ';'])) {
        return None;
    }
    let is_system = |name: &str| matches!(name, "-apple-system" | "BlinkMacSystemFont");
    let families: Vec<_> = parts()
        .map(|name| if is_system(name) { "system-ui" } else { name })
        .collect();
    // What browsers end every list with.
    font.family = format!("{}, serif", families.join(", "));
    let size = (font.size * 10_000.0).round() / 10_000.0;
    let families = parts().collect::<Vec<_>>().join(", ");
    let written = format!("{}{size}px {families}", words.concat());
    Some((font, written))
}

impl State {
    pub(super) fn is_upright(&self) -> bool {
        let [_, b, c, _, _, _] = self.transform.as_coeffs();
        b == 0.0 && c == 0.0
    }

    /// Whether something can be drawn at all: not when everything is flat or endless.
    pub(super) fn is_usable(&self) -> bool {
        let is_near = |by: f64| by.abs() <= 1e12;
        let is_flat = self.transform.determinant().abs() < 1e-24;
        self.transform.as_coeffs().into_iter().all(is_near) && !is_flat
    }

    /// How lines are drawn that are about so long together.
    pub(super) fn stroke_style(&self, long: f64) -> Stroke {
        let mut dashes = self.dashes.to_vec();
        let period: f64 = dashes.iter().sum();
        // Too many of them look like the whole line, and take forever.
        let many = dashes.len() as f64 * long / period;
        let are_seen = period > 0.0 && period < 1e12 && many < MOST_DASHES;
        if !are_seen {
            dashes.clear();
        }
        let scale = self.transform.determinant().abs().sqrt();
        Stroke {
            width: self.line_width.min(FAR / scale),
            join: self.join,
            miter_limit: self.miter_limit,
            start_cap: self.cap,
            end_cap: self.cap,
            dash_pattern: dashes.into_iter().collect(),
            dash_offset: self.dash_offset,
        }
    }

    /// How far off the shadow is, how blurred and in what colour, if there is one.
    pub(super) fn shadow(&self) -> Option<(Vec2, f32, Color)> {
        let is_seen = self.shadow_color.components[3] > 0.0
            && (self.shadow_blur > 0.0 || self.shadow_offset != Vec2::ZERO);
        let offset = self.shadow_offset;
        let within = |far: f64| far.clamp(-FARTHEST_SHADOW, FARTHEST_SHADOW);
        is_seen.then_some((
            Vec2::new(within(offset.x), within(offset.y)),
            self.shadow_blur.min(MOST_BLUR) as f32,
            self.shadow_color,
        ))
    }

    pub(super) fn align(&self) -> Align {
        match (self.align.as_str(), self.is_rtl) {
            ("center", _) => Align::Center,
            ("right", _) | ("end", false) | ("start", true) => Align::Right,
            _ => Align::Left,
        }
    }

    /// Only the inside of this path is drawn on from now on.
    pub(super) fn clip(&mut self, path: BezPath, rule: Fill) {
        if let Some((last, _)) = self.clips.last()
            && let (Some(a), Some(b)) = (upright(last), upright(&path))
        {
            let both = a.intersect(b);
            if both != a
                && let Some((last, _)) = Rc::make_mut(&mut self.clips).last_mut()
            {
                *last = Rc::new(both.to_path(0.1));
            }
            return;
        }
        // A script that never takes one back says the same one again and again.
        let is_new = |(old, by): &Clip| *by != rule || old.elements() != path.elements();
        if self.clips.len() < MOST_CLIPS && self.clips.iter().all(is_new) {
            Rc::make_mut(&mut self.clips).push((Rc::new(path), rule));
        }
    }

    /// Sets one of the properties. Returns how it reads afterwards, or None if this is no value
    /// for it: then it stays as it was.
    pub(super) fn set(
        &mut self,
        name: &str,
        value: &HostValue,
        doc: &BaseDocument,
        node: Option<NodeId>,
    ) -> Option<HostValue> {
        let number = match value {
            HostValue::Number(number) => *number,
            HostValue::Bool(is_true) => f64::from(u8::from(*is_true)),
            HostValue::Text(text) => text.trim().parse().unwrap_or(f64::NAN),
            _ => f64::NAN,
        };
        let text = match value {
            HostValue::Text(text) => text.trim(),
            _ => "",
        };
        let is_number = |is_right: bool| (number.is_finite() && is_right).then_some(());
        let same = Some(HostValue::Text(text.to_owned()));
        match name {
            "fillStyle" | "strokeStyle" | "shadowColor" => {
                let current = node.and_then(|node| doc.text_color(node));
                let color = doc.parse_color(text, current.unwrap_or([0.0, 0.0, 0.0, 1.0]))?;
                let ink = Color::new(color);
                match name {
                    "fillStyle" => self.fill = Ink::Plain(ink),
                    "strokeStyle" => self.stroke = Ink::Plain(ink),
                    _ => self.shadow_color = ink,
                }
                return Some(HostValue::Text(written(color)));
            }
            "globalCompositeOperation" => {
                self.blend = blend(text)?;
                return same;
            }
            "lineCap" => {
                self.cap = match text {
                    "butt" => Cap::Butt,
                    "round" => Cap::Round,
                    "square" => Cap::Square,
                    _ => return None,
                };
                return same;
            }
            "lineJoin" => {
                self.join = match text {
                    "miter" => Join::Miter,
                    "round" => Join::Round,
                    "bevel" => Join::Bevel,
                    _ => return None,
                };
                return same;
            }
            "textAlign" => {
                if !["start", "end", "left", "right", "center"].contains(&text) {
                    return None;
                }
                self.align = text.to_owned();
                return same;
            }
            "direction" => {
                if !["ltr", "rtl", "inherit"].contains(&text) {
                    return None;
                }
                self.is_rtl = text == "rtl";
                return same;
            }
            "textBaseline" => {
                self.baseline = match text {
                    "top" => Baseline::Top,
                    "hanging" => Baseline::Hanging,
                    "middle" => Baseline::Middle,
                    "alphabetic" => Baseline::Alphabetic,
                    "ideographic" => Baseline::Ideographic,
                    "bottom" => Baseline::Bottom,
                    _ => return None,
                };
                return same;
            }
            "font" => {
                // One that is not shown has no style; the one around it is mostly the same.
                let node = node.and_then(|node| doc.get_node(node));
                let around = |node: &&Node| node.parent.and_then(|parent| doc.get_node(parent));
                let mut nodes = std::iter::successors(node, around);
                let em = nodes
                    .find_map(|node| node.primary_styles())
                    .map(|style| style.get_font().font_size.used_size().px());
                let (font, written) = font(text, f64::from(em.unwrap_or(10.0)), &self.font)?;
                self.font = Rc::new(font);
                return Some(HostValue::Text(written));
            }
            "letterSpacing" | "wordSpacing" => {
                let spacing = length(text, self.font.size)?;
                let font = Rc::make_mut(&mut self.font);
                if name == "letterSpacing" {
                    font.letter_spacing = spacing;
                } else {
                    font.word_spacing = spacing;
                }
                return same;
            }
            "imageSmoothingEnabled" => {
                self.is_smooth = number != 0.0;
                return Some(HostValue::Bool(self.is_smooth));
            }
            "globalAlpha" => {
                is_number((0.0..=1.0).contains(&number))?;
                self.alpha = number;
            }
            "lineWidth" => {
                is_number(number > 0.0)?;
                self.line_width = number;
            }
            "miterLimit" => {
                is_number(number > 0.0)?;
                self.miter_limit = number;
            }
            "lineDashOffset" => {
                is_number(true)?;
                self.dash_offset = number;
            }
            "shadowBlur" => {
                is_number(number >= 0.0)?;
                self.shadow_blur = number;
            }
            "shadowOffsetX" => {
                is_number(true)?;
                self.shadow_offset.x = number;
            }
            "shadowOffsetY" => {
                is_number(true)?;
                self.shadow_offset.y = number;
            }
            _ => return None,
        }
        Some(HostValue::Number(number))
    }
}

/// The rectangle that a path is, if it is one that stands upright.
fn upright(path: &BezPath) -> Option<Rect> {
    let mut corners = Vec::with_capacity(5);
    for element in path.elements() {
        match element {
            kurbo::PathEl::MoveTo(point) if corners.is_empty() => corners.push(*point),
            kurbo::PathEl::LineTo(point) => corners.push(*point),
            kurbo::PathEl::ClosePath => {}
            _ => return None,
        }
    }
    if corners.len() == 5 && corners[0] == corners[4] {
        corners.pop();
    }
    let &[a, b, c, d] = corners.as_slice() else {
        return None;
    };
    let is_level = a.y == b.y && b.x == c.x && c.y == d.y && d.x == a.x;
    let is_steep = a.x == b.x && b.y == c.y && c.x == d.x && d.y == a.y;
    (is_level || is_steep).then(|| Rect::from_points(a, c))
}
