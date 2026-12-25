//! What letting go of a plus, or "Link", starts when several machines are meant
//! (`fleetLinkAction`), and which machines a box holds (`fleetNodesInBox`).

use std::collections::BTreeSet;

use super::{CLIENT, Graph, Kind, Layout, Offer, Rect, Stack};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    /// The dialog for several machines: their nodes.
    Several(Vec<String>),
    /// Several machines this app has no session on: each needs a code of its own.
    NeedCodes(Vec<String>),
    /// The dialog for one, with the machine if one is meant.
    One(Option<(String, Offer)>),
}

impl Graph {
    /// `selected`: the machines picked on the map. `target`: a node, a stack, or none for "Link".
    /// Whether the source may link at all is not known here.
    #[must_use]
    pub fn link_action(
        &self,
        stacks: &[Stack],
        selected: &BTreeSet<String>,
        source: &str,
        target: Option<&str>,
    ) -> Option<Action> {
        if !matches!(self.node(source)?.kind, Kind::Saved { .. }) {
            return None;
        }
        if let Some(stack) = stacks.iter().find(|one| Some(one.id.as_str()) == target) {
            return self.several(source, stack.members.iter());
        }
        if target.is_none_or(|one| selected.contains(one))
            && let Some(action) = self.several(source, selected.iter())
        {
            return Some(action);
        }
        let Some(target) = target else {
            return Some(Action::One(None));
        };
        let offer = self.link_offer(source, target)?;
        Some(Action::One(Some((target.to_owned(), offer))))
    }

    fn several<'a>(
        &self,
        source: &str,
        picked: impl Iterator<Item = &'a String>,
    ) -> Option<Action> {
        let nodes: Vec<_> = picked
            .filter_map(|id| self.node(id))
            .filter(|one| one.kind != Kind::Client && one.id != source)
            .collect();
        let ids = || nodes.iter().map(|one| one.id.clone()).collect();
        if nodes
            .iter()
            .any(|one| matches!(one.kind, Kind::Saved { .. }))
        {
            return Some(Action::Several(ids()));
        }
        match nodes.as_slice() {
            [] => None,
            [only] => {
                let offer = self.link_offer(source, &only.id)?;
                Some(Action::One(Some((only.id.clone(), offer))))
            }
            _ => Some(Action::NeedCodes(ids())),
        }
    }
}

/// The machines drawn on their own that the box touches.
#[must_use]
pub fn in_box(layout: &Layout, over: &Rect) -> Vec<String> {
    let touches = |rect: &Rect| {
        rect.x < over.x + over.width
            && over.x < rect.x + rect.width
            && rect.y < over.y + over.height
            && over.y < rect.y + rect.height
    };
    (layout.nodes.iter())
        .filter(|(id, rect)| *id != CLIENT && touches(rect))
        .map(|(id, _)| id.clone())
        .collect()
}
