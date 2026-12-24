use blitz_traits::node_id::NodeId;
use parley::ContentWidths;

use super::TextBrush;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InlineLayoutBoxKind {
    Inline,
    /// The space an inline element has before or after its content.
    Edge,
    Floated,
    Absolute,
}

#[derive(Clone, Copy)]
pub(crate) struct InlineLayoutBox {
    pub node_id: NodeId,
    pub text_index: usize,
    pub kind: InlineLayoutBoxKind,
}

#[derive(Clone, Default)]
pub struct TextLayout {
    pub text: String,
    pub content_widths: Option<ContentWidths>,
    pub layout: parley::layout::Layout<TextBrush>,
    pub(crate) boxes: Vec<InlineLayoutBox>,
    /// Block-axis offset (in CSS px) of the line boxes from the top of the container's content
    /// box, as applied by `align-content`.
    pub block_offset: f32,
    /// The out-of-flow positions for which some inline span with an inline box below it is a
    /// containing block (as `SPAN_*_CB` flags). The inline root claims those boxes in its place.
    /// Set by each `RunMode::PerformLayout` run of inline layout.
    pub span_cb_flags: stylo_taffy::StyleFlags,
    /// Offset (in physical CSS px) of the unrounded content box origin from the rounded one in
    /// `final_layout`. Paint draws text from the unrounded origin so that it keeps its sub-pixel
    /// position while box edges stay snapped. Set by the layout rounding pass.
    pub content_box_subpixel_offset: taffy::Point<f32>,
    /// Maps DOM offsets in the formatting context to byte offsets in `text`.
    pub offset_map: TextOffsetMap,
    /// The lines `text-overflow` cuts short. Set by each `RunMode::PerformLayout` run of inline
    /// layout.
    pub cut: Option<Box<crate::layout::inline::CutLines>>,
}

impl TextLayout {
    pub fn new() -> Self {
        Default::default()
    }

    pub fn content_widths(&mut self) -> ContentWidths {
        *self
            .content_widths
            .get_or_insert_with(|| self.layout.calculate_content_widths())
    }

    /// Whether `byte_index` of `text` is the U+FFFC character that stands in for an in-flow
    /// inline box.
    pub fn is_inline_box_char(&self, byte_index: usize) -> bool {
        self.text
            .get(byte_index..)
            .is_some_and(|rest| rest.starts_with(INLINE_BOX_CHAR))
            && self
                .boxes
                .iter()
                .any(|b| {
                    b.text_index == byte_index
                        && matches!(
                            b.kind,
                            InlineLayoutBoxKind::Inline | InlineLayoutBoxKind::Edge
                        )
                })
    }

    /// The byte index in `text` of the U+FFFC character that stands in for `node_id`, if it is
    /// an in-flow inline box of this layout.
    pub fn inline_box_char_index(&self, node_id: NodeId) -> Option<usize> {
        self.boxes
            .iter()
            .find(|b| b.node_id == node_id && b.kind == InlineLayoutBoxKind::Inline)
            .map(|b| b.text_index)
    }

    /// The lines, each with the place where `text-overflow` cuts it: what is at or after it isn't
    /// shown.
    pub fn shown_lines(&self) -> impl Iterator<Item = (parley::Line<'_, TextBrush>, f32)> {
        self.layout.lines().enumerate().map(|(index, line)| {
            let end = self.cut.as_ref().and_then(|cut| cut.end_of(index));
            (line, end.unwrap_or(f32::INFINITY))
        })
    }

    /// Whether `node` is a box in a line that `text-overflow` cuts off before it.
    pub fn hides(&self, node: NodeId) -> bool {
        self.cut.as_ref().is_some_and(|cut| cut.hidden.contains(&node))
    }

    /// The byte index and node id of each box in document order.
    pub fn boxes_in_document_order(&self) -> impl Iterator<Item = (usize, NodeId)> + '_ {
        self.boxes.iter().map(|b| (b.text_index, b.node_id))
    }
}

pub use parley_web::{EDGE_CHAR, Edge, INLINE_BOX_CHAR, TextOffsetMap};

/// The two top bits of a node's id are free: they are of its version, which counts up from zero.
const START: u64 = 1 << 62;
const END: u64 = 1 << 63;

/// The id a box in a layout has that stands for an edge of the inline element `node`.
pub(crate) fn edge_id(node: NodeId, edge: Edge) -> u64 {
    node.as_u64()
        | match edge {
            Edge::Start => START,
            Edge::End => END,
        }
}

/// The inline element and which end of it a box in a layout stands for, if it is an edge.
pub fn edge_of(id: u64) -> Option<(NodeId, Edge)> {
    let edge = match id & (START | END) {
        START => Edge::Start,
        END => Edge::End,
        _ => return None,
    };
    Some((NodeId::from_u64(id & !(START | END)), edge))
}

impl std::fmt::Debug for TextLayout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TextLayout")
    }
}
