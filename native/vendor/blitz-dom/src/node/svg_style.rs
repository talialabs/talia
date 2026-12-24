//! An inline `<svg>`'s computed styles as attributes, which is all usvg reads: it knows neither the
//! document's stylesheets nor `var()`.

use std::fmt::Write as _;

use markup5ever::{LocalName, local_name, ns};
use style::color::AbsoluteColor;
use style::properties::{ComputedValues, LonghandId};
use style::values::computed::SVGPaint;
use style::values::generics::svg::GenericSVGPaintKind as PaintKind;
use style_traits::values::ToCss;
use stylo_taffy::CopyStyleGetters;

use super::Node;

/// Whether an attribute is left out because [`write_svg_style`] writes the computed value.
pub(super) fn replaced_by_style(tag: &LocalName, attribute: &LocalName, is_root: bool) -> bool {
    match attribute.as_ref() {
        "style" | "class" | "color" | "fill-opacity" | "fill-rule" | "clip-rule" | "stroke"
        | "stroke-width" | "stroke-opacity" | "stroke-dasharray" | "stroke-dashoffset"
        | "stroke-linecap" | "stroke-linejoin" | "stroke-miterlimit" | "text-anchor"
        | "paint-order" | "shape-rendering" | "font-family" | "font-size" | "font-weight"
        | "font-style" | "letter-spacing" | "word-spacing" | "visibility" | "dominant-baseline"
        | "stop-color" | "stop-opacity" | "display" => true,
        "fill" => !matches!(
            tag.as_ref(),
            "animate" | "animateMotion" | "animateTransform" | "set"
        ),
        // Of the outermost `<svg>` this is the CSS box's.
        "opacity" => !is_root,
        _ => false,
    }
}

fn value(style: &ComputedValues, property: LonghandId) -> String {
    let mut css = String::new();
    let _ = style.computed_or_resolved_value(property, None, &mut css);
    css
}

fn srgb(color: &style::values::computed::Color, current: &AbsoluteColor) -> String {
    let color = color.resolve_to_absolute(current).into_srgb_legacy();
    color.to_css_string()
}

/// `url("#a")` as `url(#a)`: only references into the same `<svg>` can be drawn.
fn reference(css: &str) -> Option<String> {
    let (_, id) = css.strip_prefix("url(")?.rsplit_once('#')?;
    let id = id.split(['"', '\'', ')']).next()?;
    (!id.is_empty()).then(|| format!("url(#{id})"))
}

fn paint(paint: &SVGPaint, current: &AbsoluteColor) -> String {
    match &paint.kind {
        PaintKind::None => "none".to_owned(),
        PaintKind::Color(color) => srgb(color, current),
        PaintKind::PaintServer(url) => {
            reference(&url.to_css_string()).unwrap_or_else(|| "none".to_owned())
        }
        PaintKind::ContextFill => "context-fill".to_owned(),
        PaintKind::ContextStroke => "context-stroke".to_owned(),
    }
}

/// What a child takes over from its parent.
fn inherited(style: &ComputedValues) -> Vec<(&'static str, String)> {
    use LonghandId as Id;
    let current = style.clone_color();
    let svg = style.get_inherited_svg();
    let mut all = vec![
        ("fill", paint(&svg.fill, &current)),
        ("stroke", paint(&svg.stroke, &current)),
    ];
    for (name, id) in [
        ("fill-opacity", Id::FillOpacity),
        ("fill-rule", Id::FillRule),
        ("clip-rule", Id::ClipRule),
        ("stroke-width", Id::StrokeWidth),
        ("stroke-opacity", Id::StrokeOpacity),
        ("stroke-dasharray", Id::StrokeDasharray),
        ("stroke-dashoffset", Id::StrokeDashoffset),
        ("stroke-linecap", Id::StrokeLinecap),
        ("stroke-linejoin", Id::StrokeLinejoin),
        ("stroke-miterlimit", Id::StrokeMiterlimit),
        ("text-anchor", Id::TextAnchor),
        ("paint-order", Id::PaintOrder),
        ("shape-rendering", Id::ShapeRendering),
        ("font-family", Id::FontFamily),
        ("font-size", Id::FontSize),
        ("font-weight", Id::FontWeight),
        ("font-style", Id::FontStyle),
        ("visibility", Id::Visibility),
        ("dominant-baseline", Id::DominantBaseline),
    ] {
        all.push((name, value(style, id)));
    }
    for (name, id) in [
        ("letter-spacing", Id::LetterSpacing),
        ("word-spacing", Id::WordSpacing),
    ] {
        let spacing = value(style, id);
        all.push((name, if spacing == "normal" { "0".to_owned() } else { spacing }));
    }
    all
}

/// Whether everything [`inherited`] reads is one and the same for both.
fn shares_all(a: &ComputedValues, b: &ComputedValues) -> bool {
    std::ptr::eq(a.get_inherited_svg(), b.get_inherited_svg())
        && std::ptr::eq(a.get_inherited_text(), b.get_inherited_text())
        && std::ptr::eq(a.get_inherited_box(), b.get_inherited_box())
        && std::ptr::eq(a.get_font(), b.get_font())
}

/// Writes the element's computed styles as attributes, leaving out what its parent has already
/// said. An element without styles keeps the attributes it has.
pub(super) fn write_svg_style(node: &Node, is_root: bool, writer: &mut String) {
    let Some(style) = node.primary_styles() else {
        return;
    };
    let mut write = |name: &str, value: &str| {
        let _ = write!(writer, " {name}=\"");
        html_escape::encode_quoted_attribute_to_string(value, writer);
        writer.push('"');
    };
    let parent = (!is_root)
        .then(|| node.parent.and_then(|id| node.tree().get(id)))
        .flatten();
    let above = parent.and_then(|parent| parent.primary_styles());
    match above {
        Some(above) if shares_all(&style, &above) => {}
        Some(above) => {
            for ((name, own), (_, theirs)) in inherited(&style).iter().zip(inherited(&above)) {
                if *own != theirs {
                    write(name, own);
                }
            }
        }
        None => {
            for (name, own) in inherited(&style) {
                write(name, &own);
            }
        }
    }
    if is_root {
        return;
    }
    let Some(element) = node.element_data() else {
        return;
    };
    if &*element.name.local == "stop" {
        let current = style.clone_color();
        write("stop-color", &srgb(&style.get_svg().stop_color, &current));
        write("stop-opacity", &value(&style, LonghandId::StopOpacity));
    }
    let opacity = value(&style, LonghandId::Opacity);
    if opacity != "1" {
        write("opacity", &opacity);
    }
    if style.clone_display().is_none() {
        write("display", "none");
    }
    let has = |name: &str| {
        let mut attributes = element.attrs().iter();
        attributes.any(|attr| attr.name.ns == ns!() && &*attr.name.local == name)
    };
    for (name, id) in [
        ("clip-path", LonghandId::ClipPath),
        ("filter", LonghandId::Filter),
        ("marker-start", LonghandId::MarkerStart),
        ("marker-mid", LonghandId::MarkerMid),
        ("marker-end", LonghandId::MarkerEnd),
    ] {
        if !has(name)
            && let Some(reference) = reference(&value(&style, id))
        {
            write(name, &reference);
        }
    }
    if element.attr(local_name!("transform")).is_none()
        && let Some(m) = css_transform(&style)
    {
        let [a, b, c, d, e, f] = m.as_coeffs();
        write("transform", &format!("matrix({a} {b} {c} {d} {e} {f})"));
    }
}

/// A transform that comes from a stylesheet and not from the `transform` attribute, about the
/// origin the element's `transform-origin` names in lengths (percentages would need its size).
pub(super) fn css_transform(style: &ComputedValues) -> Option<kurbo::Affine> {
    let box_style = style.get_box();
    if box_style.transform.0.is_empty() {
        return None;
    }
    let (m, _) = box_style.transform.to_transform_3d_matrix_f64(None).ok()?;
    let matrix = kurbo::Affine::new([m.m11, m.m12, m.m21, m.m22, m.m41, m.m42]);
    let origin = &box_style.transform_origin;
    let at = match (origin.horizontal.to_length(), origin.vertical.to_length()) {
        (Some(x), Some(y)) => kurbo::Vec2::new(f64::from(x.px()), f64::from(y.px())),
        _ => kurbo::Vec2::ZERO,
    };
    Some(kurbo::Affine::translate(at) * matrix * kurbo::Affine::translate(-at))
}
