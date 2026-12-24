//! The automatic table layout: how wide a table's columns are when their contents have a say.
//!
//! The grid algorithm the rest of the table layout is built on shares spare room out evenly and
//! knows no percentages for this case. Here the widths are found as CSS Tables 3 describes them
//! (<https://drafts.csswg.org/css-tables-3/#width-distribution-algorithm>) and handed to the grid
//! as fixed tracks.

use taffy::{
    AvailableSpace, CompactLength, LayoutInput, LayoutPartialTree as _, LengthPercentage, Line,
    RequestedAxis, ResolveOrZero as _, RunMode, Size, SizingMode, TrackSizingFunction,
};

use super::resolve_calc_value;
use super::table::{TableCell, TableTreeWrapper};

/// The width a cell or a `<col>` asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Wanted {
    #[default]
    Auto,
    /// Of the whole cell, with its padding and border
    Length(f32),
    /// Of the table, from 0 to 1
    Percent(f32),
}

/// What a cell's style says about its width.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct CellWidth {
    pub(super) wanted: Wanted,
    pub(super) least: f32,
    pub(super) most: Option<f32>,
}

impl CellWidth {
    pub(super) fn of<S: taffy::CheapCloneStr>(style: &taffy::Style<S>) -> Self {
        let outer = match style.box_sizing {
            taffy::BoxSizing::BorderBox => 0.0,
            taffy::BoxSizing::ContentBox => {
                let padding = style.padding.resolve_or_zero(None, resolve_calc_value);
                let border = style.border.resolve_or_zero(None, resolve_calc_value);
                padding.left + padding.right + border.left + border.right
            }
        };
        let length = |size: CompactLength| {
            (size.tag() == CompactLength::LENGTH_TAG).then(|| size.value() + outer)
        };
        Self {
            wanted: match style.size.width.tag() {
                CompactLength::LENGTH_TAG => Wanted::Length(style.size.width.value() + outer),
                CompactLength::PERCENT_TAG => Wanted::Percent(style.size.width.value()),
                _ => Wanted::Auto,
            },
            least: length(style.min_size.width.into_raw()).unwrap_or(0.0),
            most: length(style.max_size.width.into_raw()),
        }
    }
}

impl From<&TrackSizingFunction> for Wanted {
    fn from(column: &TrackSizingFunction) -> Self {
        let most = column.max.into_raw();
        match most.tag() {
            CompactLength::LENGTH_TAG => Self::Length(most.value()),
            CompactLength::PERCENT_TAG => Self::Percent(most.value()),
            _ => Self::Auto,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Column {
    /// So wide that nothing in it sticks out
    min: f32,
    /// So wide that no line has to break
    max: f32,
    percent: Option<f32>,
    /// Whether a length was asked for
    is_fixed: bool,
}

impl Column {
    fn take_in(&mut self, min: f32, max: f32, wanted: Wanted) {
        self.min = self.min.max(min);
        match wanted {
            Wanted::Length(length) => {
                let max = length.max(min);
                self.max = if self.is_fixed { self.max.max(max) } else { max };
                self.is_fixed = true;
            }
            Wanted::Percent(percent) => {
                self.percent = Some(self.percent.unwrap_or(0.0).max(percent));
                self.max = self.max.max(max);
            }
            Wanted::Auto if self.is_fixed => {}
            Wanted::Auto => self.max = self.max.max(max),
        }
        self.max = self.max.max(self.min);
    }

    /// Its width if a percentage of `target` is all it goes by.
    fn share_of(&self, target: f32) -> Option<f32> {
        self.percent.map(|percent| (percent * target).max(self.min))
    }
}

/// Adds `extra` to the widths, each growing by its part of the weights.
fn add(widths: &mut [f32], extra: f32, weights: impl Iterator<Item = f32> + Clone) {
    let all: f32 = weights.clone().sum();
    if all <= 0.0 {
        return;
    }
    for (width, weight) in widths.iter_mut().zip(weights) {
        *width += extra * weight / all;
    }
}

/// Shares `target` out among the columns.
fn share_out(columns: &[Column], target: f32) -> Vec<f32> {
    let smallest: Vec<f32> = columns.iter().map(|column| column.min).collect();
    // Each of these is at least as wide as the one before.
    let with_percent = columns.iter().map(|c| c.share_of(target).unwrap_or(c.min));
    let with_fixed = columns.iter().map(|c| match c.share_of(target) {
        Some(width) => width,
        None if c.is_fixed => c.max,
        None => c.min,
    });
    let largest = columns.iter().map(|c| c.share_of(target).unwrap_or(c.max));
    let guesses: [Vec<f32>; 3] =
        [with_percent.collect(), with_fixed.collect(), largest.collect()];

    let mut below = smallest;
    for above in guesses {
        let (low, high): (f32, f32) = (below.iter().sum(), above.iter().sum());
        if target < high {
            let extra = (target - low).max(0.0);
            let room: Vec<f32> = above.iter().zip(&below).map(|(a, b)| a - b).collect();
            add(&mut below, extra, room.into_iter());
            return below;
        }
        below = above;
    }

    let extra = target - below.iter().sum::<f32>();
    let is_auto = |c: &Column| c.percent.is_none() && !c.is_fixed && c.max > 0.0;
    let is_fixed = |c: &Column| c.percent.is_none() && c.is_fixed && c.max > 0.0;
    if columns.iter().any(is_auto) {
        let weights = columns.iter().map(|c| if is_auto(c) { c.max } else { 0.0 });
        add(&mut below, extra, weights);
    } else if columns.iter().any(is_fixed) {
        let weights = columns.iter().map(|c| if is_fixed(c) { c.max } else { 0.0 });
        add(&mut below, extra, weights);
    } else if columns.iter().any(|c| c.percent.is_some_and(|percent| percent > 0.0)) {
        add(&mut below, extra, columns.iter().map(|c| c.percent.unwrap_or(0.0)));
    } else {
        add(&mut below, extra, columns.iter().map(|_| 1.0));
    }
    below
}

/// Widens the columns a cell spans until it fits.
fn span(columns: &mut [Column], min: f32, max: f32, wanted: Wanted) {
    if let Wanted::Percent(percent) = wanted {
        let taken: f32 = columns.iter().filter_map(|c| c.percent).sum();
        let is_free = |c: &Column| c.percent.is_none();
        let free = columns.iter().filter(|c| is_free(c)).count();
        let weight: f32 = columns.iter().filter(|c| is_free(c)).map(|c| c.max).sum();
        let left = percent - taken;
        if left > 0.0 && free > 0 {
            for column in columns.iter_mut().filter(|c| is_free(c)) {
                let part = if weight > 0.0 { column.max / weight } else { 1.0 / free as f32 };
                column.percent = Some(left * part);
            }
        }
    }
    if columns.iter().map(|c| c.min).sum::<f32>() < min {
        let widths = share_out(columns, min);
        for (column, width) in columns.iter_mut().zip(widths) {
            column.min = column.min.max(width);
            column.max = column.max.max(column.min);
        }
    }
    let max = match wanted {
        Wanted::Length(length) => length.max(min),
        _ => max.max(min),
    };
    if columns.iter().map(|c| c.max).sum::<f32>() < max {
        let widths = share_out(columns, max);
        for (column, width) in columns.iter_mut().zip(widths) {
            column.max = column.max.max(width);
        }
    }
}

/// The width at which every column with a percentage gets what its contents want.
fn widest(columns: &[Column]) -> f32 {
    let all: f32 = columns.iter().map(|c| c.max).sum();
    let mut percent = 0.0;
    let mut others = 0.0;
    let mut width = all;
    for column in columns {
        match column.percent {
            Some(part) if part > 0.0 => {
                let part = part.min(1.0 - percent);
                percent += part;
                if part > 0.0 {
                    width = width.max(column.max / part);
                }
            }
            _ => others += column.max,
        }
    }
    if percent > 0.0 && percent < 1.0 {
        width = width.max(others / (1.0 - percent));
    }
    width
}

impl TableTreeWrapper<'_, '_> {
    fn content_width(&mut self, cell: usize, space: AvailableSpace) -> f32 {
        let inputs = LayoutInput {
            run_mode: RunMode::ComputeSize,
            sizing_mode: SizingMode::ContentSize,
            axis: RequestedAxis::Horizontal,
            known_dimensions: Size::NONE,
            known_dimensions_are_definite: Size {
                width: true,
                height: true,
            },
            parent_size: Size::NONE,
            available_space: Size {
                width: space,
                height: AvailableSpace::MaxContent,
            },
            vertical_margins_are_collapsible: Line::FALSE,
        };
        self.compute_child_layout(cell.into(), inputs).size.width
    }

    /// Finds the columns' widths for the table's place and fixes them for the grid. Nothing to do
    /// for `table-layout: fixed`, whose columns do not ask their contents.
    pub(super) fn fit_columns(&mut self, inputs: &LayoutInput) {
        let context = std::sync::Arc::clone(&self.ctx);
        let Some(wanted) = &context.auto_columns else {
            return;
        };
        let style = &context.style;
        let mut columns = vec![Column::default(); style.grid_template_columns.len()];
        if columns.is_empty() {
            return;
        }
        for (column, wanted) in columns.iter_mut().zip(wanted) {
            column.take_in(0.0, 0.0, *wanted);
        }
        let spacing = style.gap.width.resolve_or_zero(None, resolve_calc_value);

        let mut spanning = Vec::new();
        for (index, cell) in context.cells.iter().enumerate() {
            let outset = cell.outset.left + cell.outset.right;
            let CellWidth { wanted, least, most } = cell.width;
            let min = self.content_width(index, AvailableSpace::MinContent);
            let min = min.max(least + outset);
            let mut max = self.content_width(index, AvailableSpace::MaxContent);
            if let Some(most) = most {
                max = max.min(most + outset);
            }
            let max = max.max(min);
            let wanted = match wanted {
                Wanted::Length(length) => Wanted::Length(length + outset),
                other => other,
            };
            if cell.colspan == 1 {
                if let Some(column) = columns.get_mut(usize::from(cell.column)) {
                    column.take_in(min, max, wanted);
                }
            } else {
                spanning.push((cell, min, max, wanted));
            }
        }
        spanning.sort_by_key(|(cell, ..): &(&TableCell, f32, f32, Wanted)| cell.colspan);
        for (cell, min, max, wanted) in spanning {
            let first = usize::from(cell.column).min(columns.len());
            let last = (first + usize::from(cell.colspan)).min(columns.len());
            let gaps = spacing * last.saturating_sub(first + 1) as f32;
            span(&mut columns[first..last], (min - gaps).max(0.0), (max - gaps).max(0.0), wanted);
        }

        let parent = inputs.parent_size.width;
        let padding = style.padding.resolve_or_zero(parent, resolve_calc_value);
        let border = style.border.resolve_or_zero(parent, resolve_calc_value);
        let frame = padding.left + padding.right + border.left + border.right;
        let around = frame + spacing * (columns.len() - 1) as f32;
        let own_frame = match style.box_sizing {
            taffy::BoxSizing::BorderBox => 0.0,
            taffy::BoxSizing::ContentBox => frame,
        };
        let asked = |size: CompactLength| match size.tag() {
            CompactLength::LENGTH_TAG => Some(size.value() + own_frame),
            CompactLength::PERCENT_TAG => parent.map(|parent| parent * size.value() + own_frame),
            _ => None,
        };
        let known = inputs.known_dimensions.width;
        let own = known.or_else(|| match inputs.sizing_mode {
            SizingMode::InherentSize => asked(style.size.width.into_raw()),
            SizingMode::ContentSize => None,
        });
        let smallest: f32 = columns.iter().map(|c| c.min).sum::<f32>() + around;
        let mut width = own.unwrap_or_else(|| {
            let largest = widest(&columns) + around;
            match inputs.available_space.width {
                AvailableSpace::Definite(space) => largest.min(space),
                AvailableSpace::MinContent => smallest,
                AvailableSpace::MaxContent => largest,
            }
        });
        if known.is_none() && inputs.sizing_mode == SizingMode::InherentSize {
            if let Some(most) = asked(style.max_size.width.into_raw()) {
                width = width.min(most);
            }
            if let Some(least) = asked(style.min_size.width.into_raw()) {
                width = width.max(least);
            }
        }
        let widths = share_out(&columns, width.max(smallest) - around);

        let mut style = style.clone();
        style.grid_template_columns = widths
            .into_iter()
            .map(|width| TrackSizingFunction::from(LengthPercentage::length(width)).into())
            .collect();
        self.style = Some(style);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(min: f32, max: f32, wanted: Wanted) -> Column {
        let mut column = Column::default();
        column.take_in(min, max, wanted);
        column
    }

    #[test]
    fn spare_room_goes_to_the_columns_by_what_they_hold() {
        let columns = [
            column(20.0, 100.0, Wanted::Auto),
            column(20.0, 300.0, Wanted::Auto),
        ];
        assert_eq!(share_out(&columns, 800.0), [200.0, 600.0]);
        // Between the smallest and the largest, by how far they can still grow.
        assert_eq!(share_out(&columns, 220.0), [60.0, 160.0]);
        assert_eq!(share_out(&columns, 40.0), [20.0, 20.0]);
    }

    #[test]
    fn lengths_and_percentages_come_first() {
        let columns = [
            column(20.0, 100.0, Wanted::Length(50.0)),
            column(20.0, 100.0, Wanted::Percent(0.5)),
            column(20.0, 100.0, Wanted::Auto),
        ];
        assert_eq!(share_out(&columns, 400.0), [50.0, 200.0, 150.0]);
    }

    #[test]
    fn a_cell_over_two_columns_widens_both() {
        let mut columns = [
            column(10.0, 30.0, Wanted::Auto),
            column(10.0, 60.0, Wanted::Auto),
        ];
        span(&mut columns, 40.0, 180.0, Wanted::Auto);
        let (min, max): (Vec<_>, Vec<_>) = columns.iter().map(|c| (c.min, c.max)).unzip();
        assert_eq!(min.iter().sum::<f32>().round(), 40.0);
        assert_eq!(max, [60.0, 120.0]);
    }
}
