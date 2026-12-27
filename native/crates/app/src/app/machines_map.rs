//! The map of machines of the settings page "Environments": what is chosen on it, and what this
//! app knows of every saved machine and its links.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use rune::TextEdit;
use talia_native_client::connection::State as Connection;
use talia_native_client::machines_map::moves::{self, Before, Held};
use talia_native_client::machines_map::{
    Focus, Graph, Layout, Machine, Outgoing, Phase, Place, Rect, Stack, View, canvas_height, fit,
    layout, layout_width, node_id, stacks,
};

use super::map_links::{Boxed, Pull};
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
    /// "Find a machine".
    pub(crate) find: TextEdit,
    /// What narrows the list of a stack's machines in the details.
    pub(crate) members: TextEdit,
    /// Where the map was moved to. Without it the whole map is shown. The picture of another map
    /// forgets it.
    held: RefCell<Option<Held>>,
    /// The map as it was when the pointer took hold of it.
    grabbed: Option<Grabbed>,
    /// The plus of a machine that is being drawn to another one.
    pub(crate) pull: Option<Pull>,
    /// The machines picked to be linked together, by their nodes.
    pub(crate) picked: BTreeSet<String>,
    /// The box that is drawn around machines to pick them.
    pub(crate) boxed: Option<Boxed>,
    /// A machine was to be linked to several that each need a code: its node and theirs.
    pub(crate) need_codes: Option<(String, Vec<String>)>,
    /// "How to use the map" is open.
    pub(crate) help: bool,
    /// Where everything stood in the last picture, for as long as nothing on the map changes.
    kept: RefCell<Option<Kept>>,
}

impl State {
    /// The pointer holds the map.
    pub(crate) fn dragged(&self) -> bool {
        self.grabbed.is_some()
    }
}

struct Grabbed {
    shape: String,
    view: View,
    /// What giving up the drag goes back to.
    held: Option<Held>,
}

struct Kept {
    graph: Graph,
    stacks: Vec<Stack>,
    width: f64,
    layout: Rc<Layout>,
}

/// A low map gets a low place; a tall one grows to this and is then drawn smaller.
const HEIGHT: (f64, f64) = (180.0, 840.0);
/// The pointer moves the map once it went this far; before that it is a press.
pub(super) const STILL: f32 = 4.0;

/// The map in its place, as the last picture had it.
#[derive(Clone)]
pub(crate) struct Frame {
    shape: String,
    pub layout: Rc<Layout>,
    pub width: f64,
    pub height: f64,
    pub view: View,
    /// The scale at which the whole map is seen.
    fit: f64,
    /// It was moved by hand.
    pub moved: bool,
}

impl Frame {
    /// Another one is of another map.
    pub(crate) fn shape(&self) -> &str {
        &self.shape
    }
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
                let phase = match connection_of(self, main, id) {
                    _ if self.is_switched_off(id) => Phase::Off,
                    // Over the account, say, while the connection by SSH is made.
                    Some(Connection::Connected { .. }) => Phase::Connected,
                    _ if self.ssh.connecting(id) => Phase::Connecting,
                    _ if screen.is_some_and(Main::awaits_approval) => Phase::Unapproved,
                    Some(Connection::Connecting { failures: 0 }) => Phase::Connecting,
                    Some(Connection::Connecting { .. } | Connection::Waiting { .. }) => {
                        Phase::Reconnecting
                    }
                    Some(Connection::Blocked { .. }) | None => Phase::Offline,
                };
                let (routes, active) = self.ways_on_map(one);
                let connected = phase == Phase::Connected;
                Machine {
                    environment_id: id.to_owned(),
                    label: screen.map_or(&one.label, |one| &one.environment).clone(),
                    phase,
                    routes,
                    active: active.filter(|_| connected),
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

    /// Asks one machine for its links. When the map comes up with it, and when it can be asked
    /// again: it tries every machine it is linked to, too much to do it by the clock.
    pub(crate) fn ask_map_links(&mut self, environment_id: &str) {
        if let Some(main) = self.screen_of_mut(environment_id) {
            main.ask_links();
        }
    }

    /// Shows something in the details, or nothing. The question before a machine is removed is in
    /// that machine's details: it goes with them.
    pub(crate) fn show_in_details(&mut self, focus: Option<Focus>) {
        if self.machines.map.chosen != focus {
            self.machines.map.members = TextEdit::new("");
        }
        let asked = self.machines.removing.as_deref().map(node_id);
        if asked.is_some_and(|id| focus != Some(Focus::Node(id))) {
            self.ask_to_remove(None);
        }
        let asked =
            { self.machines.switching_off.as_ref() }.map(|one| node_id(&one.environment_id));
        if asked.is_some_and(|id| focus != Some(Focus::Node(id))) {
            self.machines.switching_off = None;
        }
        self.machines.map.chosen = focus;
    }

    /// Chooses something on the map. What is chosen already is let go.
    pub fn choose_on_map(&mut self, focus: Focus) {
        let again = self.machines.map.chosen.as_ref() == Some(&focus);
        self.show_in_details((!again).then_some(focus));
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
    pub(crate) fn press_line(&mut self, link: Option<&str>) {
        match link {
            Some(id) => self.choose_on_map(Focus::Edge(id.to_owned())),
            None => self.show_in_details(None),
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

    /// The map in a place of this width.
    pub(crate) fn map_frame(&self, graph: &Graph, stacks: &[Stack], width: f64) -> Frame {
        let layout = self.map_layout(graph, stacks, layout_width(width));
        let shape = moves::shape(graph, stacks);
        let height = canvas_height(&layout, width, HEIGHT.0, HEIGHT.1);
        // A map that comes back to an earlier shape is shown whole, not where it was then.
        let mut held = self.machines.map.held.borrow_mut();
        held.take_if(|one| one.shape != shape);
        let height = held.as_ref().map_or(height, |one| one.height);
        let whole = fit(&layout, width, height);
        Frame {
            shape,
            width,
            height,
            view: held.as_ref().map_or(whole, |one| one.view),
            fit: whole.scale,
            moved: held.is_some(),
            layout,
        }
    }

    fn hold_map(&mut self, frame: &Frame, view: View) {
        *self.machines.map.held.get_mut() = Some(Held {
            shape: frame.shape.clone(),
            view,
            height: frame.height,
            undo: None,
        });
    }

    /// Larger or smaller by `factor`, about `at` in its place or about the middle.
    pub(crate) fn zoom_map(&mut self, frame: &Frame, factor: f64, at: Option<Place>) {
        let at = at.unwrap_or(Place {
            x: frame.width / 2.0,
            y: frame.height / 2.0,
        });
        // Several steps can come before the next picture: each goes on from the one before.
        let held = self.machines.map.held.get_mut().as_ref();
        let held = held.filter(|one| one.shape == frame.shape);
        let view = held.map_or(frame.view, |one| one.view);
        self.hold_map(frame, moves::zoom(view, factor, at, frame.fit));
    }

    /// The whole map again.
    pub(crate) fn fit_map(&mut self) {
        *self.machines.map.held.get_mut() = None;
    }

    pub(crate) fn grab_map(&mut self, frame: &Frame) {
        let map = &mut self.machines.map;
        map.grabbed = Some(Grabbed {
            shape: frame.shape.clone(),
            view: frame.view,
            held: map.held.get_mut().clone(),
        });
    }

    /// The pointer went this far since it took hold of the map.
    pub(crate) fn drag_map(&mut self, frame: &Frame, [dx, dy]: [f32; 2]) {
        let grabbed = self.machines.map.grabbed.as_ref();
        let Some(from) = grabbed.filter(|one| one.shape == frame.shape) else {
            return;
        };
        if dx.hypot(dy) < STILL {
            return;
        }
        let from = from.view;
        let view = View {
            x: from.x + f64::from(dx),
            y: from.y + f64::from(dy),
            scale: from.scale,
        };
        self.hold_map(frame, view);
    }

    /// `back`: the drag was given up.
    pub(crate) fn let_go_of_map(&mut self, frame: &Frame, back: bool) {
        let map = &mut self.machines.map;
        let from = map.grabbed.take();
        if let Some(from) = from.filter(|one| back && one.shape == frame.shape) {
            *map.held.get_mut() = from.held;
        }
    }

    /// The map is left: the next time all of it is shown, and nothing is sought.
    pub(crate) fn leave_map(&mut self) {
        let map = &mut self.machines.map;
        *map.held.get_mut() = None;
        map.grabbed = None;
        map.find = TextEdit::new("");
        map.picked.clear();
        map.help = false;
        self.drop_map_links();
    }

    /// The keyboard came to something that may be out of sight.
    pub(crate) fn reveal_on_map(&mut self, frame: &Frame, rect: Rect) {
        if let Some(view) = moves::reveal(frame.view, rect, (frame.width, frame.height)) {
            self.hold_map(frame, view);
        }
    }

    /// Return in "Find a machine": the first one, or the stack it is in with its list narrowed to
    /// it, comes to the middle and into the details.
    pub(crate) fn go_to_found(&mut self, frame: &Frame) {
        let Some(main) = self.main() else { return };
        let graph = self.machines_graph(main);
        let typed = self.machines.map.find.text.to_string();
        let found = moves::search(&graph, &typed);
        let Some(first) = found.and_then(|all| all.into_iter().next()) else {
            return;
        };
        let mut narrowed = String::new();
        let (focus, rect) = if let Some(rect) = frame.layout.nodes.get(&first) {
            (Focus::Node(first), *rect)
        } else {
            let all = stacks(&graph, &self.machines.map.open);
            let holds = all.iter().find(|one| one.members.contains(&first));
            let Some(shape) = holds.and_then(|one| frame.layout.stacks.get(&one.id)) else {
                return;
            };
            narrowed = graph
                .node(&first)
                .map_or_else(String::new, |one| one.label.clone());
            let id = holds.map(|one| one.id.clone()).unwrap_or_default();
            (Focus::Stack(id), shape.face)
        };
        self.show_in_details(Some(focus));
        self.machines.map.members = TextEdit::new(&narrowed);
        let view = moves::found(frame.view, rect, (frame.width, frame.height));
        self.hold_map(frame, view);
    }

    /// Opens a stack or closes it. Its card stays where it is and the rest makes room.
    pub(crate) fn toggle_stack(&mut self, id: &str, frame: &Frame) {
        self.open_stack(id);
        let Some(main) = self.main() else { return };
        let graph = self.machines_graph(main);
        let stacks = stacks(&graph, &self.machines.map.open);
        let after = self.map_layout(&graph, &stacks, layout_width(frame.width));
        let (Some(was), Some(is)) = (frame.layout.stacks.get(id), after.stacks.get(id)) else {
            return;
        };
        let held = self.machines.map.held.get_mut().take();
        let before = Before {
            shape: frame.shape.clone(),
            held: held.filter(|one| one.shape == frame.shape),
            view: frame.view,
            width: frame.width,
            height: frame.height,
            face: Place {
                x: was.face.x,
                y: was.face.y,
            },
        };
        let shape = moves::shape(&graph, &stacks);
        *self.machines.map.held.get_mut() = moves::anchor(shape, before, is, &after, HEIGHT);
    }

    pub(crate) fn open_stack(&mut self, id: &str) {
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
