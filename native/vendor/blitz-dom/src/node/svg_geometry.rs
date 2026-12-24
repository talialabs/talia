//! Where the shapes of an inline `<svg>` are: which of them the pointer is on, and the box
//! `getBoundingClientRect()` gives for one. usvg draws them but keeps no way back to the elements.

use kurbo::{Affine, BezPath, ParamCurveNearest as _, Point, Rect, Shape as _};
use markup5ever::{local_name, ns};
use style::computed_values::pointer_events::T as PointerEvents;
use style::computed_values::visibility::T as Visibility;
use style::values::computed::SVGPaint;
use style::values::generics::svg::GenericSVGPaintKind as PaintKind;
use style::values::specified::box_::DisplayOutside;
use stylo_taffy::CopyStyleGetters;

use super::{ElementData, Node};
use crate::NodeId;

/// The size percentages are taken of.
type Viewport = kurbo::Size;

enum Shape {
    /// A shape with an inside
    Area(BezPath),
    /// A `<line>`: it has a stroke and nothing to fill
    Line(BezPath),
    /// Text and pictures, which are hit anywhere in their box
    Block(Rect),
}

impl Shape {
    fn bounds(&self) -> Rect {
        match self {
            Self::Area(path) | Self::Line(path) => path.bounding_box(),
            Self::Block(rect) => *rect,
        }
    }
}

fn is_painted(paint: &SVGPaint) -> bool {
    !matches!(paint.kind, PaintKind::None)
}

fn length(element: &ElementData, name: &str, of: f64) -> Option<f64> {
    use svgtypes::LengthUnit as Unit;
    let mut attributes = element.attrs().iter();
    let attribute = attributes.find(|attr| &*attr.name.local == name)?;
    // The first of a list: `<text x="1 2 3">`
    let first = attribute.value.split([' ', ',']).find(|part| !part.is_empty())?;
    let length: svgtypes::Length = first.parse().ok()?;
    Some(match length.unit {
        Unit::Percent => length.number * of / 100.0,
        Unit::Em => length.number * 16.0,
        Unit::Pt => length.number * 4.0 / 3.0,
        _ => length.number,
    })
}

fn numbers(value: &str) -> Vec<f64> {
    svgtypes::NumberListParser::from(value)
        .map_while(Result::ok)
        .collect()
}

/// From a `viewBox` to a viewport of the given size.
fn view_box(element: &ElementData, size: Viewport) -> (Affine, Viewport) {
    let attr = |name: &str| {
        let mut attributes = element.attrs().iter();
        attributes.find(|attr| &*attr.name.local == name)
    };
    let from = attr("viewBox").map(|attr| numbers(&attr.value));
    let Some([x, y, width, height]) = from.as_deref().and_then(|n| <[f64; 4]>::try_from(n).ok())
    else {
        return (Affine::IDENTITY, size);
    };
    if width <= 0.0 || height <= 0.0 {
        return (Affine::IDENTITY, size);
    }
    let aspect: svgtypes::AspectRatio = attr("preserveAspectRatio")
        .and_then(|attr| attr.value.parse().ok())
        .unwrap_or_default();
    let (sx, sy) = (size.width / width, size.height / height);
    use svgtypes::Align;
    let (across, down) = match aspect.align {
        Align::None => {
            let scale = Affine::scale_non_uniform(sx, sy) * Affine::translate((-x, -y));
            return (scale, Viewport::new(width, height));
        }
        Align::XMinYMin => (0.0, 0.0),
        Align::XMidYMin => (0.5, 0.0),
        Align::XMaxYMin => (1.0, 0.0),
        Align::XMinYMid => (0.0, 0.5),
        Align::XMidYMid => (0.5, 0.5),
        Align::XMaxYMid => (1.0, 0.5),
        Align::XMinYMax => (0.0, 1.0),
        Align::XMidYMax => (0.5, 1.0),
        Align::XMaxYMax => (1.0, 1.0),
    };
    let scale = if aspect.slice { sx.max(sy) } else { sx.min(sy) };
    let left = (size.width - width * scale) * across;
    let top = (size.height - height * scale) * down;
    let affine = Affine::translate((left, top)) * Affine::scale(scale) * Affine::translate((-x, -y));
    (affine, Viewport::new(width, height))
}

impl Node {
    fn svg_element(&self) -> Option<&ElementData> {
        self.element_data().filter(|element| element.name.ns == ns!(svg))
    }

    /// Whether the node is an `<svg>` that is a box of the page, not one inside another.
    pub(crate) fn is_outermost_svg(&self) -> bool {
        self.svg_element()
            .is_some_and(|element| element.name.local == local_name!("svg"))
            && self
                .parent_node()
                .is_none_or(|parent| parent.svg_element().is_none())
    }

    /// From the shapes' coordinates to the `<svg>`'s border box, in CSS pixels.
    fn svg_to_box(&self) -> Option<(Affine, Viewport)> {
        let layout = self.final_layout();
        let (border, padding) = (layout.border, layout.padding);
        let left = f64::from(border.left + padding.left);
        let top = f64::from(border.top + padding.top);
        let size = Viewport::new(
            f64::from(layout.size.width - border.right - padding.right) - left,
            f64::from(layout.size.height - border.bottom - padding.bottom) - top,
        );
        let (affine, viewport) = view_box(self.svg_element()?, size);
        Some((Affine::translate((left, top)) * affine, viewport))
    }

    /// The element's own `transform`, and for an `<svg>` inside an `<svg>` its place and `viewBox`.
    fn svg_local(&self, element: &ElementData, viewport: Viewport) -> (Affine, Viewport) {
        let mut attributes = element.attrs().iter();
        let own = attributes
            .find(|attr| attr.name.local == local_name!("transform"))
            .and_then(|attr| attr.value.parse::<svgtypes::Transform>().ok())
            .map(|t| Affine::new([t.a, t.b, t.c, t.d, t.e, t.f]));
        let own = own.or_else(|| super::svg_style::css_transform(&*self.primary_styles()?));
        let own = own.unwrap_or(Affine::IDENTITY);
        if element.name.local != local_name!("svg") {
            return (own, viewport);
        }
        let across = |name| length(element, name, viewport.width);
        let down = |name| length(element, name, viewport.height);
        let size = Viewport::new(
            across("width").unwrap_or(viewport.width),
            down("height").unwrap_or(viewport.height),
        );
        let at = (across("x").unwrap_or(0.0), down("y").unwrap_or(0.0));
        let (inner, viewport) = view_box(element, size);
        (own * Affine::translate(at) * inner, viewport)
    }

    fn svg_shape(&self, element: &ElementData, viewport: Viewport) -> Option<Shape> {
        let across = |name| length(element, name, viewport.width);
        let down = |name| length(element, name, viewport.height);
        let both = |name| {
            let diagonal = (viewport.width.powi(2) + viewport.height.powi(2)).sqrt();
            length(element, name, diagonal / std::f64::consts::SQRT_2)
        };
        let attr = |name: &str| {
            let mut attributes = element.attrs().iter();
            attributes
                .find(|attr| &*attr.name.local == name)
                .map(|attr| &*attr.value)
        };
        let block = || {
            let (x, y) = (across("x").unwrap_or(0.0), down("y").unwrap_or(0.0));
            Rect::new(x, y, x + across("width").unwrap_or(0.0), y + down("height").unwrap_or(0.0))
        };
        Some(match element.name.local.as_ref() {
            "rect" => {
                let radius = across("rx").or_else(|| down("ry")).unwrap_or(0.0);
                Shape::Area(block().to_rounded_rect(radius).to_path(0.1))
            }
            "circle" | "ellipse" => {
                let at = Point::new(across("cx").unwrap_or(0.0), down("cy").unwrap_or(0.0));
                let radius = both("r");
                let rx = radius.or_else(|| across("rx")).unwrap_or(0.0);
                let ry = radius.or_else(|| down("ry")).unwrap_or(rx);
                Shape::Area(kurbo::Ellipse::new(at, (rx, ry), 0.0).to_path(0.1))
            }
            "line" => {
                let from = (across("x1").unwrap_or(0.0), down("y1").unwrap_or(0.0));
                let to = (across("x2").unwrap_or(0.0), down("y2").unwrap_or(0.0));
                Shape::Line(kurbo::Line::new(from, to).to_path(0.1))
            }
            "path" => Shape::Area(BezPath::from_svg(attr("d")?).ok()?),
            tag @ ("polyline" | "polygon") => {
                let numbers = numbers(attr("points")?);
                let mut points = numbers.chunks_exact(2).map(|p| Point::new(p[0], p[1]));
                let mut path = BezPath::new();
                path.move_to(points.next()?);
                points.for_each(|point| path.line_to(point));
                if tag == "polygon" {
                    path.close_path();
                }
                Shape::Area(path)
            }
            "image" | "foreignObject" => Shape::Block(block()),
            "text" | "tspan" => Shape::Block(self.svg_text_box(across, down)?),
            _ => return None,
        })
    }

    /// About where a text is: its width is guessed from the number of its letters.
    fn svg_text_box(
        &self,
        across: impl Fn(&'static str) -> Option<f64>,
        down: impl Fn(&'static str) -> Option<f64>,
    ) -> Option<Rect> {
        use style::computed_values::text_anchor::T as TextAnchor;
        let style = self.primary_styles()?;
        let size = f64::from(style.get_font().slow_clone_font_size().used_size().px());
        let letters = self.text_content().trim().chars().count() as f64;
        let width = letters * size * 0.54;
        let (x, y) = (across("x")?, down("y")?);
        let (x, y) = (x + across("dx").unwrap_or(0.0), y + down("dy").unwrap_or(0.0));
        let left = match style.get_inherited_svg().slow_clone_text_anchor() {
            TextAnchor::Start => x,
            TextAnchor::Middle => x - width / 2.0,
            TextAnchor::End => x - width,
        };
        Some(Rect::new(left, y - size * 0.8, left + width, y + size * 0.25))
    }

    /// The topmost shape under a point of this `<svg>`'s border box.
    pub(crate) fn svg_shape_at(&self, x: f32, y: f32) -> Option<NodeId> {
        let (to_box, viewport) = self.svg_to_box()?;
        let point = to_box.inverse() * Point::new(f64::from(x), f64::from(y));
        self.svg_child_at(point, viewport)
    }

    fn svg_child_at(&self, point: Point, viewport: Viewport) -> Option<NodeId> {
        if !point.is_finite() {
            return None;
        }
        let mut children = self.children.iter().rev();
        children.find_map(|&id| self.tree().get(id)?.svg_hit(point, viewport))
    }

    fn svg_hit(&self, point: Point, viewport: Viewport) -> Option<NodeId> {
        let element = self.svg_element()?;
        if matches!(
            element.name.local.as_ref(),
            "defs" | "clipPath" | "mask" | "marker" | "pattern" | "symbol" | "linearGradient"
                | "radialGradient" | "filter" | "title" | "desc" | "metadata" | "style" | "script"
        ) {
            return None;
        }
        let style = self.primary_styles()?;
        if style.clone_display().outside() == DisplayOutside::None {
            return None;
        }
        let (local, viewport) = self.svg_local(element, viewport);
        let point = local.inverse() * point;
        if let Some(hit) = self.svg_child_at(point, viewport) {
            return Some(hit);
        }
        if style.clone_pointer_events() == PointerEvents::None
            || style.clone_visibility() != Visibility::Visible
        {
            return None;
        }
        let shape = self.svg_shape(element, viewport)?;
        let svg = style.get_inherited_svg();
        let is_filled = is_painted(&svg.fill);
        let is_inside = match &shape {
            Shape::Area(path) => is_filled && path.contains(point),
            Shape::Line(_) => false,
            Shape::Block(rect) => rect.contains(point),
        };
        let is_on_stroke = || {
            let (Shape::Area(path) | Shape::Line(path)) = &shape else {
                return false;
            };
            use style::values::generics::svg::GenericSVGLength;
            let width = match &svg.stroke_width {
                GenericSVGLength::LengthPercentage(width) => {
                    let of = style::values::computed::CSSPixelLength::new(viewport.width as f32);
                    f64::from(width.0.resolve(of).px())
                }
                GenericSVGLength::ContextValue => 1.0,
            };
            let mut segments = path.segments();
            is_painted(&svg.stroke)
                && segments.any(|s| s.nearest(point, 0.1).distance_sq <= (width / 2.0).powi(2))
        };
        (is_inside || is_on_stroke()).then_some(self.id)
    }

    /// The box around a shape, or around all in a group, in its parent's coordinates.
    fn svg_bounds(&self, viewport: Viewport) -> Option<Rect> {
        let element = self.svg_element()?;
        let (local, inner) = self.svg_local(element, viewport);
        let bounds = match self.svg_shape(element, inner) {
            Some(shape) => Some(shape.bounds()),
            None => {
                let children = self.children.iter().filter_map(|&id| self.tree().get(id));
                let boxes = children.filter_map(|child| child.svg_bounds(inner));
                boxes.reduce(|a, b| a.union(b))
            }
        }?;
        Some(local.transform_rect_bbox(bounds))
    }

    /// The box around this shape in the border box of the `<svg>` it is in, and that `<svg>`.
    pub(crate) fn svg_box(&self) -> Option<(NodeId, Rect)> {
        self.svg_element()?;
        if self.is_outermost_svg() {
            return None;
        }
        let mut above = Vec::new();
        let mut node = self.parent_node()?;
        while !node.is_outermost_svg() {
            above.push(node);
            node = node.parent_node().filter(|node| node.svg_element().is_some())?;
        }
        let (mut affine, mut viewport) = node.svg_to_box()?;
        for ancestor in above.into_iter().rev() {
            let (local, inner) = ancestor.svg_local(ancestor.svg_element()?, viewport);
            affine *= local;
            viewport = inner;
        }
        let bounds = self.svg_bounds(viewport)?;
        Some((node.id, affine.transform_rect_bbox(bounds)))
    }
}
