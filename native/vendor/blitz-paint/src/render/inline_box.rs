//! The boxes of inline elements (`<code>`, `<mark>`, `<span>`): background, border and shadow,
//! one piece for each line they are on. Only the first piece has the element's left side and only
//! the last its right one (`box-decoration-break: slice`).

use super::ElementCx;
use anyrender::PaintScene;
use blitz_dom::node::{Edge, TextLayout, edge_of};
use blitz_dom::{CopyStyleGetters, Node, NodeId};
use kurbo::{Affine, Rect, Vec2};
use parley::PositionedLayoutItem;
use smallvec::SmallVec;
use style::computed_values::visibility::T as Visibility;
use style::properties::ComputedValues;
use style::values::computed::OutlineStyle;
use style::values::generics::image::GenericImage;
use taffy::{CoreStyle as _, ResolveOrZero as _};

use crate::color::{Color, ToColorColor as _};

/// What of an inline element is on one line, in the text layout's coordinates.
struct Piece {
    node: NodeId,
    x: (f64, f64),
    /// From the top of its font to the bottom, and whether that is of text of its own.
    y: Option<((f64, f64), bool)>,
    starts: bool,
    ends: bool,
}

/// Whether there is anything to draw for an inline element besides its text.
fn is_visible(styles: &ComputedValues) -> bool {
    if styles.get_inherited_box().visibility != Visibility::Visible {
        return false;
    }
    let background = styles.get_background();
    let color = background
        .background_color
        .resolve_to_absolute(&styles.clone_color())
        .as_srgb_color();
    let border = styles.get_border();
    let outline = styles.get_outline();
    color != Color::TRANSPARENT
        || background
            .background_image
            .0
            .iter()
            .any(|image| !matches!(image, GenericImage::None))
        || [
            border.border_top_style,
            border.border_right_style,
            border.border_bottom_style,
            border.border_left_style,
        ]
        .iter()
        .any(|style| !style.none_or_hidden())
        || !styles.get_effects().box_shadow.0.is_empty()
        || matches!(outline.outline_style, OutlineStyle::BorderStyle(style) if !style.none_or_hidden())
}

impl<'dom> ElementCx<'dom, '_> {
    /// Draws the boxes of the inline elements in this inline root's text, outer ones first.
    /// `transform` puts the text's layout in its place.
    pub(super) fn draw_inline_boxes(
        &self,
        scene: &mut impl PaintScene,
        text: &'dom TextLayout,
        transform: Affine,
    ) {
        let root = self.node.id;
        let dom = self.context.dom;
        // The visible elements an element is in, from itself outwards, are asked for again for
        // each run of text.
        let mut known: SmallVec<[(NodeId, bool); 8]> = SmallVec::new();
        let mut shows = |node: &Node| match known.iter().find(|(id, _)| *id == node.id) {
            Some((_, shows)) => *shows,
            None => {
                let shows = node.primary_styles().is_some_and(|styles| is_visible(&styles));
                known.push((node.id, shows));
                shows
            }
        };
        let mut started: SmallVec<[NodeId; 4]> = SmallVec::new();
        let mut pieces: SmallVec<[Piece; 4]> = SmallVec::new();
        for line in text.layout.lines() {
            pieces.clear();
            let metrics = line.metrics();
            let line_end = f64::from(metrics.offset + metrics.advance - metrics.hanging_advance);
            for item in line.items() {
                let (from, x, y, edge) = match &item {
                    // Characters that only hold an element's edge in its place are no text.
                    PositionedLayoutItem::GlyphRun(run) if run.advance() <= 0.0 => continue,
                    PositionedLayoutItem::GlyphRun(run) => {
                        let font = run.run().font_metrics();
                        let baseline = f64::from(run.baseline());
                        let x = f64::from(run.offset());
                        (
                            run.style().brush.id,
                            (x, (x + f64::from(run.advance())).min(line_end).max(x)),
                            Some((
                                baseline - f64::from(font.ascent).round(),
                                baseline + f64::from(font.descent).round(),
                            )),
                            None,
                        )
                    }
                    PositionedLayoutItem::InlineBox(ibox) => {
                        let x = f64::from(ibox.x);
                        let (id, edge) = match edge_of(ibox.id) {
                            Some((id, edge)) => (id, Some(edge)),
                            None => {
                                let node = dom.get_node(NodeId::from_u64(ibox.id));
                                let Some(parent) = node.and_then(|node| node.parent) else {
                                    continue;
                                };
                                (parent, None)
                            }
                        };
                        (id, (x, x + f64::from(ibox.width)), None, edge)
                    }
                };
                let mut path: SmallVec<[&Node; 8]> = SmallVec::new();
                let mut next = Some(from);
                while let Some(node) = next.filter(|id| *id != root).and_then(|id| dom.get_node(id))
                {
                    // An anonymous root's elements are children of its parent.
                    if node.flags.is_inline_root() || self.node.parent == Some(node.id) {
                        break;
                    }
                    path.push(node);
                    next = node.parent;
                }
                for node in path.into_iter().rev().filter(|node| shows(node)) {
                    let is_own = node.id == from;
                    let mut x = x;
                    if is_own && let Some(edge) = edge {
                        let margin = node
                            .layout_style()
                            .margin()
                            .resolve_or_zero(taffy::Size::NONE, |_, _| 0.0);
                        match edge {
                            Edge::Start => x.0 += f64::from(margin.left) * self.scale,
                            Edge::End => x.1 -= f64::from(margin.right) * self.scale,
                        }
                    }
                    let at = match pieces.iter().position(|piece| piece.node == node.id) {
                        Some(at) => at,
                        None => {
                            pieces.push(Piece {
                                node: node.id,
                                x,
                                y: None,
                                starts: !started.contains(&node.id),
                                ends: false,
                            });
                            started.push(node.id);
                            pieces.len() - 1
                        }
                    };
                    let piece = &mut pieces[at];
                    piece.x = (piece.x.0.min(x.0), piece.x.1.max(x.1));
                    piece.ends |= is_own && edge == Some(Edge::End);
                    if let Some(y) = y
                        && (piece.y.is_none() || (is_own && !piece.y.is_some_and(|(_, own)| own)))
                    {
                        piece.y = Some((y, is_own));
                    }
                }
            }
            let middle = f64::from(metrics.block_min_coord + metrics.block_max_coord) / 2.0;
            for piece in &pieces {
                self.draw_inline_piece(scene, text, piece, middle, transform);
            }
        }
    }

    fn draw_inline_piece(
        &self,
        scene: &mut impl PaintScene,
        text: &'dom TextLayout,
        piece: &Piece,
        middle: f64,
        transform: Affine,
    ) {
        let Some(node) = self.context.dom.get_node(piece.node) else {
            return;
        };
        let style = node.layout_style();
        let mut border = style.border().resolve_or_zero(taffy::Size::NONE, |_, _| 0.0);
        let mut padding = style
            .padding()
            .resolve_or_zero(taffy::Size::NONE, |_, _| 0.0);
        drop(style);
        if !piece.starts {
            (border.left, padding.left) = (0.0, 0.0);
        }
        if !piece.ends {
            (border.right, padding.right) = (0.0, 0.0);
        }
        let above = f64::from(border.top + padding.top) * self.scale;
        let below = f64::from(border.bottom + padding.bottom) * self.scale;
        // One without text is about as tall as its font would be.
        let half = node.primary_styles().map_or(0.0, |styles| {
            f64::from(styles.get_font().font_size.computed_size().px()) * self.scale * 0.575
        });
        let (top, bottom) = piece
            .y
            .map_or((middle - half, middle + half), |(y, _)| y);
        // Boxes begin and end on whole pixels of the screen, wherever the text is.
        let shift = transform.translation();
        let snap = |at: f64, shift: f64| (at + shift).round() - shift;
        let rect = Rect::new(
            snap(piece.x.0, shift.x),
            snap(top - above, shift.y),
            snap(piece.x.1, shift.x),
            snap(bottom + below, shift.y),
        );
        #[expect(clippy::cast_possible_truncation, reason = "sizes on a page")]
        let size = taffy::Size {
            width: (rect.width() / self.scale) as f32,
            height: (rect.height() / self.scale) as f32,
        };
        let layout_box = taffy::Layout {
            size,
            border,
            padding,
            ..taffy::Layout::new()
        };
        let place = transform * Affine::translate((rect.x0, rect.y0));
        let mut cx = self.context.element_cx(node, layout_box, place, None);
        let radii = &mut cx.frame.border_radii;
        if !piece.starts {
            (radii.top_left, radii.bottom_left) = (Vec2::ZERO, Vec2::ZERO);
        }
        if !piece.ends {
            (radii.top_right, radii.bottom_right) = (Vec2::ZERO, Vec2::ZERO);
        }
        cx.text_of = Some((self.node.id, text, transform));
        // An inline element fades with those it is in. The root's own opacity is not its business.
        let mut opacity = 1.0;
        let mut next = Some(node);
        while let Some(node) = next.filter(|node| node.id != self.node.id) {
            if node.flags.is_inline_root() || self.node.parent == Some(node.id) {
                break;
            }
            opacity *= node
                .primary_styles()
                .map_or(1.0, |styles| styles.get_effects().opacity);
            next = node.parent.and_then(|id| self.context.dom.get_node(id));
        }
        if opacity < 1.0 {
            let room = 64.0 * self.scale;
            let clip = Rect::from_origin_size((0.0, 0.0), rect.size()).inflate(room, room);
            let blend = peniko::Mix::Normal;
            scene.push_layer(peniko::Fill::NonZero, blend, opacity, place, &clip, None, None);
        }
        cx.draw_outset_box_shadow(scene);
        cx.draw_background(scene);
        cx.draw_inset_box_shadow(scene);
        cx.draw_border(scene);
        cx.draw_outline(scene);
        if opacity < 1.0 {
            scene.pop_layer();
        }
    }

}
