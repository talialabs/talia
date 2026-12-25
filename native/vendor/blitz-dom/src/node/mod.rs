#![allow(clippy::module_inception)]

mod attributes;
#[cfg(feature = "custom-widget")]
mod custom_widget;
mod element;
mod node;
mod range;
pub(crate) mod scrollbar;
mod serialize;
mod stylo_data;
#[cfg(feature = "svg")]
mod svg;
#[cfg(feature = "svg")]
mod svg_geometry;
mod svg_names;
#[cfg(feature = "svg")]
mod svg_style;
mod text;

pub use crate::text::parley::{
    Edge, INLINE_BOX_CHAR, TextBrush, TextLayout, TextOffsetMap, edge_of,
};
pub(crate) use crate::text::parley::{InlineLayoutBox, InlineLayoutBoxKind};
pub use attributes::{Attribute, Attributes};
#[cfg(feature = "custom-widget")]
pub use custom_widget::{
    ComputedStyles, CustomWidgetData, CustomWidgetStatus, ProxyRenderContext, Widget,
};
pub(crate) use element::parse_classes;
pub use element::{
    CanvasData, DocumentData, ElementData, ImageData, ImageResourceData, LayoutData,
    ListItemLayout, ListItemLayoutPosition, Marker, RasterImageData, SpecialElementData,
    SpecialElementType, Status,
};
pub use node::*;
pub use range::{RANGE_THUMB, RangeInput};
pub use crate::layout::inline::TRIANGLE_SIZE;
pub use parley_web::Affinity;
pub use scrollbar::{ScrollbarColor, ScrollbarRef, ScrollbarWidth};
pub use stylo_data::ComputedStyleRef;
#[cfg(feature = "svg")]
pub use svg::{SvgImageData, SvgIntrinsicDimensions};
pub(crate) use svg_names::svg_attribute;
pub use text::{GeneratedTextInputEvent, TextInputData};
