//! The map moved and made larger by hand, and what stays where it was when a stack opens. All of
//! it in the coordinates of the place the map is shown in.

use super::layout::{Layout, Place, Rect, StackShape, View, padding, scale};
use super::{Graph, Kind, Stack, StackKind, by_name};
use crate::palette::folded;

const LEAST: f64 = 0.3;
const MOST: f64 = 2.0;
/// Search brings a machine to the middle at a size it can be read at.
const FOUND: f64 = 0.85;

/// Where a view was set and how to go back from it.
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    /// The [`shape`] it was set on. It holds as long as the map keeps that.
    pub shape: String,
    pub view: View,
    pub height: f64,
    /// What closing the stack again goes back to, while nothing else moved the map.
    pub undo: Option<Box<Undo>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Undo {
    pub shape: String,
    /// None: the whole map was shown.
    pub held: Option<Held>,
}

/// What the layout is made from: health and state alone change nothing in it.
#[must_use]
pub fn shape(graph: &Graph, stacks: &[Stack]) -> String {
    let nodes = graph.nodes.iter().map(|one| {
        let kind = match one.kind {
            Kind::Client => 'c',
            Kind::Saved { .. } => 's',
            Kind::Target { .. } => 't',
        };
        format!("{kind}\0{}\0{}", one.id, one.label)
    });
    let routes = graph.routes.iter().map(|one| one.id.clone());
    let links = graph.links.iter();
    let links = links.map(|one| format!("{}\0{}", one.id, one.link.access));
    let stacks = stacks.iter().map(|one| {
        let members = match one.kind {
            StackKind::Folded(_) => one.members.join(","),
            StackKind::Targets(_) => String::new(),
        };
        format!("{}\0{}\0{}\0{members}", one.id, one.open, one.partial())
    });
    let all: Vec<String> = nodes.chain(routes).chain(links).chain(stacks).collect();
    all.join("\n")
}

/// Larger or smaller by `factor`, with what is at `at` staying there. `fit` is the scale at which
/// the whole map is seen: a large one is under the least, and can be gone back to.
#[must_use]
pub fn zoom(view: View, factor: f64, at: Place, fit: f64) -> View {
    let least = LEAST.min(fit).min(view.scale);
    let scale = (view.scale * factor).min(MOST).max(least);
    let ratio = scale / view.scale;
    View {
        x: at.x - (at.x - view.x) * ratio,
        y: at.y - (at.y - view.y) * ratio,
        scale,
    }
}

/// `rect` in the middle of a place of this size, no smaller than it can be read.
#[must_use]
pub fn found(view: View, rect: Rect, (width, height): (f64, f64)) -> View {
    middle(view.scale.max(FOUND), rect, (width, height))
}

/// `rect` brought to the middle where a part of it is out of sight. None where all of it is seen.
#[must_use]
pub fn reveal(view: View, rect: Rect, (width, height): (f64, f64)) -> Option<View> {
    let left = rect.x * view.scale + view.x;
    let top = rect.y * view.scale + view.y;
    let inside = left >= 0.0
        && top >= 0.0
        && left + rect.width * view.scale <= width
        && top + rect.height * view.scale <= height;
    (!inside).then(|| middle(view.scale, rect, (width, height)))
}

fn middle(scale: f64, rect: Rect, (width, height): (f64, f64)) -> View {
    View {
        scale,
        x: width / 2.0 - (rect.x + rect.width / 2.0) * scale,
        y: height / 2.0 - (rect.y + rect.height / 2.0) * scale,
    }
}

/// How the map was seen before a stack opened or closed.
#[derive(Clone, Debug, PartialEq)]
pub struct Before {
    pub shape: String,
    pub held: Option<Held>,
    pub view: View,
    pub width: f64,
    pub height: f64,
    /// Where the stack's card was.
    pub face: Place,
}

/// The view after a stack opened or closed (`anchorFleetView`): its card stays where it was and the
/// place grows for what came. None where the whole map is shown again.
#[must_use]
pub fn anchor(
    shape: String,
    before: Before,
    stack: &StackShape,
    layout: &Layout,
    (least, most): (f64, f64),
) -> Option<Held> {
    if let Some(undo) = before.held.as_ref().and_then(|one| one.undo.as_ref())
        && undo.shape == shape
    {
        return undo.held.clone();
    }
    let Before {
        view,
        width,
        height,
        face,
        ..
    } = before;
    let padding = padding(width);
    let top = face.y * view.scale + view.y;
    let scale = view.scale.min(scale(width, stack.rect.width, padding));
    let view = if scale < view.scale {
        View {
            scale,
            x: padding - stack.face.x * scale,
            y: top - stack.face.y * scale,
        }
    } else {
        View {
            scale,
            x: view.x + (face.x - stack.face.x) * scale,
            y: view.y + (face.y - stack.face.y) * scale,
        }
    };
    let wanted = (view.y + layout.height * scale + padding).ceil();
    let height = match stack.tray {
        Some(_) => height.max(wanted),
        None => height.min(wanted),
    };
    Some(Held {
        shape,
        view,
        height: height.min(most).max(least),
        undo: Some(Box::new(Undo {
            shape: before.shape,
            held: before.held,
        })),
    })
}

/// The machines whose names have what is typed, by name. None where nothing is typed.
#[must_use]
pub fn search(graph: &Graph, typed: &str) -> Option<Vec<String>> {
    if typed.trim().is_empty() {
        return None;
    }
    let sought = folded(typed);
    let mut found: Vec<_> = { graph.nodes.iter() }
        .filter(|one| one.kind != Kind::Client && !sought.is_empty())
        .filter(|one| folded(&one.label).contains(&sought))
        .collect();
    found.sort_by(|one, other| by_name(&one.label, &other.label));
    Some(found.into_iter().map(|one| one.id.clone()).collect())
}
