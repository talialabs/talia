use super::ElementCx;
use crate::color::{Color, ToColorColor as _, contrast_ratio};
use crate::kurbo_css::NonUniformRoundedRectRadii;
use anyrender::{AntiAliasing, PaintScene};
use blitz_dom::node::RANGE_THUMB;
use blitz_dom::{CopyStyleGetters as _, local_name};
use blitz_traits::shell::ColorScheme;
use kurbo::{Affine, BezPath, Circle, Rect, RoundedRect, RoundedRectRadii, Shape, Stroke};
use peniko::Fill;
use style::computed_values::direction::T as Direction;
use style::values::computed::{Appearance, BorderStyle, Color as StyloColor};

/// The colours browsers draw their own controls in.
struct Colors {
    accent: Color,
    /// Of what is drawn on the accent, and of an empty box
    inside: Color,
    edge: Color,
}

const LIGHT: Colors = Colors {
    accent: Color::from_rgb8(0x00, 0x75, 0xff),
    inside: Color::WHITE,
    edge: Color::from_rgb8(0x76, 0x76, 0x76),
};
const DARK: Colors = Colors {
    accent: Color::from_rgb8(0x99, 0xc8, 0xff),
    inside: Color::from_rgb8(0x3b, 0x3b, 0x3b),
    edge: Color::from_rgb8(0x85, 0x85, 0x85),
};

impl ElementCx<'_, '_> {
    /// Whether the page wants only its own styles for a control.
    fn is_bare(&self) -> bool {
        self.style.slow_clone_appearance() == Appearance::None
    }

    /// Whether browsers draw this control without the box its styles say.
    pub(super) fn has_no_box(&self) -> bool {
        self.element.name.local == local_name!("input")
            && (self.element.is_range_input()
                || matches!(self.node.attr(local_name!("type")), Some("checkbox" | "radio")))
            && !self.is_bare()
    }

    /// The scheme the element is in.
    pub(super) fn color_scheme(&self) -> ColorScheme {
        let schemes = self.style.slow_clone_color_scheme().raw_bits();
        match (schemes & 1 != 0, schemes & 2 != 0) {
            (true, false) => ColorScheme::Light,
            (false, true) => ColorScheme::Dark,
            _ => self.context.dom.viewport().color_scheme,
        }
    }

    /// Draws the box of a button or text field that the page gave neither a background nor a
    /// border, as browsers do: rounded and with a thin edge, not the bevel its styles say.
    /// Returns whether this is one, or a control that never has the box its styles say.
    pub(super) fn draw_plain_control(&self, scene: &mut impl PaintScene) -> bool {
        let is_button = match &*self.element.name.local {
            "input" | "button" | "textarea" if self.is_bare() => return false,
            "button" => true,
            "input" if self.has_no_box() => return true,
            "input" => matches!(
                self.node.attr(local_name!("type")),
                Some("submit" | "reset" | "button")
            ),
            "textarea" => false,
            _ => return false,
        };
        let border = self.style.get_border();
        let (style, width) = match &*self.element.name.local {
            "textarea" => (BorderStyle::Solid, 1.0),
            _ if is_button => (BorderStyle::Outset, 2.0),
            _ => (BorderStyle::Inset, 2.0),
        };
        let own_color = self.style.clone_color();
        let color = |color: &StyloColor| color.resolve_to_absolute(&own_color).as_srgb_color();
        let background = color(&self.style.get_background().background_color);
        // The colours of the default styles
        let plain = if is_button {
            [
                Color::from_rgb8(0xef, 0xef, 0xef),
                Color::from_rgb8(0x6b, 0x6b, 0x6b),
                Color::from_rgba8(239, 239, 239, 77),
                Color::from_rgba8(19, 1, 1, 77),
            ]
        } else {
            [
                LIGHT.inside,
                DARK.inside,
                Color::from_rgba8(239, 239, 239, 77),
                Color::from_rgba8(59, 59, 59, 77),
            ]
        };
        let is_plain = border.border_top_style == style
            && border.border_left_style == style
            && self.frame.border_radii == NonUniformRoundedRectRadii::default()
            && (self.frame.border_width.y0 - width * self.scale).abs() < 0.01
            && plain.iter().any(|plain| {
                let pairs = plain.components.iter().zip(background.components);
                pairs.into_iter().all(|(a, b)| (a - b).abs() < 0.01)
            });
        if !is_plain {
            return false;
        }
        let line = self.scale.max(1.0);
        let radius = 2.0 * self.scale;
        let shape = RoundedRect::from_rect(self.frame.border_box, radius);
        self.fill_control(scene, &shape, background);
        // A dark button has no edge.
        if !(is_button && self.color_scheme() == ColorScheme::Dark) {
            let edge = if is_button {
                LIGHT.edge
            } else {
                color(&border.border_top_color)
            };
            let shape = RoundedRect::from_rect(self.frame.border_box.inset(-line / 2.0), radius);
            self.stroke_control(scene, &shape, line, edge);
        }
        true
    }

    pub(super) fn draw_input(&self, scene: &mut impl PaintScene) {
        if self.element.name.local != local_name!("input") {
            return;
        }
        if self.element.is_range_input() {
            self.draw_range(scene);
            return;
        }
        let Some(checked) = self.element.checkbox_input_checked().filter(|_| !self.is_bare()) else {
            return;
        };
        let (_, mut colors) = self.control_colors(LIGHT.inside);
        if self.node.attr(local_name!("disabled")).is_some() {
            colors.accent = colors.edge.multiply_alpha(0.5);
            colors.edge = colors.accent;
        }

        // As large a square as fits, its edge inside of it
        let frame = self.frame.border_box;
        let size = frame.width().min(frame.height());
        let line = self.scale.max(1.0);
        let outer = Rect::from_center_size(frame.center(), (size, size));
        let edge = outer.inset(-line / 2.0);
        match self.node.attr(local_name!("type")) {
            Some("checkbox") => {
                let shape = RoundedRect::from_rect(edge, 2.0 * self.scale);
                self.draw_control(scene, checked, &shape, line, &colors);
                if checked {
                    let at = |x: f64, y: f64| (outer.x0 + size * x, outer.y0 + size * y);
                    let mut tick = BezPath::new();
                    tick.move_to(at(0.2, 0.5));
                    tick.line_to(at(0.4, 0.7));
                    tick.line_to(at(0.8, 0.2));
                    self.stroke_control(scene, &tick, size * 0.16, colors.inside);
                }
            }
            Some("radio") => {
                let shape = Circle::new(outer.center(), edge.width() / 2.0);
                self.draw_control(scene, false, &shape, line, &colors);
                if checked {
                    self.stroke_control(scene, &shape, line, colors.accent);
                    let dot = Circle::new(outer.center(), size * 0.3);
                    self.fill_control(scene, &dot, colors.accent);
                }
            }
            _ => {}
        }
    }

    /// The scheme the controls are in and its colours, with the accent the page asks for. Where
    /// that would be hard to see, browsers take the other scheme's. `light` is what it is beside in
    /// the light one.
    fn control_colors(&self, light: Color) -> (ColorScheme, Colors) {
        let own = self.color_scheme();
        let (colors, beside, other, others, beside_others) = match own {
            ColorScheme::Dark => (DARK, DARK.inside, ColorScheme::Light, LIGHT, light),
            ColorScheme::Light => (LIGHT, light, ColorScheme::Dark, DARK, DARK.inside),
        };
        let is_disabled = self.node.attr(local_name!("disabled")).is_some();
        let accent = self.context.dom.accent_color(&self.style);
        let Some(accent) = accent.filter(|_| !is_disabled) else {
            return (own, colors);
        };
        let accent = Color::new([accent[0], accent[1], accent[2], 1.0]);
        let contrast = contrast_ratio(accent, beside);
        if contrast < 3.0 && contrast_ratio(accent, beside_others) > contrast {
            return (other, Colors { accent, ..others });
        }
        (own, Colors { accent, ..colors })
    }

    /// A slider: the track, the part of it up to the value, and the thumb on it.
    fn draw_range(&self, scene: &mut impl PaintScene) {
        let Some(range) = self.element.range_input() else {
            return;
        };
        let grey = |level: u8, alpha: u8| Color::from_rgba8(level, level, level, alpha);
        let (scheme, colors) = self.control_colors(grey(239, 255));
        let is_dark = scheme == ColorScheme::Dark;
        let is_plain = colors.accent == LIGHT.accent || colors.accent == DARK.accent;
        let is_held = self.context.dom.is_range_held(self.node.id);
        let is_disabled = self.node.attr(local_name!("disabled")).is_some();
        let (accent, track, edge) = match (is_disabled, is_held, is_dark) {
            (true, _, false) => (grey(203, 255), grey(239, 77), grey(118, 77)),
            (true, _, true) => (grey(117, 255), grey(54, 255), grey(98, 255)),
            (_, true, false) => {
                let lighter = colors.accent.lerp_rect(Color::WHITE, 0.217);
                (lighter, grey(245, 255), grey(141, 128))
            }
            (_, true, true) if is_plain => {
                let deeper = Color::from_rgb8(0x61, 0xa9, 0xff);
                (deeper, colors.inside, grey(110, 255))
            }
            (_, true, true) => (colors.accent, colors.inside, grey(110, 255)),
            (_, _, false) => (colors.accent, grey(239, 255), grey(118, 128)),
            (_, _, true) => (colors.accent, colors.inside, colors.edge),
        };

        let line = self.scale.max(1.0);
        let thumb = RANGE_THUMB * self.scale;
        let is_rtl = self.style.clone_direction() == Direction::Rtl;
        let frame = self.frame.content_box();
        let room = (frame.width() - thumb).max(0.0);
        let place = |ratio: f64| {
            let along = if is_rtl { 1.0 - ratio } else { ratio };
            frame.x0 + thumb / 2.0 + room * along
        };
        let at = place(range.ratio()).round();
        let circle = Circle::new((at, frame.center().y), thumb / 2.0 - self.scale / 2.0);
        if self.is_bare() {
            self.fill_control(scene, &circle, accent);
            return;
        }

        // The track goes over the padding and the border.
        let whole = self.frame.border_box;
        let middle = whole.center().y;
        let high = 4.0 * self.scale;
        let bar = Rect::new(
            whole.x0 + self.scale,
            middle - high,
            whole.x1 - self.scale,
            middle + high,
        );
        self.fill_control(scene, &RoundedRect::from_rect(bar, high), track);
        let (filled, ends) = if is_rtl {
            (Rect { x0: at, ..bar }, RoundedRectRadii::new(0.0, high, high, 0.0))
        } else {
            (Rect { x1: at, ..bar }, RoundedRectRadii::new(high, 0.0, 0.0, high))
        };
        self.fill_control(scene, &RoundedRect::from_rect(filled, ends), accent);
        let edges = RoundedRect::from_rect(bar.inset(-line / 2.0), high - line / 2.0);
        self.stroke_control(scene, &edges, line, edge);
        for value in self.range_marks().filter(|value| range.has(*value)) {
            let left = (place(range.ratio_of(value)) - self.scale / 2.0).round();
            let top = (middle + 7.0 * self.scale).floor();
            let mark = Rect::new(left, top, left + line, top + high);
            self.fill_control(scene, &mark, Color::from_rgb8(157, 150, 142));
        }
        self.fill_control(scene, &circle, accent);
    }

    /// The values that the `<datalist>` of a slider marks.
    fn range_marks(&self) -> impl Iterator<Item = f64> {
        let dom = self.context.dom;
        let list = self.node.attr(local_name!("list"));
        let list = list.and_then(|id| dom.get_node(dom.get_element_by_id(id)?));
        let options = list.into_iter().flat_map(|list| list.children.iter());
        options.filter_map(|id| {
            let option = dom.get_node(*id)?;
            option.attr(local_name!("value"))?.trim().parse().ok()
        })
    }

    fn draw_control(
        &self,
        scene: &mut impl PaintScene,
        filled: bool,
        shape: &impl Shape,
        line: f64,
        colors: &Colors,
    ) {
        let (inside, edge) = if filled {
            (colors.accent, colors.accent)
        } else {
            (colors.inside, colors.edge)
        };
        self.fill_control(scene, shape, inside);
        self.stroke_control(scene, shape, line, edge);
    }

    fn fill_control(&self, scene: &mut impl PaintScene, shape: &impl Shape, color: Color) {
        let edges = AntiAliasing::Enabled;
        scene.fill(Fill::NonZero, self.transform, color, None::<Affine>, shape, edges);
    }

    fn stroke_control(
        &self,
        scene: &mut impl PaintScene,
        shape: &impl Shape,
        width: f64,
        color: Color,
    ) {
        let line = Stroke::new(width);
        scene.stroke(&line, self.transform, color, None, shape, AntiAliasing::Enabled);
    }
}
