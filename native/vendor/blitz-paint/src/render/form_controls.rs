use super::ElementCx;
use crate::color::Color;
use anyrender::{AntiAliasing, PaintScene};
use blitz_dom::local_name;
use kurbo::{Affine, BezPath, Circle, Rect, RoundedRect, Shape, Stroke};
use peniko::Fill;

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
    pub(super) fn draw_input(&self, scene: &mut impl PaintScene) {
        if self.element.name.local != local_name!("input") {
            return;
        }
        let Some(checked) = self.element.checkbox_input_checked() else {
            return;
        };
        let mut colors = match self.context.dom.viewport().color_scheme {
            blitz_traits::shell::ColorScheme::Dark => DARK,
            blitz_traits::shell::ColorScheme::Light => LIGHT,
        };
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
