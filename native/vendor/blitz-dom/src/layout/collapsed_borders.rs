//! The collapsing border model (CSS 2.1 §17.6.2): one border on each edge of a table's grid, the
//! winner among those of the cells, rows, row groups and the table that meet there.

use blitz_traits::node_id::NodeId;
use style::color::AbsoluteColor;
use style::values::computed::BorderStyle;
use stylo_taffy::CopyStyleGetters;

use super::table::{TableCell, TableRow, side_width};
use crate::BaseDocument;

/// The border on one edge of the grid. `style` is never `none` or `hidden`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CollapsedBorder {
    pub width: f32,
    pub style: BorderStyle,
    pub color: AbsoluteColor,
}

/// What a box asks for on one edge, and how close to the edge it is (a cell beats its row).
#[derive(Clone, Copy)]
struct Claim {
    border: CollapsedBorder,
    rank: u8,
}

impl Claim {
    /// Whether this claim takes the edge from the one that holds it. Between equals the one that
    /// came first keeps it, which is the box further to the top or left.
    fn beats(&self, holder: &Self) -> bool {
        let (new, old) = (&self.border, &holder.border);
        if old.style == BorderStyle::Hidden || new.style == BorderStyle::None {
            return false;
        }
        if new.style == BorderStyle::Hidden || old.style == BorderStyle::None {
            return true;
        }
        if new.width != old.width {
            return new.width > old.width;
        }
        (new.style, self.rank) > (old.style, holder.rank)
    }
}

/// The borders of a table's grid, by the line they lie on.
#[derive(Debug, Clone, Default)]
pub struct CollapsedBorders {
    rows: usize,
    columns: usize,
    /// `columns` borders for each of the `rows + 1` lines between rows
    horizontal: Vec<Option<CollapsedBorder>>,
    /// `columns + 1` borders for each row
    vertical: Vec<Option<CollapsedBorder>>,
}

impl CollapsedBorders {
    /// The border on the line above row `line` (or below the last one), at `column`.
    pub fn horizontal(&self, line: usize, column: usize) -> Option<&CollapsedBorder> {
        (column < self.columns)
            .then(|| self.horizontal.get(line * self.columns + column)?.as_ref())
            .flatten()
    }

    /// The border on the line before column `line` (or after the last one), at `row`.
    pub fn vertical(&self, row: usize, line: usize) -> Option<&CollapsedBorder> {
        (line <= self.columns)
            .then(|| self.vertical.get(row * (self.columns + 1) + line)?.as_ref())
            .flatten()
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    pub fn columns(&self) -> usize {
        self.columns
    }

    /// The widths a cell gives to its edges: half of each border that lies on them.
    fn of_cell(&self, cell: &TableCell) -> taffy::Rect<f32> {
        let (row, column) = (cell.row as usize, cell.column as usize);
        let end = (row + cell.rowspan as usize, column + cell.colspan as usize);
        self.around((row, column), end)
    }

    /// The outer half of the borders around the table.
    pub(super) fn of_table(&self) -> taffy::Rect<f32> {
        self.around((0, 0), (self.rows, self.columns))
    }

    /// Half of the widest border on each side of a part of the grid.
    fn around(
        &self,
        (row, column): (usize, usize),
        (row_end, column_end): (usize, usize),
    ) -> taffy::Rect<f32> {
        let (row_end, column_end) = (row_end.min(self.rows), column_end.min(self.columns));
        let widest = |borders: &mut dyn Iterator<Item = Option<&CollapsedBorder>>| {
            borders.flatten().fold(0.0_f32, |width, b| width.max(b.width)) / 2.0
        };
        taffy::Rect {
            left: widest(&mut (row..row_end).map(|r| self.vertical(r, column))),
            right: widest(&mut (row..row_end).map(|r| self.vertical(r, column_end))),
            top: widest(&mut (column..column_end).map(|c| self.horizontal(row, c))),
            bottom: widest(&mut (column..column_end).map(|c| self.horizontal(row_end, c))),
        }
    }

    /// Settles every edge of the grid, and gives each cell the widths that are left for it.
    pub(super) fn resolve(
        doc: &BaseDocument,
        table: NodeId,
        cells: &mut [TableCell],
        rows: &[TableRow],
        columns: usize,
    ) -> Self {
        let none = Claim {
            border: CollapsedBorder {
                width: 0.0,
                style: BorderStyle::None,
                color: AbsoluteColor::TRANSPARENT_BLACK,
            },
            rank: 0,
        };
        let mut horizontal = vec![none; (rows.len() + 1) * columns];
        let mut vertical = vec![none; rows.len() * (columns + 1)];
        // One box's four borders, on the edges around the part of the grid it covers.
        let mut claim = |node: NodeId, rank: u8, from: (usize, usize), to: (usize, usize)| {
            let to = (to.0.min(rows.len()), to.1.min(columns));
            let Some([top, right, bottom, left]) = sides(doc, node) else {
                return;
            };
            let mut take = |edge: Option<&mut Claim>, border: CollapsedBorder| {
                let new = Claim { border, rank };
                if let Some(edge) = edge.filter(|edge| new.beats(edge)) {
                    *edge = new;
                }
            };
            if from.0 >= to.0 || from.1 >= to.1 {
                return;
            }
            for column in from.1..to.1 {
                take(horizontal.get_mut(from.0 * columns + column), top);
                take(horizontal.get_mut(to.0 * columns + column), bottom);
            }
            for row in from.0..to.0 {
                take(vertical.get_mut(row * (columns + 1) + from.1), left);
                take(vertical.get_mut(row * (columns + 1) + to.1), right);
            }
        };
        for cell in cells.iter() {
            let (row, column) = (cell.row as usize, cell.column as usize);
            let end = (row + cell.rowspan as usize, column + cell.colspan as usize);
            claim(cell.node_id, 3, (row, column), end);
        }
        let mut group: Option<(NodeId, usize)> = None;
        for (index, row) in rows.iter().enumerate() {
            claim(row.node_id, 2, (index, 0), (index + 1, columns));
            if group.map(|(id, _)| id) != row.group {
                if let Some((id, start)) = group {
                    claim(id, 1, (start, 0), (index, columns));
                }
                group = row.group.map(|id| (id, index));
            }
        }
        if let Some((id, start)) = group {
            claim(id, 1, (start, 0), (rows.len(), columns));
        }
        claim(table, 0, (0, 0), (rows.len(), columns));

        let settled = |claims: Vec<Claim>| {
            claims
                .into_iter()
                .map(|claim| (claim.border.width > 0.0).then_some(claim.border))
                .collect()
        };
        let borders = Self {
            rows: rows.len(),
            columns,
            horizontal: settled(horizontal),
            vertical: settled(vertical),
        };
        for cell in cells {
            let used = borders.of_cell(cell);
            let own = sides(doc, cell.node_id).map_or(taffy::Rect::ZERO, |[t, r, b, l]| {
                taffy::Rect { left: l.width, right: r.width, top: t.width, bottom: b.width }
            });
            cell.outset = taffy::Rect {
                left: used.left - own.left,
                right: used.right - own.right,
                top: used.top - own.top,
                bottom: used.bottom - own.bottom,
            };
            cell.set_border(used);
        }
        borders
    }
}

/// A box's own borders: top, right, bottom, left.
fn sides(doc: &BaseDocument, node: NodeId) -> Option<[CollapsedBorder; 4]> {
    let style = doc.get_node(node)?.primary_styles()?;
    let current_color = style.clone_color();
    let border = style.get_border();
    let side = |width, style: BorderStyle, color: &style::values::computed::Color| CollapsedBorder {
        width: side_width(width, style),
        style,
        color: color.resolve_to_absolute(&current_color),
    };
    Some([
        side(border.border_top_width.0, border.border_top_style, &border.border_top_color),
        side(border.border_right_width.0, border.border_right_style, &border.border_right_color),
        side(border.border_bottom_width.0, border.border_bottom_style, &border.border_bottom_color),
        side(border.border_left_width.0, border.border_left_style, &border.border_left_color),
    ])
}
