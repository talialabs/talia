//! Making and forgetting links from the map of machines. The map only names the two machines: the
//! dialog and the question of the page "Linked machines" come up as they do there, on the server
//! that links, and nothing is sent without their answer.

use rune::Drag;
use talia_native_client::connection::State as Connection;
use talia_native_client::handoff_link::urls;
use talia_native_client::machines_map::{Edge, Graph, Kind, Place, Rect, Stack, To, moves, stacks};

use super::linking::Aim;
use super::machines_map::{Frame, STILL};
use super::{App, Main};
use crate::environments::connection_of;

/// The plus of a machine, held by the pointer.
pub(crate) struct Pull {
    /// The node it is of.
    pub source: String,
    /// Where the pointer is on the map. None until it moved.
    pub at: Option<Place>,
    shape: String,
}

/// What the pointer of a [`Pull`] is over.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Over {
    /// A machine that can be linked to.
    Machine(String),
    /// Several machines drawn as one.
    Stack,
    Nothing,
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

    /// The server whose dialog or question the map has opened.
    pub(crate) fn asks_on_map<'a>(&'a self, main: &'a Main) -> Option<(&'a str, &'a Main)> {
        self.every_screen(main)
            .find(|(_, one)| one.asks_link_on_map())
    }

    pub(super) fn drop_map_links(&mut self) {
        self.machines.map.pull = None;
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
            x: from.x - PLUS / 2.0 + f64::from(drag.x),
            y: from.y - PLUS / 2.0 + f64::from(drag.y),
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
        if let Over::Machine(target) = over(&graph, &stacks, frame, &pull) {
            self.link_on_map(&pull.source, Some(&target));
        }
    }
}

/// What is under the pointer that holds a plus.
pub(crate) fn over(graph: &Graph, stacks: &[Stack], frame: &Frame, pull: &Pull) -> Over {
    let Some(at) = pull.at else {
        return Over::Nothing;
    };
    // What the edge of the map cuts off is not under the pointer.
    let view = frame.view;
    let (x, y) = (at.x * view.scale + view.x, at.y * view.scale + view.y);
    if !(0.0..=frame.width).contains(&x) || !(0.0..=frame.height).contains(&y) {
        return Over::Nothing;
    }
    let inside = |rect: &Rect| {
        (rect.x..=rect.x + rect.width).contains(&at.x)
            && (rect.y..=rect.y + rect.height).contains(&at.y)
    };
    if let Some((id, _)) = frame.layout.nodes.iter().find(|(_, rect)| inside(rect)) {
        return match graph.link_offer(&pull.source, id) {
            Some(_) => Over::Machine(id.clone()),
            None => Over::Nothing,
        };
    }
    let several = stacks.iter().any(|one| {
        let own = |id: &String| {
            graph
                .node(id)
                .is_some_and(|one| one.kind != Kind::Client && one.id != pull.source)
        };
        one.members.iter().any(own)
            && (frame.layout.stacks.get(&one.id)).is_some_and(|shape| inside(&shape.face))
    });
    if several { Over::Stack } else { Over::Nothing }
}
