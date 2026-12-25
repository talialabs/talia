//! The map of machines of the settings page "Environments": what is chosen on it, and what this
//! app knows of every saved machine and its links.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use talia_native_client::connection::State as Connection;
use talia_native_client::machines_map::{
    Focus, Graph, Layout, Machine, Outgoing, Phase, Stack, layout, node_id, way,
};

use super::{App, Main};
use crate::environments::connection_of;

#[derive(Default)]
pub struct State {
    /// The list was chosen instead, until the app is started again.
    pub as_list: bool,
    /// What the details under the map are about.
    pub chosen: Option<Focus>,
    /// What the pointer is on.
    pub pointed: Option<Focus>,
    /// The stacks whose machines are shown.
    pub open: BTreeSet<String>,
    /// Where everything stood in the last picture, for as long as nothing on the map changes.
    kept: RefCell<Option<Kept>>,
}

struct Kept {
    graph: Graph,
    stacks: Vec<Stack>,
    width: f64,
    layout: Rc<Layout>,
}

/// The name of this app on the map.
const THIS: &str = "This device";

impl App {
    /// Everything on the map, the pinned machines first as in the list.
    #[must_use]
    pub fn machines_graph(&self, main: &Main) -> Graph {
        let mut known: Vec<_> = self.machines.known.iter().collect();
        known.sort_by_key(|one| !main.machine_pinned(&one.environment_id));
        let machines: Vec<Machine> = (known.into_iter())
            .map(|one| {
                let id = one.environment_id.as_str();
                let screen = self.screen_of(id);
                let connecting = self.ssh.connecting(id);
                let phase = match connection_of(self, main, id) {
                    _ if connecting => Phase::Connecting,
                    Some(Connection::Connected { .. }) => Phase::Connected,
                    Some(Connection::Connecting { failures: 0 }) => Phase::Connecting,
                    Some(Connection::Connecting { .. } | Connection::Waiting { .. }) => {
                        Phase::Reconnecting
                    }
                    Some(Connection::Blocked { .. }) | None => Phase::Offline,
                };
                let route = if self.ssh.name(id).is_some() {
                    "SSH"
                } else {
                    way(&one.origin)
                };
                let connected = phase == Phase::Connected;
                Machine {
                    environment_id: id.to_owned(),
                    label: screen.map_or(&one.label, |one| &one.environment).clone(),
                    phase,
                    routes: vec![route.to_owned()],
                    active: connected.then(|| route.to_owned()),
                    outgoing: (screen.filter(|_| connected))
                        .map_or(Outgoing::Unknown, Main::known_links),
                }
            })
            .collect();
        Graph::new(THIS, &machines, self.now)
    }

    /// The machines whose links can be asked for now.
    pub(crate) fn link_hosts(&self, main: &Main) -> Vec<String> {
        let ids = self.machines.known.iter().map(|one| &one.environment_id);
        ids.filter(|id| {
            matches!(
                connection_of(self, main, id),
                Some(Connection::Connected { .. })
            ) && self.screen_of(id).is_some_and(Main::links_offered)
        })
        .cloned()
        .collect()
    }

    /// Asks every machine that can be asked for its links. When the map comes up, and when another
    /// machine can be asked: asking tries every linked machine, too much to do it by the clock.
    pub(crate) fn ask_map_links(&mut self) {
        let Some(main) = self.main() else { return };
        for id in self.link_hosts(main) {
            if let Some(main) = self.screen_of_mut(&id) {
                main.ask_links();
            }
        }
    }

    /// Chooses something on the map. What is chosen already is let go.
    pub fn choose_on_map(&mut self, focus: Focus) {
        let map = &mut self.machines.map;
        map.chosen = (map.chosen.as_ref() != Some(&focus)).then_some(focus);
    }

    /// Its removal is asked about in its details.
    pub(crate) fn show_on_map(&mut self, environment_id: &str) {
        self.machines.map.chosen = Some(Focus::Node(node_id(environment_id)));
    }

    /// The pointer came onto something on the map, or left it.
    pub(crate) fn point_on_map(&mut self, focus: &Focus, on: bool) {
        let pointed = &mut self.machines.map.pointed;
        if on {
            *pointed = Some(focus.clone());
        } else if pointed.as_ref() == Some(focus) {
            *pointed = None;
        }
    }

    /// The pointer moved on the ground of the map: onto a link's line, or onto nothing.
    pub(crate) fn point_at_line(&mut self, link: Option<&str>) {
        let pointed = &mut self.machines.map.pointed;
        match link {
            Some(id) => *pointed = Some(Focus::Edge(id.to_owned())),
            None if matches!(pointed, Some(Focus::Edge(_))) => *pointed = None,
            None => {}
        }
    }

    /// A press on the ground: on a line it chooses the link, beside it nothing is chosen.
    pub(crate) fn press_line(&mut self) {
        match self.machines.map.pointed.clone() {
            Some(focus @ Focus::Edge(_)) => self.choose_on_map(focus),
            _ => self.machines.map.chosen = None,
        }
    }

    /// Where everything stands, worked out again only when something on the map is another.
    pub(crate) fn map_layout(&self, graph: &Graph, stacks: &[Stack], width: f64) -> Rc<Layout> {
        let mut kept = self.machines.map.kept.borrow_mut();
        if let Some(kept) = kept.as_ref()
            && kept.width.total_cmp(&width).is_eq()
            && kept.stacks == stacks
            && kept.graph == *graph
        {
            return Rc::clone(&kept.layout);
        }
        let made = Rc::new(layout(graph, stacks, Some(width)));
        *kept = Some(Kept {
            graph: graph.clone(),
            stacks: stacks.to_vec(),
            width,
            layout: Rc::clone(&made),
        });
        made
    }

    pub(crate) fn toggle_stack(&mut self, id: &str) {
        let open = &mut self.machines.map.open;
        if !open.remove(id) {
            open.insert(id.to_owned());
        }
    }
}

impl Main {
    fn known_links(&self) -> Outgoing {
        if !self.links_offered() {
            // Until its configuration is here nobody knows.
            return match self.server_config().loaded() {
                true => Outgoing::Off,
                false => Outgoing::Loading,
            };
        }
        match &self.handoff.links {
            None => Outgoing::Loading,
            Some(Ok(links)) => Outgoing::Loaded(links.clone()),
            Some(Err(why)) => Outgoing::Failed(why.clone()),
        }
    }
}
