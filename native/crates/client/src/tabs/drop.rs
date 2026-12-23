//! Dragging: what is under the pointer, whether a drop there changes anything, and where it puts
//! what is dragged (the web app's `layoutDrag.ts`; the tests replay its answers).

use super::*;

/// How close to the left, right or bottom edge of all panes a new column is made, …
const BAND: f64 = 10.0;
/// … and how far outside of it still.
const OUTSIDE: f64 = 16.0;

/// Where something is drawn, in points of the window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub left: f64,
    pub top: f64,
    pub right: f64,
    pub bottom: f64,
}

impl Frame {
    fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }

    /// The smallest frame around both.
    #[must_use]
    pub fn around(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
}

/// A pane as it is drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct PaneFrame {
    pub pane: String,
    pub frame: Frame,
    /// How high the row with its tabs is; under it the pane is split.
    pub head: f64,
    pub tabs: Vec<(String, Frame)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    /// The web app's workspace below. Nothing is dropped there without scrolling workspaces.
    Bottom,
}

/// What the pointer is over (`LayoutDropTarget`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Drop {
    /// A half of a pane, which is split.
    Side { pane: String, side: Direction },
    /// Among the tabs of a pane, counted without those that are dragged.
    Into { pane: String, index: Option<usize> },
    /// Beside all panes.
    Edge(Edge),
}

/// What is dragged.
#[derive(Clone, Copy, Debug)]
pub enum Dragged<'a> {
    /// Tabs of one pane.
    Tabs(&'a [String]),
    Content(&'a Content),
}

/// What is under the pointer (`resolveLayoutDropTarget`, and the place among the tabs of
/// `moveLayoutDrag`). `all` is the frame around all panes.
#[must_use]
pub fn under(x: f64, y: f64, panes: &[PaneFrame], all: Frame, dragged: Dragged) -> Option<Drop> {
    let within_y = y >= all.top && y <= all.bottom + OUTSIDE;
    let within_x = x >= all.left - OUTSIDE && x <= all.right + OUTSIDE;
    if within_y && x >= all.left - OUTSIDE && x < all.left + BAND {
        return Some(Drop::Edge(Edge::Left));
    }
    if within_y && x <= all.right + OUTSIDE && x > all.right - BAND {
        return Some(Drop::Edge(Edge::Right));
    }
    if within_x && y <= all.bottom + OUTSIDE && y > all.bottom - BAND {
        return Some(Drop::Edge(Edge::Bottom));
    }
    let pane = panes.iter().find(|pane| pane.frame.contains(x, y))?;
    let (id, frame) = (pane.pane.clone(), pane.frame);
    let top = frame.top + pane.head;
    if y < top {
        return Some(Drop::Into {
            pane: id,
            index: Some(place_among(x, pane, dragged)),
        });
    }
    // The nearest side in fractions, so that wide and high panes split both ways.
    let dx = (x - frame.left) / (frame.right - frame.left).max(1.0);
    let dy = (y - top) / (frame.bottom - top).max(1.0);
    let sides = [
        (Direction::Left, dx),
        (Direction::Right, 1.0 - dx),
        (Direction::Up, dy),
        (Direction::Down, 1.0 - dy),
    ];
    let nearest = { sides.into_iter() }.reduce(|best, one| if one.1 < best.1 { one } else { best });
    let (side, _) = nearest?;
    Some(Drop::Side { pane: id, side })
}

fn place_among(x: f64, pane: &PaneFrame, dragged: Dragged) -> usize {
    let stays = |id: &String| !matches!(dragged, Dragged::Tabs(tabs) if tabs.contains(id));
    let middles = { pane.tabs.iter() }
        .filter(|(id, _)| stays(id))
        .map(|(_, frame)| (frame.left + frame.right) / 2.0);
    middles.take_while(|middle| x >= *middle).count()
}

impl Layout {
    /// Where a drop puts what is dragged (`layoutDropDestination`).
    #[must_use]
    pub fn landing(&self, drop: &Drop) -> Option<Destination> {
        match drop {
            Drop::Side { pane, side } => {
                self.find_pane(pane)?;
                Some(Destination::Split {
                    pane: pane.clone(),
                    side: *side,
                    exact: true,
                })
            }
            Drop::Into { pane, index } => {
                self.find_pane(pane)?;
                Some(Destination::Pane {
                    pane: pane.clone(),
                    index: *index,
                })
            }
            Drop::Edge(edge) => {
                let workspace = self.workspace();
                let index = match edge {
                    Edge::Left => 0,
                    Edge::Right => workspace.columns.len(),
                    Edge::Bottom => return None,
                };
                Some(Destination::Column {
                    workspace: workspace.id.clone(),
                    index,
                })
            }
        }
    }

    /// Whether a drop changes anything (`isLayoutDropUseful`): not one of a tab where it is already,
    /// nor beside a pane or at the edge when it is alone there.
    #[must_use]
    pub fn is_useful(&self, dragged: Dragged, drop: &Drop) -> bool {
        if self.landing(drop).is_none() {
            return false;
        }
        let (at, moving) = match dragged {
            Dragged::Content(Content::Chat(_)) => return true,
            Dragged::Content(content) => {
                let Some(at) = self.find_content(content) else {
                    return true;
                };
                (at, vec![self.tab_at(at).id.as_str()])
            }
            Dragged::Tabs(tabs) => {
                let Some(at) = self.find(|tab| tabs.contains(&tab.id)) else {
                    return false;
                };
                let of_pane = self.pane_at(at).tabs.iter().map(|tab| tab.id.as_str());
                (
                    at,
                    of_pane
                        .filter(|id| tabs.iter().any(|tab| tab == id))
                        .collect(),
                )
            }
        };
        let here = self.pane_at(at);
        let alone = here.tabs.len() <= moving.len();
        match drop {
            Drop::Into { pane, .. } if *pane != here.id => true,
            Drop::Into { index: None, .. } => false,
            Drop::Into {
                index: Some(index), ..
            } => {
                let is_moving = |tab: &&Tab| moving.contains(&tab.id.as_str());
                let mut rest: Vec<&str> = { here.tabs.iter() }
                    .filter(|tab| !is_moving(tab))
                    .map(|tab| tab.id.as_str())
                    .collect();
                let index = (*index).min(rest.len());
                rest.splice(index..index, moving.iter().copied());
                { rest.iter().zip(&here.tabs) }.any(|(id, tab)| *id != tab.id)
            }
            Drop::Side { pane, .. } => !(alone && *pane == here.id),
            Drop::Edge(edge) => {
                let workspace = self.workspace();
                if self.workspace_at(at).id != workspace.id {
                    return true;
                }
                if alone && workspace.panes().count() <= 1 {
                    return false;
                }
                let column = match edge {
                    Edge::Left => workspace.columns.first(),
                    Edge::Right | Edge::Bottom => workspace.columns.last(),
                };
                let is_there =
                    |column: &Column| matches!(&*column.panes, [only] if only.id == here.id);
                !(alone && column.is_some_and(is_there))
            }
        }
    }

    /// Puts what is dragged there. A drop that changes nothing leaves all as it is
    /// (`commitLayoutDrop`).
    pub fn drop(&mut self, dragged: Dragged, drop: &Drop, ids: Ids) {
        let Some(to) = self.landing(drop).filter(|_| self.is_useful(dragged, drop)) else {
            return;
        };
        match dragged {
            Dragged::Tabs([only]) => self.move_tab(only, &to, ids),
            Dragged::Tabs(tabs) => self.move_tabs(tabs, &to, ids),
            Dragged::Content(content) => self.place(content.clone(), &to, ids),
        }
    }
}

#[cfg(test)]
mod tests;
