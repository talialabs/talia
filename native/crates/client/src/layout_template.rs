//! The panes the user draws on Settings › Layout: columns of panes, each with its share
//! (`layoutTemplate.ts`; the tests replay its answers). Its only effect is how large a terminal
//! is below its chat and the other surfaces beside it ([`Template::companion_shares`]).
//!
//! Every edit gives back the template as it was where it cannot be done.

use serde::{Deserialize, Serialize};

use crate::tabs::Direction;

/// A pane or column is never dragged below this share.
const MIN_SHARE: f64 = 0.15;
/// What a pane put beside another takes of it.
pub const SPLIT_SHARE: f64 = 0.4;
/// A pane put on the bottom edge runs under every column at this height.
pub const BOTTOM_SHARE: f64 = 0.36;
/// Below this an added pane would be too small to show, so it is refused.
const MIN_ADDED_SHARE: f64 = 0.08;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PaneKind {
    Chat,
    Terminal,
    Diff,
    Files,
    Browser,
}

impl PaneKind {
    /// In the order they are offered.
    pub const ALL: [Self; 5] = [
        Self::Chat,
        Self::Terminal,
        Self::Diff,
        Self::Files,
        Self::Browser,
    ];

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Chat => "Chat",
            Self::Terminal => "Terminal",
            Self::Diff => "Diff",
            Self::Files => "Files",
            Self::Browser => "Browser",
        }
    }

    fn is_detail(self) -> bool {
        matches!(self, Self::Diff | Self::Files | Self::Browser)
    }
}

/// Whether the bottom pane of the first column runs under every column.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Span {
    #[default]
    Column,
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pane {
    pub kind: PaneKind,
    pub size: f64,
    #[serde(default)]
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Column {
    pub size: f64,
    pub panes: Vec<Pane>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Template {
    pub columns: Vec<Column>,
}

/// A pane by its column and its place in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Path {
    pub column: usize,
    pub pane: usize,
}

/// An edge of the whole layout that a pane can be put on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Bottom,
}

/// What the size control of a pane changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Height,
    Width,
}

impl Default for Template {
    /// The chat with a terminal below it (`DEFAULT_LAYOUT_TEMPLATE`).
    fn default() -> Self {
        let chat = Pane {
            kind: PaneKind::Chat,
            size: 0.64,
            span: Span::Column,
        };
        let terminal = Pane {
            kind: PaneKind::Terminal,
            size: 0.36,
            span: Span::Column,
        };
        Self {
            columns: vec![Column {
                size: 1.0,
                panes: vec![chat, terminal],
            }],
        }
    }
}

fn round(value: f64) -> f64 {
    (value * 10_000.0).round() / 10_000.0
}

/// Shares that add up to 1, rounded so that what is kept stays short.
fn rescale<T>(entries: &mut [T], size: impl Fn(&mut T) -> &mut f64) {
    let total: f64 = entries.iter_mut().map(|one| *size(one)).sum();
    #[expect(clippy::cast_precision_loss, reason = "a handful of panes")]
    let even = round(1.0 / entries.len() as f64);
    for one in entries {
        let kept = size(one);
        *kept = if total <= 0.0 {
            even
        } else {
            round(*kept / total)
        };
    }
}

fn new_pane(kind: PaneKind, size: f64) -> Pane {
    Pane {
        kind,
        size,
        span: Span::Column,
    }
}

fn new_column(kind: PaneKind, size: f64) -> Column {
    Column {
        size,
        panes: vec![new_pane(kind, 1.0)],
    }
}

impl Template {
    /// Whether it can be what was kept: something in every column, and shares that are shares.
    #[must_use]
    pub fn is_sound(&self) -> bool {
        let share = |size: f64| size > 0.0 && size <= 1.0;
        !self.columns.is_empty()
            && self.columns.iter().all(|column| {
                share(column.size)
                    && !column.panes.is_empty()
                    && column.panes.iter().all(|pane| share(pane.size))
            })
    }

    /// Sizes add up to 1 in each column and across them; only the last pane of the first column
    /// may run under all, and only while there is more than one column.
    #[must_use]
    pub fn normalized(mut self) -> Self {
        if self.columns.iter().all(|column| column.panes.is_empty()) {
            return self;
        }
        self.columns.retain(|column| !column.panes.is_empty());
        rescale(&mut self.columns, |column| &mut column.size);
        let several = self.columns.len() > 1;
        for (index, column) in self.columns.iter_mut().enumerate() {
            rescale(&mut column.panes, |pane| &mut pane.size);
            let last = column.panes.len() - 1;
            for (at, pane) in column.panes.iter_mut().enumerate() {
                if !(index == 0 && at == last && several) {
                    pane.span = Span::Column;
                }
            }
        }
        self
    }

    #[must_use]
    pub fn pane(&self, path: Path) -> Option<&Pane> {
        self.columns.get(path.column)?.panes.get(path.pane)
    }

    #[must_use]
    pub fn count(&self) -> usize {
        self.columns.iter().map(|column| column.panes.len()).sum()
    }

    /// The only chat pane cannot be removed or turned into something else.
    #[must_use]
    pub fn is_only_chat(&self, path: Path) -> bool {
        let panes = self.columns.iter().flat_map(|column| &column.panes);
        self.pane(path)
            .is_some_and(|pane| pane.kind == PaneKind::Chat)
            && panes.filter(|pane| pane.kind == PaneKind::Chat).count() == 1
    }

    /// Whether "Spans" applies: the bottom pane of the first column, with columns to run under.
    #[must_use]
    pub fn can_span(&self, path: Path) -> bool {
        self.columns.len() > 1
            && path.column == 0
            && self
                .columns
                .first()
                .is_some_and(|first| first.panes.len() > 1 && path.pane == first.panes.len() - 1)
    }

    /// The edit, unless it would squeeze a pane or column past the minimum.
    fn unless_cramped(&self, next: Self) -> Self {
        let cramped = next.columns.iter().any(|column| {
            column.size < MIN_ADDED_SHARE
                || column.panes.iter().any(|pane| pane.size < MIN_ADDED_SHARE)
        });
        if cramped { self.clone() } else { next }
    }

    /// With a pane of `kind` beside the one at `path`, taking `share` of it.
    #[must_use]
    pub fn split(&self, path: Path, side: Direction, kind: PaneKind, share: f64) -> Self {
        let Some(&pane) = self.pane(path) else {
            return self.clone();
        };
        let mut columns = self.columns.clone();
        let column = &mut columns[path.column];
        if matches!(side, Direction::Up | Direction::Down) {
            let mut kept = Pane {
                size: pane.size * (1.0 - share),
                ..pane
            };
            let mut added = new_pane(kind, pane.size * share);
            // A full-width pane stays the bottom one when something goes below it.
            if side == Direction::Down && pane.span == Span::Full {
                kept.span = Span::Column;
                added.span = Span::Full;
            }
            let pair = if side == Direction::Up {
                [added, kept]
            } else {
                [kept, added]
            };
            column.panes.splice(path.pane..=path.pane, pair);
        } else {
            let width = column.size;
            column.size = width * (1.0 - share);
            let at = path.column + usize::from(side == Direction::Right);
            columns.insert(at, new_column(kind, width * share));
        }
        self.unless_cramped(Self { columns }.normalized())
    }

    /// With a pane on an edge of the whole layout: left or right a column, at the bottom a pane
    /// that runs under every column.
    #[must_use]
    pub fn extend(&self, side: Side, kind: PaneKind) -> Self {
        let mut columns = self.columns.clone();
        if side == Side::Bottom {
            let Some(first) = columns.first_mut() else {
                return self.clone();
            };
            for pane in &mut first.panes {
                pane.size *= 1.0 - BOTTOM_SHARE;
                pane.span = Span::Column;
            }
            first.panes.push(Pane {
                span: Span::Full,
                ..new_pane(kind, BOTTOM_SHARE)
            });
        } else {
            for column in &mut columns {
                column.size *= 1.0 - SPLIT_SHARE;
            }
            let at = if side == Side::Left { 0 } else { columns.len() };
            columns.insert(at, new_column(kind, SPLIT_SHARE));
        }
        self.unless_cramped(Self { columns }.normalized())
    }

    /// Without a pane: its room goes to the one above it (or below), or its column's to the
    /// column on the left.
    #[must_use]
    pub fn remove(&self, path: Path) -> Self {
        let Some(&pane) = self.pane(path) else {
            return self.clone();
        };
        if self.count() <= 1 || self.is_only_chat(path) {
            return self.clone();
        }
        let mut columns = self.columns.clone();
        if columns[path.column].panes.len() == 1 {
            let gone = columns.remove(path.column);
            if let Some(heir) = columns.get_mut(path.column.saturating_sub(1)) {
                heir.size += gone.size;
            }
        } else {
            let panes = &mut columns[path.column].panes;
            panes.remove(path.pane);
            let heir = path.pane.saturating_sub(1);
            let bottom = heir == panes.len() - 1;
            panes[heir].size += pane.size;
            // The pane that takes the bottom place runs as wide as the one that had it.
            if pane.span == Span::Full && bottom {
                panes[heir].span = Span::Full;
            }
        }
        Self { columns }.normalized()
    }

    fn with_pane(&self, path: Path, change: impl FnOnce(&mut Pane)) -> Self {
        let mut next = self.clone();
        let pane = next.columns.get_mut(path.column);
        let Some(pane) = pane.and_then(|column| column.panes.get_mut(path.pane)) else {
            return next;
        };
        change(pane);
        next.normalized()
    }

    #[must_use]
    pub fn with_kind(&self, path: Path, kind: PaneKind) -> Self {
        if kind != PaneKind::Chat && self.is_only_chat(path) {
            return self.clone();
        }
        self.with_pane(path, |pane| pane.kind = kind)
    }

    #[must_use]
    pub fn with_span(&self, path: Path, span: Span) -> Self {
        if span == Span::Full && !self.can_span(path) {
            return self.clone();
        }
        self.with_pane(path, |pane| pane.span = span)
    }

    /// The divider below pane `index` of a column: `share` is the upper pane's part of the two.
    #[must_use]
    pub fn resize_pane_divider(&self, column: usize, index: usize, share: f64) -> Self {
        let mut next = self.clone();
        let panes = next.columns.get_mut(column);
        let Some(pair) = panes.and_then(|one| one.panes.get_mut(index..index + 2)) else {
            return next;
        };
        let Some((upper, lower)) = traded(pair[0].size, pair[1].size, share) else {
            return next;
        };
        (pair[0].size, pair[1].size) = (upper, lower);
        next.normalized()
    }

    /// The divider right of column `index`: `share` is the left column's part of the two.
    #[must_use]
    pub fn resize_column_divider(&self, index: usize, share: f64) -> Self {
        let mut next = self.clone();
        let Some(pair) = next.columns.get_mut(index..index + 2) else {
            return next;
        };
        let Some((left, right)) = traded(pair[0].size, pair[1].size, share) else {
            return next;
        };
        (pair[0].size, pair[1].size) = (left, right);
        next.normalized()
    }

    /// What the size control of a pane changes, and its share of that: its height where it shares
    /// its column, else its column's width, else nothing (a lone pane fills).
    #[must_use]
    pub fn measure(&self, path: Path) -> Option<(Axis, f64)> {
        let column = self.columns.get(path.column)?;
        let pane = column.panes.get(path.pane)?;
        if column.panes.len() > 1 {
            Some((Axis::Height, pane.size))
        } else {
            (self.columns.len() > 1).then_some((Axis::Width, column.size))
        }
    }

    /// With the pane's height, or its column's width, set; its neighbour makes room.
    #[must_use]
    pub fn with_share(&self, path: Path, share: f64) -> Self {
        let Some((axis, _)) = self.measure(path) else {
            return self.clone();
        };
        let (at, len) = match axis {
            Axis::Height => (path.pane, self.columns[path.column].panes.len()),
            Axis::Width => (path.column, self.columns.len()),
        };
        // The last one moves the divider before it.
        let last = at == len - 1;
        let index = if last { at - 1 } else { at };
        let pair = match axis {
            Axis::Height => {
                let panes = &self.columns[path.column].panes;
                panes[index].size + panes[index + 1].size
            }
            Axis::Width => self.columns[index].size + self.columns[index + 1].size,
        };
        let first = if last { pair - share } else { share };
        match axis {
            Axis::Height => self.resize_pane_divider(path.column, index, first / pair),
            Axis::Width => self.resize_column_divider(index, first / pair),
        }
    }

    /// The shares the template gives a terminal below the chat and a column of diffs, files or a
    /// browser beside it (`layoutTemplateCompanionShares`), in this order: the surfaces, the
    /// terminal. A kind it does not place keeps the built-in size.
    #[must_use]
    pub fn companion_shares(&self) -> (Option<f64>, Option<f64>) {
        let talks = |column: &Column| column.panes.iter().any(|one| one.kind == PaneKind::Chat);
        let Some(at) = self.columns.iter().position(talks) else {
            return (None, None);
        };
        let column = &self.columns[at];
        let of = |kind| column.panes.iter().find(|one| one.kind == kind);
        let terminal = of(PaneKind::Chat)
            .zip(of(PaneKind::Terminal))
            .map(|(chat, terminal)| terminal.size / (terminal.size + chat.size));
        let detail = self.columns.iter().enumerate().find(|(index, one)| {
            *index != at && one.panes.iter().any(|pane| pane.kind.is_detail())
        });
        let panel = detail.map(|(_, one)| one.size / (one.size + column.size));
        (panel, terminal)
    }
}

/// The two sizes on either side of a divider put at `share` of them.
fn traded(first: f64, second: f64, share: f64) -> Option<(f64, f64)> {
    if !share.is_finite() {
        return None;
    }
    let total = first + second;
    let minimum = MIN_SHARE.min(total / 2.0);
    let size = (share * total).min(total - minimum).max(minimum);
    Some((size, total - size))
}

/// A box in shares of the picture.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct Frame {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

/// A pane of the picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneSlot {
    pub path: Path,
    pub kind: PaneKind,
    pub frame: Frame,
    /// Its height in its column, else its column's width.
    pub badge: Option<f64>,
}

/// A line between two panes or columns that can be dragged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Divider {
    /// The column, for a line between two panes; the divider below pane `index` of it.
    pub column: Option<usize>,
    pub index: usize,
    /// Where the two it stands between are.
    pub pair: Frame,
    /// The first one's part of the two.
    pub share: f64,
}

/// Where each pane stands (`layoutTemplateSlots`): columns share the width; a full-width bottom
/// pane runs under every column, and the other columns fill the height above it.
#[must_use]
pub fn slots(template: &Template) -> (Vec<PaneSlot>, Vec<Divider>) {
    let columns = &template.columns;
    let full = columns.first().filter(|first| {
        columns.len() > 1
            && first.panes.len() > 1
            && first.panes.last().is_some_and(|one| one.span == Span::Full)
    });
    let full_height = full
        .and_then(|first| first.panes.last())
        .map_or(0.0, |one| one.size);
    let top_height = 1.0 - full_height;
    let (mut panes, mut dividers) = (Vec::new(), Vec::new());
    let mut left = 0.0;
    for (at, column) in columns.iter().enumerate() {
        let first = at == 0;
        let mut top = 0.0;
        let frames: Vec<Frame> = { column.panes.iter().enumerate() }
            .map(|(index, pane)| {
                if first && full.is_some() && index == column.panes.len() - 1 {
                    return Frame {
                        left: 0.0,
                        top: top_height,
                        width: 1.0,
                        height: full_height,
                    };
                }
                // The first column's panes keep their share of the whole height; the others
                // divide what is above the full-width pane.
                let height = if first {
                    pane.size
                } else {
                    pane.size * top_height
                };
                let frame = Frame {
                    left,
                    top,
                    width: column.size,
                    height,
                };
                top += height;
                frame
            })
            .collect();
        for (index, pane) in column.panes.iter().enumerate() {
            panes.push(PaneSlot {
                path: Path {
                    column: at,
                    pane: index,
                },
                kind: pane.kind,
                frame: frames[index],
                badge: if column.panes.len() > 1 {
                    Some(pane.size)
                } else {
                    (columns.len() > 1).then_some(column.size)
                },
            });
            let Some(next) = frames.get(index + 1) else {
                continue;
            };
            let current = frames[index];
            let from = current.left.min(next.left);
            let to = (current.left + current.width).max(next.left + next.width);
            dividers.push(Divider {
                column: Some(at),
                index,
                pair: Frame {
                    left: from,
                    top: current.top,
                    width: to - from,
                    height: next.top + next.height - current.top,
                },
                share: pane.size / (pane.size + column.panes[index + 1].size),
            });
        }
        if let Some(next) = columns.get(at + 1) {
            dividers.push(Divider {
                column: None,
                index: at,
                pair: Frame {
                    left,
                    top: 0.0,
                    width: column.size + next.size,
                    height: top_height,
                },
                share: column.size / (column.size + next.size),
            });
        }
        left += column.size;
    }
    (panes, dividers)
}

/// A dragged divider stops at a third, a half, two thirds or the whole when it is within a few
/// points of one (`snapToPreset`); `extent` is how long its two are on the screen.
#[must_use]
pub fn snapped(share: f64, extent: f64) -> f64 {
    let presets = [1.0 / 3.0, 1.0 / 2.0, 2.0 / 3.0, 1.0];
    let near = |preset: &f64| (share - preset).abs() * extent <= 12.0;
    presets.into_iter().find(near).unwrap_or(share)
}

/// How near an edge of the whole picture, inside it and outside, a dragged kind of pane is
/// meant for the edge (`resolveLayoutDropTarget`), in points.
const EDGE_INSIDE: f64 = 10.0;
const EDGE_OUTSIDE: f64 = 16.0;

/// Where a dragged kind of pane would land.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drop {
    /// Beside a pane, on this side of it.
    Split(Path, Direction),
    Edge(Side),
}

impl Drop {
    /// What the picture says at the place.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Edge(Side::Bottom) => "Full width",
            Self::Edge(_) => "New column",
            Self::Split(_, Direction::Left) => "Split left",
            Self::Split(_, Direction::Right) => "Split right",
            Self::Split(_, Direction::Up) => "Split up",
            Self::Split(_, Direction::Down) => "Split down",
        }
    }
}

/// What a point of the picture means to a dragged pane: an edge of the whole, else the nearest
/// side of the pane under it. `point` is from the picture's top left, `size` its own.
#[must_use]
pub fn drop_at(template: &Template, point: (f64, f64), size: (f64, f64)) -> Option<Drop> {
    let ((x, y), (width, height)) = (point, size);
    let within_y = (0.0..=height + EDGE_OUTSIDE).contains(&y);
    let within_x = (-EDGE_OUTSIDE..=width + EDGE_OUTSIDE).contains(&x);
    if within_y && (-EDGE_OUTSIDE..EDGE_INSIDE).contains(&x) {
        return Some(Drop::Edge(Side::Left));
    }
    if within_y && x <= width + EDGE_OUTSIDE && x > width - EDGE_INSIDE {
        return Some(Drop::Edge(Side::Right));
    }
    if within_x && y <= height + EDGE_OUTSIDE && y > height - EDGE_INSIDE {
        return Some(Drop::Edge(Side::Bottom));
    }
    let (x, y) = (x / width, y / height);
    let under = slots(template).0.into_iter().find(|slot| {
        let frame = slot.frame;
        (frame.left..=frame.left + frame.width).contains(&x)
            && (frame.top..=frame.top + frame.height).contains(&y)
    })?;
    let across = (x - under.frame.left) / under.frame.width;
    let down = (y - under.frame.top) / under.frame.height;
    let sides = [
        (Direction::Left, across),
        (Direction::Right, 1.0 - across),
        (Direction::Up, down),
        (Direction::Down, 1.0 - down),
    ];
    let near = sides.into_iter().min_by(|a, b| a.1.total_cmp(&b.1))?;
    Some(Drop::Split(under.path, near.0))
}

impl Template {
    /// With a pane of `kind` where it was dropped.
    #[must_use]
    pub fn dropped(&self, at: Drop, kind: PaneKind) -> Self {
        match at {
            Drop::Split(path, side) => self.split(path, side, kind, SPLIT_SHARE),
            Drop::Edge(side) => self.extend(side, kind),
        }
    }

    /// The part of the picture the dropped pane would take.
    #[must_use]
    pub fn zone(&self, at: Drop) -> Option<Frame> {
        let whole = |left, top, width, height| Frame {
            left,
            top,
            width,
            height,
        };
        Some(match at {
            Drop::Edge(Side::Left) => whole(0.0, 0.0, SPLIT_SHARE, 1.0),
            Drop::Edge(Side::Right) => whole(1.0 - SPLIT_SHARE, 0.0, SPLIT_SHARE, 1.0),
            Drop::Edge(Side::Bottom) => whole(0.0, 1.0 - BOTTOM_SHARE, 1.0, BOTTOM_SHARE),
            Drop::Split(path, side) => {
                let slot = slots(self).0.into_iter().find(|slot| slot.path == path)?;
                let mut frame = slot.frame;
                match side {
                    Direction::Left | Direction::Right => frame.width *= SPLIT_SHARE,
                    Direction::Up | Direction::Down => frame.height *= SPLIT_SHARE,
                }
                if side == Direction::Right {
                    frame.left += slot.frame.width - frame.width;
                }
                if side == Direction::Down {
                    frame.top += slot.frame.height - frame.height;
                }
                frame
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;

    fn read<T: serde::de::DeserializeOwned>(value: &Value) -> T {
        serde_json::from_value(value.clone()).expect("a recorded value")
    }

    fn edit(template: &Template, name: &str, args: &[Value]) -> Template {
        let at =
            |index: usize| usize::try_from(args[index].as_u64().expect("an index")).unwrap_or(0);
        let share = |index: usize| args[index].as_f64().expect("a share");
        let side = |name: &str| match name {
            "left" => Direction::Left,
            "right" => Direction::Right,
            "up" => Direction::Up,
            _ => Direction::Down,
        };
        let edge = |name: &str| match name {
            "left" => Side::Left,
            "right" => Side::Right,
            _ => Side::Bottom,
        };
        let word = |index: usize| args[index].as_str().expect("a word");
        match name {
            "split" => template.split(read(&args[0]), side(word(1)), read(&args[2]), share(3)),
            "extend" => template.extend(edge(word(0)), read(&args[1])),
            "remove" => template.remove(read(&args[0])),
            "kind" => template.with_kind(read(&args[0]), read(&args[1])),
            "span" => template.with_span(read(&args[0]), read(&args[1])),
            "divider" => template.resize_pane_divider(at(0), at(1), share(2)),
            "columns" => template.resize_column_divider(at(0), share(1)),
            "share" => template.with_share(read(&args[0]), share(1)),
            other => panic!("no edit {other}"),
        }
    }

    #[test]
    fn the_edits_of_the_panes_are_the_web_apps() {
        let walks: Vec<Vec<Value>> = serde_json::from_str(include_str!(
            "../tests/upstream/expected/layout-template.json"
        ))
        .expect("the recording");
        for (walk, steps) in walks.iter().enumerate() {
            let mut template = Template::default();
            for (step, one) in steps.iter().enumerate() {
                let name = one["edit"].as_str().expect("an edit");
                let args = one["args"].as_array().expect("its arguments");
                template = edit(&template, name, args);
                let wanted: Template = read(&one["template"]);
                let here = format!("walk {walk}, step {step}: {name} {args:?}");
                assert_eq!(template, wanted, "{here}");
                let (panel, terminal) = template.companion_shares();
                for (share, key) in [(terminal, "terminal"), (panel, "panel")] {
                    let wanted = one["shares"].get(key).and_then(Value::as_f64);
                    assert_eq!(share.is_some(), wanted.is_some(), "{key}: {here}");
                    let off = share.unwrap_or_default() - wanted.unwrap_or_default();
                    assert!(off.abs() < 1e-9, "{key}: {here}");
                }
                let columns = template.columns.iter().enumerate();
                let paths: Vec<Path> = columns
                    .flat_map(|(column, one)| {
                        (0..one.panes.len()).map(move |pane| Path { column, pane })
                    })
                    .collect();
                let recorded = one["panes"].as_array().expect("its panes");
                assert_eq!(paths.len(), recorded.len(), "{here}");
                for (path, wanted) in paths.into_iter().zip(recorded) {
                    assert_eq!(
                        template.is_only_chat(path),
                        wanted["onlyChat"] == true,
                        "{here}"
                    );
                    assert_eq!(template.can_span(path), wanted["spans"] == true, "{here}");
                    let measure = template.measure(path).map(|(axis, share)| {
                        let axis = match axis {
                            Axis::Height => "height",
                            Axis::Width => "width",
                        };
                        (axis, share)
                    });
                    let wanted = &wanted["measure"];
                    let wanted = wanted["axis"].as_str().zip(wanted["share"].as_f64());
                    assert_eq!(measure, wanted, "{here}");
                }
            }
        }
    }
}
