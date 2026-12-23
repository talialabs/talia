//! How wide columns and how high panes are.

use super::*;

/// The narrowest a column can be read, in points.
pub const READABLE: f64 = 420.0;
const NARROWEST: f64 = 0.2;
const LOWEST: f64 = 0.1;
const PRESETS: [f64; 4] = [1.0 / 3.0, 1.0 / 2.0, 2.0 / 3.0, 1.0];

/// The setting "When there's no room". The first is the web app's, unless its workspaces scroll.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NoRoom {
    #[default]
    Shrink,
    ShrinkThenScroll,
    Scroll,
}

/// What a thread opens beside itself, and below.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Companion {
    Panel,
    Terminal,
}

/// The share it takes of its chat (`DEFAULT_LAYOUT_COMPANION_SIZES`).
#[must_use]
pub fn companion_share(kind: Companion) -> f64 {
    match kind {
        Companion::Panel => 0.45,
        Companion::Terminal => 1.0 / 3.0,
    }
}

/// In shares of the strip of all columns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

/// Where a pane is drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    pub pane: String,
    pub rect: Rect,
    /// Whether it has a neighbour there: a gap is only between two panes.
    pub left: bool,
    pub right: bool,
    pub above: bool,
    pub below: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Slots {
    pub slots: Vec<Slot>,
    /// Of the strip, in windows: 1 while all of it is seen.
    pub width: f64,
    pub fits: bool,
    /// How many points a column's width of 1 is.
    pub unit: f64,
}

fn sum(values: impl Iterator<Item = f64>) -> f64 {
    values.fold(0.0, |sum, one| sum + one)
}

impl Workspace {
    /// Where each pane goes in a window of this width (`selectLayoutPaneSlots`).
    #[must_use]
    pub fn slots(&self, window: f64, no_room: NoRoom) -> Slots {
        let lone = self.columns.len() == 1;
        let weights: Vec<f64> = if lone {
            vec![1.0]
        } else {
            self.columns.iter().map(|column| column.width).collect()
        };
        let total = sum(weights.iter().copied());
        let arranged = self.camera.unwrap_or(window);
        let narrowest = weights.iter().copied().fold(f64::INFINITY, f64::min);
        let widest = weights.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let mut unit = if no_room == NoRoom::Shrink {
            if total > 0.0 { window / total } else { window }
        } else if total * arranged <= arranged + 0.5 {
            let readable = if lone || narrowest <= 0.0 {
                0.0
            } else {
                READABLE.min(narrowest * arranged) / narrowest
            };
            window.max(readable)
        } else {
            arranged.max(window / total)
        };
        if widest > 0.0 {
            unit = unit.min(window / widest);
        }
        let points = total * unit;
        let strip = match window.max(points) {
            0.0 => 1.0,
            strip => strip,
        };
        let mut slots = Vec::new();
        let mut left = 0.0;
        for ((index, column), weight) in self.columns.iter().enumerate().zip(&weights) {
            let width = (weight * unit) / strip;
            let mut top = 0.0;
            for (row, pane) in column.panes.iter().enumerate() {
                slots.push(Slot {
                    pane: pane.id.clone(),
                    rect: Rect {
                        left,
                        top,
                        width,
                        height: pane.size,
                    },
                    left: index > 0,
                    right: index + 1 < self.columns.len(),
                    above: row > 0,
                    below: row + 1 < column.panes.len(),
                });
                top += pane.size;
            }
            left += width;
        }
        Slots {
            slots,
            width: if window > 0.0 { strip / window } else { 1.0 },
            fits: points <= window + 0.5,
            unit,
        }
    }
}

/// How far an edge between two panes or columns goes, in shares.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    pub least: f64,
    pub most: f64,
}

/// The lowest a pane is made by hand, in points.
const LOWEST_PANE: f64 = 240.0;
/// A key moves an edge at least this far, in points.
const STEP: f64 = 12.0;

impl Room {
    /// For a column in a window of this width (`columnBounds`).
    #[must_use]
    pub fn of_column(window: f64) -> Self {
        Self {
            least: NARROWEST.max(READABLE / window),
            most: 1.0,
        }
    }

    #[must_use]
    pub fn hold(self, share: f64) -> f64 {
        self.least.max(self.most.min(share))
    }

    /// The next of a third, a half, two thirds and all that an arrow key goes to (`stepPreset`).
    /// `extent` is how many points a share of 1 is.
    #[must_use]
    pub fn step(self, share: f64, grows: bool, extent: f64) -> f64 {
        let way = if grows { 1.0 } else { -1.0 };
        let goes_to = |preset: &f64| {
            let next = self.hold(*preset);
            let there = (preset - share) * way > 0.0 && (next - share) * way * extent >= STEP;
            there.then_some(next)
        };
        let next = if grows {
            PRESETS.iter().find_map(goes_to)
        } else {
            PRESETS.iter().rev().find_map(goes_to)
        };
        next.unwrap_or(share)
    }
}

impl Layout {
    /// How far the edge between a pane and the one below goes, in a column of this height
    /// (`paneBounds`). None for the last one.
    #[must_use]
    pub fn room_of_pane(&self, pane: &str, height: f64) -> Option<Room> {
        let at = self.find_pane(pane)?;
        let panes = &self.column_at(at).panes;
        let pair = panes[at.pane].size + panes.get(at.pane + 1)?.size;
        let least = LOWEST.max(LOWEST_PANE / height).min(pair / 2.0);
        Some(Room {
            least,
            most: pair - least,
        })
    }

    /// What follows every change: columns that came share the room, those that stay take back what
    /// one that went had, and what changed is remembered at this width of the window
    /// (`arrangeLayoutChange`).
    pub fn arrange(&mut self, before: &Self, window: f64, no_room: NoRoom) {
        self.fit(before, window, no_room);
        self.pin(before, window);
    }

    /// `fitLayoutColumns`.
    pub fn fit(&mut self, before: &Self, window: f64, no_room: NoRoom) {
        if window <= 0.0 {
            return;
        }
        let floor = match no_room {
            NoRoom::Shrink => 0.0,
            NoRoom::ShrinkThenScroll => NARROWEST.max(READABLE / window),
            NoRoom::Scroll => NARROWEST,
        };
        for workspace in &mut self.workspaces {
            let old = before.workspaces.iter().find(|one| one.id == workspace.id);
            let old = old.map_or(&[][..], |old| &old.columns);
            let was_there = |id: &str| old.iter().any(|column| column.id == id);
            let columns = &mut workspace.columns;
            let came = columns.iter().any(|column| !was_there(&column.id));
            let went = { old.iter() }.any(|old| columns.iter().all(|column| column.id != old.id));
            if !came && !went {
                continue;
            }
            let mut widths: Vec<f64> = columns.iter().map(|column| column.width).collect();
            if let [only] = &mut *widths {
                *only = 1.0;
            } else {
                // A lone column filled the window, whatever its width says.
                if let [lone] = old
                    && let Some(index) = columns.iter().position(|column| column.id == lone.id)
                {
                    widths[index] = 1.0;
                }
                let kept = || {
                    columns
                        .iter()
                        .zip(&widths)
                        .filter(|(column, _)| was_there(&column.id))
                };
                let average = match kept().count() {
                    0 => 1.0,
                    count => sum(kept().map(|(_, width)| *width)) / count as f64,
                };
                if no_room != NoRoom::Scroll {
                    for (column, width) in columns.iter().zip(&mut widths) {
                        if !was_there(&column.id) {
                            *width = average;
                        }
                    }
                    let total = sum(widths.iter().copied());
                    let scale = if total > 1.0 || went {
                        1.0 / total
                    } else {
                        1.0
                    };
                    for width in &mut widths {
                        *width = floor.max(*width * scale);
                    }
                }
            }
            for (column, width) in columns.iter_mut().zip(widths) {
                if (width - column.width).abs() >= 1e-4 {
                    column.width = width;
                }
            }
        }
    }

    /// `arrangeLayoutWorkspaces`.
    pub fn pin(&mut self, before: &Self, window: f64) {
        if window <= 0.0 {
            return;
        }
        for workspace in &mut self.workspaces {
            let old = before.workspaces.iter().find(|one| one.id == workspace.id);
            let unchanged = workspace.camera.is_some()
                && old.is_some_and(|old| {
                    old.columns.len() == workspace.columns.len()
                        && workspace.columns.iter().all(|column| {
                            let same =
                                |old: &Column| old.id == column.id && old.width == column.width;
                            old.columns.iter().any(same)
                        })
                });
            if !unchanged && !workspace.columns.is_empty() {
                workspace.camera = Some(window);
            }
        }
    }

    fn find_column(&self, column: &str) -> Option<(usize, usize)> {
        let columns = |(index, one): (usize, &Workspace)| {
            let at = one.columns.iter().position(|one| one.id == column)?;
            Some((index, at))
        };
        self.workspaces.iter().enumerate().find_map(columns)
    }

    pub fn resize_column(&mut self, column: &str, width: f64) {
        if let Some((workspace, column)) = self.find_column(column).filter(|_| width.is_finite()) {
            self.workspaces[workspace].columns[column].width = NARROWEST.max(width);
        }
    }

    /// Drags a column's right edge (`resizeLayoutColumnEdge`). `width` is in shares of `window`;
    /// `unit` is how many points a width of 1 was drawn at.
    pub fn drag_edge(&mut self, column: &str, width: f64, no_room: NoRoom, window: f64, unit: f64) {
        let before = self.clone();
        let Some((workspace, index)) = self.find_column(column) else {
            return;
        };
        let scale = unit / window;
        if scale != 1.0 {
            for column in &mut self.workspaces[workspace].columns {
                column.width *= scale;
            }
        }
        match &mut self.workspaces[workspace].columns[index..] {
            [one, next, ..] if no_room == NoRoom::Shrink && width.is_finite() => {
                let pair = one.width + next.width;
                let floor = NARROWEST.min(pair / 2.0);
                one.width = (pair - floor).min(floor.max(width));
                next.width = pair - one.width;
            }
            _ => self.resize_column(column, width),
        }
        self.pin(&before, window);
    }

    /// The next of the widths a third, a half, two thirds and all.
    pub fn cycle_width(&mut self, column: &str) {
        let Some((workspace, index)) = self.find_column(column) else {
            return;
        };
        let columns = &self.workspaces[workspace].columns;
        if columns.len() > 1 {
            let wider = |preset: &&f64| **preset > columns[index].width + 1e-3;
            let next = *PRESETS.iter().find(wider).unwrap_or(&PRESETS[0]);
            self.resize_column(column, next);
        }
    }

    /// Resizes a pane; the one below it, or above the last one, takes the difference.
    pub fn resize_pane(&mut self, pane: &str, size: f64) {
        let Some(at) = self.find_pane(pane).filter(|_| size.is_finite()) else {
            return;
        };
        let panes = &mut self.workspaces[at.workspace].columns[at.column].panes;
        if panes.len() < 2 {
            return;
        }
        let other = if at.pane + 1 < panes.len() {
            at.pane + 1
        } else {
            at.pane - 1
        };
        let pair = panes[at.pane].size + panes[other].size;
        let least = LOWEST.min(pair / 2.0);
        let size = least.max((pair - least).min(size));
        if (size - panes[at.pane].size).abs() >= 1e-6 {
            panes[at.pane].size = size;
            panes[other].size = pair - size;
        }
    }

    /// The share a surface has of its chat, while it stands beside it or below it
    /// (`measureLayoutBeside`).
    #[must_use]
    pub fn share_of(
        &self,
        surface: &str,
        chat: &str,
        kind: Companion,
        no_room: NoRoom,
    ) -> Option<f64> {
        let (surface, chat) = (self.find_tab(surface)?, self.find_tab(chat)?);
        if surface.workspace != chat.workspace || surface.is_same_pane(chat) {
            return None;
        }
        if kind == Companion::Terminal {
            let sizes = (self.pane_at(surface).size, self.pane_at(chat).size);
            return surface
                .is_same_column(chat)
                .then(|| sizes.0 / (sizes.0 + sizes.1));
        }
        if surface.column != chat.column + 1 {
            return None;
        }
        let widths = (self.column_at(surface).width, self.column_at(chat).width);
        Some(match no_room {
            NoRoom::Scroll => widths.0,
            _ => widths.0 / (widths.0 + widths.1),
        })
    }

    /// Gives a surface that was just opened beside or below its chat its share of the two
    /// (`shareLayoutBeside`). `floor` is the narrowest a column may get.
    pub fn share(
        &mut self,
        surface: &str,
        chat: &str,
        kind: Companion,
        share: f64,
        no_room: NoRoom,
        floor: f64,
    ) {
        let (Some(surface), Some(chat)) = (self.find_tab(surface), self.find_tab(chat)) else {
            return;
        };
        if surface.is_same_pane(chat) {
            return;
        }
        let part = 0.15_f64.max(0.85_f64.min(share));
        if kind == Companion::Terminal {
            if surface.is_same_column(chat) {
                let pair = self.pane_at(surface).size + self.pane_at(chat).size;
                let pane = self.pane_at(chat).id.clone();
                self.resize_pane(&pane, pair * (1.0 - part));
            }
            return;
        }
        let column = self.column_at(surface).id.clone();
        if no_room == NoRoom::Scroll {
            self.resize_column(&column, share);
            return;
        }
        let pair = self.column_at(surface).width + self.column_at(chat).width;
        let beside = self.column_at(chat).id.clone();
        self.resize_column(&beside, floor.max(pair * (1.0 - part)));
        self.resize_column(&column, floor.max(pair * part));
    }
}
