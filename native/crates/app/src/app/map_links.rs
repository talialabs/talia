//! Making and forgetting links from the map of machines. The map only names the two machines: the
//! dialog and the question of the page "Linked machines" come up as they do there, on the server
//! that links, and nothing is sent without their answer.

use std::collections::BTreeSet;

use rune::Drag;
use talia_native_client::connection::State as Connection;
use talia_native_client::handoff_link::urls;
use talia_native_client::machines_map::{
    Action, Edge, Focus, Graph, Place, Rect, Stack, To, in_box, moves, stacks,
};

use super::linking::Aim;
use super::machines_map::{Frame, STILL};
use super::{App, Main};
use crate::environments::connection_of;

/// The plus of a machine, held by the pointer.
pub(crate) struct Pull {
    /// The node it is of.
    pub source: String,
    /// Where the pointer is in the place of the map. None until it moved.
    pub at: Option<Place>,
    shape: String,
}

impl Pull {
    /// Where the pointer is on the map, also when the map was moved or zoomed under it.
    pub(crate) fn on_map(&self, frame: &Frame) -> Option<Place> {
        let (at, view) = (self.at?, frame.view);
        Some(Place {
            x: (at.x - view.x) / view.scale,
            y: (at.y - view.y) / view.scale,
        })
    }
}

/// What the pointer of a [`Pull`] is over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Over {
    /// A machine that can be linked to.
    Machine(String),
    /// Several machines drawn as one, by the stack's id.
    Stack(String),
    Nothing,
}

/// The box drawn with Shift, in the place of the map.
pub(crate) struct Boxed {
    shape: String,
    /// None until the pointer moved.
    pub rect: Option<Rect>,
}

/// The environment of a node.
fn environment(node: &str) -> &str {
    node.strip_prefix("env:").unwrap_or(node)
}

/// How large a plus is.
pub(crate) const PLUS: f64 = 18.0;

/// Where the plus of a machine is: in the middle of the right edge of its card.
pub(crate) fn plus(frame: &Frame, node: &str) -> Option<Place> {
    let rect = frame.layout.nodes.get(node)?;
    Some(Place {
        x: rect.x + rect.width,
        y: rect.y + rect.height / 2.0,
    })
}

impl App {
    /// Whether this session may make links from a machine and forget them (`linking: "ready"`).
    pub(crate) fn links_from(&self, main: &Main, node: &str) -> bool {
        let id = environment(node);
        matches!(
            connection_of(self, main, id),
            Some(Connection::Connected { .. })
        ) && (self.screen_of(id)).is_some_and(|one| one.links_offered() && one.may_link())
    }

    /// Opens the dialog that links the machine of `source`, to that of `target` where one is named.
    pub(crate) fn link_on_map(&mut self, source: &str, target: Option<&str>) {
        let Some(main) = self.main() else { return };
        if !self.links_from(main, source) {
            return;
        }
        let graph = self.machines_graph(main);
        let Some(from) = graph.node(source).map(|one| one.label.clone()) else {
            return;
        };
        let mut aim = Aim::default();
        if let Some(target) = target {
            let (Some(offer), Some(to)) = (graph.link_offer(source, target), graph.node(target))
            else {
                return;
            };
            let id = environment(target).to_owned();
            let (address, named) = match offer.to {
                To::Saved => (self.address_of(&id), true),
                To::Address { address, named } => (address, named),
            };
            aim = Aim {
                to: named.then(|| (id, to.label.clone())),
                address: address.unwrap_or_default(),
                renews: offer.renews,
            };
        }
        if let Some(main) = self.screen_of_mut(environment(source)) {
            main.ask_link_from(from, aim);
        }
    }

    /// Where another machine reaches this one, if this app knows.
    fn address_of(&self, environment_id: &str) -> Option<String> {
        let mut known = self.machines.known.iter();
        let origin = &known
            .find(|one| one.environment_id == environment_id)?
            .origin;
        let config = self.screen_of(environment_id).map(Main::server_config);
        let found = match config {
            Some(config) => urls(config.value(), &[origin]),
            None => urls(&serde_json::Value::Null, &[origin]),
        };
        found.into_iter().next()
    }

    /// Asks whether a link is to be forgotten.
    pub(crate) fn ask_forget_on_map(&mut self, edge: &Edge) {
        let Some(main) = self.main() else { return };
        if !self.links_from(main, &edge.from) {
            return;
        }
        let graph = self.machines_graph(main);
        let (Some(from), Some(to)) = (graph.node(&edge.from), graph.node(&edge.to)) else {
            return;
        };
        let names = (from.label.clone(), to.label.clone());
        if let Some(main) = self.screen_of_mut(environment(&edge.from)) {
            main.ask_forget_link_of(names, &edge.link.environment_id);
        }
    }

    /// What a plus let go, or "Link", starts: the dialog for one machine, the one for several, or
    /// the word that these need a code each. `target`: a machine, a stack, or none.
    pub(crate) fn link_from_map(&mut self, source: &str, target: Option<&str>) {
        let Some(main) = self.main() else { return };
        if !self.links_from(main, source) {
            return;
        }
        let graph = self.machines_graph(main);
        let map = &self.machines.map;
        let stacks = stacks(&graph, &map.open);
        let action = graph.link_action(&stacks, &map.picked, source, target);
        self.machines.map.need_codes = None;
        match action {
            None => {}
            Some(Action::One(to)) => {
                self.link_on_map(source, to.as_ref().map(|(id, _)| id.as_str()));
            }
            Some(Action::Several(nodes)) => {
                let ids = nodes
                    .iter()
                    .map(|one| environment(one).to_owned())
                    .collect();
                self.link_several(environment(source), ids, true);
            }
            Some(Action::NeedCodes(nodes)) => {
                self.machines.map.need_codes = Some((source.to_owned(), nodes));
            }
        }
    }

    /// "Link several…" over the map: from the chosen machine, else from the first that may link.
    pub(crate) fn link_several_on_map(&mut self) {
        let sources = self.link_sources();
        let chosen = match &self.machines.map.chosen {
            Some(Focus::Node(id)) => Some(environment(id)),
            _ => None,
        };
        let chosen = sources
            .iter()
            .find(|one| Some(one.environment_id.as_str()) == chosen);
        let Some(from) = chosen.or(sources.first()) else {
            return;
        };
        let picked = self.machines.map.picked.iter();
        let picked = picked.map(|one| environment(one).to_owned()).collect();
        self.machines.map.need_codes = None;
        self.link_several(&from.environment_id, picked, false);
    }

    /// Picks a machine for a link to several, or lets it go.
    pub(crate) fn pick_on_map(&mut self, node: &str) {
        let picked = &mut self.machines.map.picked;
        if !picked.remove(node) {
            picked.insert(node.to_owned());
        }
    }

    pub(crate) fn grab_box(&mut self, frame: &Frame) {
        self.machines.map.boxed = Some(Boxed {
            shape: frame.shape().to_owned(),
            rect: None,
        });
    }

    /// The box goes from where the pointer went down to where it is.
    pub(crate) fn pull_box(&mut self, frame: &Frame, drag: &Drag) {
        let boxed = &mut self.machines.map.boxed;
        boxed.take_if(|one| one.shape != frame.shape());
        let Some(boxed) = boxed else { return };
        if boxed.rect.is_none() && drag.dx.hypot(drag.dy) < STILL {
            return;
        }
        boxed.rect = Some(Rect {
            x: f64::from(drag.start_x.min(drag.x)),
            y: f64::from(drag.start_y.min(drag.y)),
            width: f64::from((drag.x - drag.start_x).abs()),
            height: f64::from((drag.y - drag.start_y).abs()),
        });
    }

    /// The machines in the box are picked too.
    pub(crate) fn drop_box(&mut self, frame: &Frame, drag: &Drag) {
        self.pull_box(frame, drag);
        let boxed = self.machines.map.boxed.take();
        let Some(over) = boxed.and_then(|one| one.rect).filter(|_| !drag.cancelled()) else {
            return;
        };
        let view = frame.view;
        let over = Rect {
            x: (over.x - view.x) / view.scale,
            y: (over.y - view.y) / view.scale,
            width: over.width / view.scale,
            height: over.height / view.scale,
        };
        self.machines
            .map
            .picked
            .extend(in_box(&frame.layout, &over));
    }

    /// The server whose dialog or question the map has opened.
    pub(crate) fn asks_on_map<'a>(&'a self, main: &'a Main) -> Option<(&'a str, &'a Main)> {
        self.every_screen(main)
            .find(|(_, one)| one.asks_link_on_map())
    }

    pub(super) fn drop_map_links(&mut self) {
        self.machines.map.pull = None;
        self.machines.map.boxed = None;
        self.machines.map.need_codes = None;
        for server in self.all_servers() {
            if let Some(main) = self.server_mut(&server) {
                main.leave_map_links();
            }
        }
    }

    pub(crate) fn grab_plus(&mut self, frame: &Frame, source: &str) {
        self.machines.map.pull = Some(Pull {
            source: source.to_owned(),
            at: None,
            shape: frame.shape().to_owned(),
        });
    }

    /// The pointer has the plus. Where it is on the map is told from the plus as it is drawn now:
    /// the page can scroll and the map can zoom under the pointer. A map that is another one
    /// meanwhile ends it: what is under the pointer now is not what the person went to.
    pub(crate) fn pull_plus(&mut self, frame: &Frame, drag: &Drag) {
        let map = &mut self.machines.map;
        let same = (map.pull.as_ref()).is_some_and(|one| one.shape == frame.shape());
        if !same {
            map.pull = None;
            return;
        }
        let Some(pull) = &mut map.pull else { return };
        if pull.at.is_none() && drag.dx.hypot(drag.dy) < STILL {
            return;
        }
        pull.at = plus(frame, &pull.source).map(|from| Place {
            x: (from.x - PLUS / 2.0 + f64::from(drag.x)) * frame.view.scale + frame.view.x,
            y: (from.y - PLUS / 2.0 + f64::from(drag.y)) * frame.view.scale + frame.view.y,
        });
    }

    /// The plus was let go. Over a machine the dialog comes up, which names both.
    pub(crate) fn drop_plus(&mut self, frame: &Frame, drag: &Drag) {
        // The map can have moved under a pointer that has stopped.
        self.pull_plus(frame, drag);
        let Some(pull) = self.machines.map.pull.take() else {
            return;
        };
        if drag.cancelled() || pull.shape != frame.shape() {
            return;
        }
        let Some(main) = self.main() else { return };
        let graph = self.machines_graph(main);
        let stacks = stacks(&graph, &self.machines.map.open);
        // The machines can have changed since the last picture.
        if moves::shape(&graph, &stacks) != pull.shape {
            return;
        }
        if let Over::Machine(target) | Over::Stack(target) =
            over(&graph, &stacks, &self.machines.map.picked, frame, &pull)
        {
            self.link_from_map(&pull.source, Some(&target));
        }
    }
}

/// What is under the pointer that holds a plus.
pub(crate) fn over(
    graph: &Graph,
    stacks: &[Stack],
    picked: &BTreeSet<String>,
    frame: &Frame,
    pull: &Pull,
) -> Over {
    let (Some(seen), Some(at)) = (pull.at, pull.on_map(frame)) else {
        return Over::Nothing;
    };
    // What the edge of the map cuts off is not under the pointer.
    if !(0.0..=frame.width).contains(&seen.x) || !(0.0..=frame.height).contains(&seen.y) {
        return Over::Nothing;
    }
    let inside = |rect: &Rect| {
        (rect.x..=rect.x + rect.width).contains(&at.x)
            && (rect.y..=rect.y + rect.height).contains(&at.y)
    };
    let starts = |target: &str| {
        let action = graph.link_action(stacks, picked, &pull.source, Some(target));
        action.is_some()
    };
    if let Some((id, _)) = frame.layout.nodes.iter().find(|(_, rect)| inside(rect)) {
        return match starts(id) {
            true => Over::Machine(id.clone()),
            false => Over::Nothing,
        };
    }
    let on = stacks
        .iter()
        .find(|one| (frame.layout.stacks.get(&one.id)).is_some_and(|shape| inside(&shape.face)));
    match on.filter(|one| starts(&one.id)) {
        Some(stack) => Over::Stack(stack.id.clone()),
        None => Over::Nothing,
    }
}
