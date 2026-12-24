//! The Parley text backend.

pub(crate) mod document;
pub(crate) mod inline;
pub(crate) mod stylo_to_parley;

use blitz_traits::node_id::NodeId;

pub use inline::{Edge, INLINE_BOX_CHAR, TextLayout, TextOffsetMap, edge_of};
pub(crate) use inline::{EDGE_CHAR, InlineLayoutBox, InlineLayoutBoxKind, edge_id};

#[derive(Debug, Clone, Copy, Default, PartialEq)]
/// Parley Brush type for Blitz which contains the Blitz node id
pub struct TextBrush {
    /// The node id for the span
    pub id: NodeId,
}

impl TextBrush {
    pub(crate) fn from_id(id: NodeId) -> Self {
        Self { id }
    }
}
