//! `text-overflow`: lines too long for their box end in "…".

use blitz_traits::node_id::NodeId;
use parley::{Layout, Line, PositionedLayoutItem, TextStyle, WhiteSpaceCollapse};
use parley_web::{CaseTransform, InlineBuilder};
use style::computed_values::direction::T as Direction;
use style::computed_values::overflow_x::T as Overflow;
use style::values::specified::text::TextOverflowSide;
use stylo_taffy::CopyStyleGetters as _;

use crate::BaseDocument;
use crate::layout::LayoutPassState;
use crate::node::{TextBrush, TextLayout};
use crate::text::parley::{edge_of, stylo_to_parley};

/// The lines of a text that are cut short, and what stands for the rest of them.
/// Everything is in the text layout's coordinates.
#[derive(Clone)]
pub struct CutLines {
    /// What the lines end in, on a line of its own.
    pub ellipsis: Layout<TextBrush>,
    /// The index of each line cut short and where: nothing at or after that place is shown.
    pub ends: Vec<(usize, f32)>,
    /// The boxes in the lines that lie after the cut.
    pub hidden: Vec<NodeId>,
}

impl CutLines {
    /// Where the line ends, if it is cut short.
    pub fn end_of(&self, line: usize) -> Option<f32> {
        let found = self.ends.iter().find(|(index, _)| *index == line);
        found.map(|(_, end)| *end)
    }
}

/// Lays out `text` on a single line as text of `node`.
pub(crate) fn line_of(
    doc: &mut BaseDocument,
    node: NodeId,
    mut style: TextStyle<'_, '_, TextBrush>,
    text: &str,
) -> Option<Layout<TextBrush>> {
    style.white_space_collapse = WhiteSpaceCollapse::Preserve;
    let scale = doc.viewport.scale();
    let mut font_ctx = doc.font_ctx.lock().ok()?;
    let runs = doc
        .layout_ctx
        .style_run_builder(&mut font_ctx, scale, true);
    let mut builder = InlineBuilder::new(
        runs,
        &mut doc.inline_scratch,
        style,
        CaseTransform::NONE,
        String::new(),
    );
    builder.push_generated_text(node.as_u64(), text);
    let mut layout = Layout::new();
    builder.build_into(&mut layout);
    layout.break_all_lines(None);
    Some(layout)
}

impl LayoutPassState<'_> {
    /// Finds the lines of `root`'s text that are wider than `width` and have to end in an
    /// ellipsis.
    pub(super) fn cut_lines(
        &mut self,
        root: NodeId,
        text: &TextLayout,
        width: f32,
    ) -> Option<Box<CutLines>> {
        // Rounding makes text that fits exactly a hair wider than its box.
        let is_long = |line: &Line<'_, TextBrush>| {
            let metrics = line.metrics();
            metrics.offset + metrics.advance - metrics.hanging_advance > width + 0.05
        };
        if !text.layout.lines().any(|line| is_long(&line)) {
            return None;
        }
        let node = &self.nodes[root];
        // Text beside blocks is in an anonymous block, which stands for its parent here.
        let holder = if node.is_anonymous() {
            &self.nodes[node.parent?]
        } else {
            node
        };
        let styles = (*holder.primary_styles()?).clone();
        let ending = match &styles.get_text().text_overflow.second {
            _ if styles.get_box().overflow_x == Overflow::Visible => return None,
            // The end of right-to-left text is on the left, where nothing is cut yet.
            _ if styles.clone_direction() == Direction::Rtl => return None,
            TextOverflowSide::Clip => return None,
            TextOverflowSide::Ellipsis => String::from("…"),
            TextOverflowSide::String(string) => string.as_ref().to_string(),
        };
        let style = stylo_to_parley::style(root, &styles);
        let ellipsis = line_of(self, root, style, &ending)?;

        let mut cut = CutLines {
            ellipsis,
            ends: Vec::new(),
            hidden: Vec::new(),
        };
        let taken = cut.ellipsis.full_width();
        for (index, line) in text.layout.lines().enumerate() {
            if is_long(&line) {
                let end = cut_line(&line, width, taken, &mut cut.hidden);
                cut.ends.push((index, end));
            }
        }
        Some(Box::new(cut))
    }
}

/// Finds the place where a line has to end so that an ellipsis `taken` wide fits before `width`.
/// As in Chromium, letters are cut off one by one, a box is shown whole or not at all, and the
/// first thing on the line always stays.
fn cut_line(
    line: &Line<'_, TextBrush>,
    width: f32,
    taken: f32,
    hidden: &mut Vec<NodeId>,
) -> f32 {
    let items: Vec<PositionedLayoutItem<'_, TextBrush>> = line
        .items()
        .filter(|item| {
            !matches!(item, PositionedLayoutItem::InlineBox(ibox) if edge_of(ibox.id).is_some())
        })
        .collect();
    for (at, item) in items.iter().enumerate().rev() {
        let is_first = at == 0;
        let (start, advance) = match item {
            PositionedLayoutItem::GlyphRun(run) => (run.offset(), run.advance()),
            PositionedLayoutItem::InlineBox(ibox) => (ibox.x, ibox.width),
        };
        let room = width - start - taken;
        if room >= advance {
            return start + advance;
        }
        match item {
            PositionedLayoutItem::GlyphRun(run) => {
                let mut fits = 0.0;
                for (nth, glyph) in run.glyphs().enumerate() {
                    if fits + glyph.advance > room && !(is_first && nth == 0) {
                        break;
                    }
                    fits += glyph.advance;
                }
                if fits > 0.0 {
                    return start + fits;
                }
            }
            PositionedLayoutItem::InlineBox(ibox) => {
                if is_first {
                    return start + advance;
                }
                hidden.push(NodeId::from_u64(ibox.id));
            }
        }
    }
    0.0
}
