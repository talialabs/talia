//! The map of machines of the settings page "Environments" (`environmentsMap.logic.ts`): every
//! machine this app knows, how it reaches each one, and which of them are linked.
//!
//! The web app also has machines of an account that are not added yet. This app has them elsewhere.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::net::Ipv4Addr;

use icu_normalizer::DecomposingNormalizerBorrowed;
use url::{Host, Url};

use crate::handoff::{Health, Link};
use crate::pull_code::order::primary;
use crate::time::Millis;

mod batch;
mod layout;
pub mod moves;
mod offers;
pub use batch::{Action, in_box};
pub use layout::{
    Arrow, Badge, Column, Layout, LinkLine, Place, Rect, RouteLine, StackLine, StackShape, TwoWay,
    View, canvas_height, fit, layout, layout_width,
};
pub use offers::{Offer, To};

/// The node of this app.
pub const CLIENT: &str = "client";

/// What this app knows of the links a machine holds to others.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outgoing {
    Loaded(Vec<Link>),
    Loading,
    Failed(String),
    /// Connected, but it has no links to other machines.
    Off,
    /// Not connected, or not allowed to read: it may hold links this app cannot see.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Connected,
    Connecting,
    /// It was not reached, and the next attempt starts by itself.
    Reconnecting,
    /// It waits for a person to approve this device.
    Unapproved,
    Offline,
    /// The person switched it off: nothing tries to reach it.
    Off,
}

/// A machine this app has saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Machine {
    pub environment_id: String,
    pub label: String,
    pub phase: Phase,
    /// The ids of the ways to it, the preferred first.
    pub routes: Vec<String>,
    /// The one that carries the connection.
    pub active: Option<String>,
    pub outgoing: Outgoing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    Client,
    /// Saved in this app.
    Saved {
        phase: Phase,
        /// What is known of its links; the links themselves are the graph's.
        outgoing: Known,
    },
    /// Seen only as where another machine links to, and at which address.
    Target {
        address: Option<String>,
    },
}

/// [`Outgoing`] without the links.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Known {
    Loaded,
    Loading,
    Failed(String),
    Off,
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub id: String,
    pub label: String,
    pub kind: Kind,
}

/// How a way to a machine is doing, from what this app knows. It never tries one to find out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteState {
    InUse,
    Standby,
    Trying,
    /// The machine cannot be reached now, over any way.
    Down,
    /// The machine is switched off, so no way is tried.
    Idle,
}

/// A way from this app to a machine.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub id: String,
    pub to: String,
    /// The one of [`Machine::routes`].
    pub route: String,
    pub state: RouteState,
}

/// A link from one machine to another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edge {
    pub id: String,
    pub from: String,
    pub to: String,
    pub link: Link,
    pub health: Health,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Graph {
    /// This app first, then the saved machines, then what is only linked to.
    pub nodes: Vec<Node>,
    pub routes: Vec<Route>,
    pub links: Vec<Edge>,
}

/// What kind of way an address is (`connectionRouteKind`), in the words of the map.
#[must_use]
pub fn way(origin: &str) -> &'static str {
    let Ok(url) = Url::parse(origin) else {
        return "Public";
    };
    let v4 = |ip: Ipv4Addr| {
        let [a, b, ..] = ip.octets();
        // Some VPNs give out these, and Tailscale does; the number alone does not say which.
        let shared = a == 100 && b & 0xc0 == 64;
        let private = ip.is_private() || ip.is_link_local() || a == 0;
        match () {
            () if ip.is_loopback() => "This device",
            () if shared => "VPN",
            () if private || (a == 198 && b & 0xfe == 18) => "LAN",
            () => "Public",
        }
    };
    match url.host() {
        Some(Host::Ipv4(ip)) => v4(ip),
        Some(Host::Ipv6(ip)) => match (ip.segments(), ip.to_ipv4_mapped()) {
            _ if ip.is_loopback() => "This device",
            ([0xfd7a, 0x115c, 0xa1e0, ..], _) => "Tailscale",
            _ if ip.is_unspecified() || ip.is_unique_local() || ip.is_unicast_link_local() => "LAN",
            (_, Some(ip)) if v4(ip) != "Public" => "LAN",
            _ => "Public",
        },
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.');
            let local = |end: &str| name.ends_with(end);
            if name == "localhost" {
                "This device"
            } else if local(".ts.net") {
                "Tailscale"
            } else if !name.contains('.')
                || [".localhost", ".local", ".home.arpa", ".lan"]
                    .into_iter()
                    .any(local)
                || name == "home.arpa"
            {
                "LAN"
            } else {
                "Public"
            }
        }
        None => "Public",
    }
}

#[must_use]
pub fn node_id(environment_id: &str) -> String {
    format!("env:{environment_id}")
}

fn route_state(machine: &Machine, route: &str) -> RouteState {
    match machine.phase {
        Phase::Connected if machine.active.as_deref() == Some(route) => RouteState::InUse,
        Phase::Connected => RouteState::Standby,
        Phase::Connecting => RouteState::Trying,
        Phase::Reconnecting | Phase::Unapproved | Phase::Offline => RouteState::Down,
        Phase::Off => RouteState::Idle,
    }
}

impl Graph {
    /// One node per machine however often it is named: a machine listed twice, a link repeated in a
    /// list, and a link to a machine this app has saved all land on the same node.
    #[must_use]
    pub fn new(client: &str, machines: &[Machine], now: Millis) -> Self {
        let mut graph = Self::default();
        graph.nodes.push(Node {
            id: CLIENT.to_owned(),
            label: client.to_owned(),
            kind: Kind::Client,
        });
        let mut seen = HashSet::new();
        let machines: Vec<&Machine> = (machines.iter())
            .filter(|one| seen.insert(one.environment_id.as_str()))
            .collect();
        for machine in &machines {
            graph.add_machine(machine);
        }
        let mut nodes: HashSet<String> = graph.nodes.iter().map(|one| one.id.clone()).collect();
        let mut links = HashSet::new();
        for machine in machines {
            let Outgoing::Loaded(outgoing) = &machine.outgoing else {
                continue;
            };
            let from = node_id(&machine.environment_id);
            for link in outgoing {
                let to = node_id(&link.environment_id);
                let id = format!("link:{from}>{to}");
                if to == from || !links.insert(id.clone()) {
                    continue;
                }
                if nodes.insert(to.clone()) {
                    graph.nodes.push(Node {
                        id: to.clone(),
                        label: link.label.clone(),
                        kind: Kind::Target {
                            address: link.urls.first().cloned(),
                        },
                    });
                }
                graph.links.push(Edge {
                    id,
                    from: from.clone(),
                    to,
                    health: link.health(now),
                    link: link.clone(),
                });
            }
        }
        graph
    }

    fn add_machine(&mut self, machine: &Machine) {
        let id = node_id(&machine.environment_id);
        let outgoing = match &machine.outgoing {
            Outgoing::Loaded(_) => Known::Loaded,
            Outgoing::Loading => Known::Loading,
            Outgoing::Failed(why) => Known::Failed(why.clone()),
            Outgoing::Off => Known::Off,
            Outgoing::Unknown => Known::Unknown,
        };
        self.nodes.push(Node {
            id: id.clone(),
            label: machine.label.clone(),
            kind: Kind::Saved {
                phase: machine.phase,
                outgoing,
            },
        });
        for (at, route) in machine.routes.iter().enumerate() {
            if machine.routes[..at].contains(route) {
                continue;
            }
            self.routes.push(Route {
                id: format!("route:{id}:{route}"),
                to: id.clone(),
                route: route.clone(),
                state: route_state(machine, route),
            });
        }
    }

    #[must_use]
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|one| one.id == id)
    }

    /// Two machines linked to each other at the same access: two links that are drawn as one line,
    /// that of the machine listed first. Gives both, the drawn one first, under the id of each.
    #[must_use]
    pub fn two_way(&self) -> HashMap<&str, (&Edge, &Edge)> {
        let links: HashMap<(&str, &str), &Edge> = (self.links.iter())
            .map(|one| ((one.from.as_str(), one.to.as_str()), one))
            .collect();
        let mut pairs = HashMap::new();
        for forward in &self.links {
            let Some(back) = links.get(&(forward.to.as_str(), forward.from.as_str())) else {
                continue;
            };
            if back.link.access == forward.link.access && !pairs.contains_key(forward.id.as_str()) {
                pairs.insert(forward.id.as_str(), (forward, *back));
                pairs.insert(back.id.as_str(), (forward, *back));
            }
        }
        pairs
    }

    #[must_use]
    pub fn summary(&self) -> Summary {
        let connected = self.nodes.iter().filter_map(|one| match &one.kind {
            Kind::Saved {
                phase: Phase::Connected,
                outgoing,
            } => Some(outgoing),
            _ => None,
        });
        let (mut loading, mut loaded, mut failed) = (false, false, false);
        for outgoing in connected {
            match outgoing {
                Known::Loading => loading = true,
                Known::Loaded => loaded = true,
                Known::Failed(_) => failed = true,
                Known::Off | Known::Unknown => {}
            }
        }
        Summary {
            machines: self.nodes.len().saturating_sub(1),
            links: (loaded && !loading && !failed).then_some(self.links.len()),
            loading,
        }
    }
}

/// Everything there is in two numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summary {
    pub machines: usize,
    /// None when the number is not known: a list that failed or was not read is not "no links".
    pub links: Option<usize>,
    pub loading: bool,
}

/// Machines drawn as a single node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stack {
    pub id: String,
    pub kind: StackKind,
    /// In the order of their names.
    pub members: Vec<String>,
    /// The links, or the ways, that are drawn as the stack's.
    pub edges: Vec<String>,
    /// Members every one of whose links answers.
    pub reachable: usize,
    pub first: String,
    pub last: String,
    pub open: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StackKind {
    /// Machines known only through links, all linked from the same machines at the same access.
    Targets(Vec<Source>),
    /// Saved machines that are away for this reason and take part in no link.
    Folded(Fold),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fold {
    Offline,
    /// The person switched them off.
    Off,
}

impl Fold {
    /// In the order in which they stand.
    const ALL: [Self; 2] = [Self::Offline, Self::Off];

    fn id(self) -> &'static str {
        match self {
            Self::Offline => "fold:offline",
            Self::Off => "fold:off",
        }
    }

    fn phase(self) -> Phase {
        match self {
            Self::Offline => Phase::Offline,
            Self::Off => Phase::Off,
        }
    }
}

/// A machine that links to every member of a stack, and what its links may do there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Source {
    pub id: String,
    pub access: String,
}

/// Below this many machines a group of link targets is clearer drawn one by one.
const STACK_MIN: usize = 5;
/// Machines that are away fold only once this app knows more than this many.
const FOLD_OVER: usize = 12;
/// Fewer of them stay as cards.
const FOLD_MIN: usize = 3;
/// An open stack draws this many machines at most, then one card for the rest.
pub const SHOWN_MAX: usize = 24;

impl Stack {
    /// The members an open stack draws on the map.
    #[must_use]
    pub fn shown(&self) -> &[String] {
        &self.members[..self.members.len().min(SHOWN_MAX)]
    }

    /// Whether it is of saved machines that are away.
    #[must_use]
    pub fn is_fold(&self) -> bool {
        matches!(self.kind, StackKind::Folded(_))
    }

    /// Some of its machines do not answer: its card has a line more, to say how many do.
    #[must_use]
    pub fn partial(&self) -> bool {
        matches!(self.kind, StackKind::Targets(_)) && self.reachable < self.members.len()
    }

    fn new(
        id: String,
        kind: StackKind,
        members: Vec<&Node>,
        edges: Vec<String>,
        reachable: usize,
        open: &BTreeSet<String>,
    ) -> Self {
        let name = |one: Option<&&Node>| one.map_or(String::new(), |one| one.label.clone());
        Self {
            open: open.contains(&id),
            id,
            kind,
            edges,
            reachable,
            first: name(members.first()),
            last: name(members.last()),
            members: members.iter().map(|one| one.id.clone()).collect(),
        }
    }
}

/// What a name is sorted by, as `Intl.Collator("en", { numeric: true, sensitivity: "base" })` does:
/// numbers by what they are worth, without accents and capitals. Exact for ASCII.
fn name_key(name: &str) -> Vec<(u8, u32, String)> {
    let plain = DecomposingNormalizerBorrowed::new_nfd().normalize(name);
    let mut parts: Vec<(u8, u32, String)> = Vec::new();
    let mut number: Option<String> = None;
    let close = |parts: &mut Vec<_>, number: &mut Option<String>| {
        if let Some(digits) = number.take() {
            let worth = digits.trim_start_matches('0');
            let length = u32::try_from(worth.len()).unwrap_or(u32::MAX);
            parts.push((1, length, worth.to_owned()));
        }
    };
    for one in plain.chars() {
        if ('\u{300}'..='\u{36f}').contains(&one) {
            continue;
        }
        if one.is_ascii_digit() {
            number.get_or_insert_default().push(one);
            continue;
        }
        close(&mut parts, &mut number);
        let (group, at) = primary(one);
        parts.push((group, at, String::new()));
    }
    close(&mut parts, &mut number);
    parts
}

fn by_name(left: &str, right: &str) -> Ordering {
    name_key(left).cmp(&name_key(right))
}

/// A machine of a stack to be, and the links into it.
type Member<'a> = (&'a Node, Vec<&'a Edge>);

/// The machines that are drawn as one, those of `open` with their members shown.
#[must_use]
pub fn stacks(graph: &Graph, open: &BTreeSet<String>) -> Vec<Stack> {
    let nodes: HashMap<&str, (usize, &Node)> = (graph.nodes.iter().enumerate())
        .map(|(at, one)| (one.id.as_str(), (at, one)))
        .collect();
    let order = |id: &str| nodes.get(id).map_or(0, |one| one.0);
    // The links into each machine that is only linked to.
    let mut into: HashMap<&str, Vec<&Edge>> = HashMap::new();
    for link in &graph.links {
        into.entry(link.to.as_str()).or_default().push(link);
    }
    // By the exact set of links in, so that every member is drawn by the same lines. In the order
    // of the nodes, which is that of the links.
    let mut groups: Vec<(String, Vec<Member<'_>>)> = Vec::new();
    for node in &graph.nodes {
        if !matches!(node.kind, Kind::Target { .. }) {
            continue;
        }
        let mut links = into.get(node.id.as_str()).cloned().unwrap_or_default();
        links.sort_by_key(|one| order(&one.from));
        let from: Vec<String> = (links.iter())
            .map(|one| format!("{}:{}", one.from, one.link.access))
            .collect();
        let id = format!("stack:{}", from.join("|"));
        match groups.iter_mut().find(|one| one.0 == id) {
            Some(group) => group.1.push((node, links)),
            None => groups.push((id, vec![(node, links)])),
        }
    }
    let mut stacks = Vec::new();
    for (id, mut members) in groups {
        if members.len() < STACK_MIN {
            continue;
        }
        members.sort_by_cached_key(|one| (name_key(&one.0.label), one.0.id.as_str()));
        let sources = (members[0].1.iter())
            .map(|one| Source {
                id: one.from.clone(),
                access: one.link.access.clone(),
            })
            .collect();
        let edges = (members.iter())
            .flat_map(|one| one.1.iter().map(|link| link.id.clone()))
            .collect();
        let answers = |one: &&Edge| matches!(one.health, Health::Reachable(_));
        let reachable = (members.iter())
            .filter(|one| one.1.iter().all(answers))
            .count();
        let members = members.into_iter().map(|one| one.0).collect();
        let kind = StackKind::Targets(sources);
        stacks.push(Stack::new(id, kind, members, edges, reachable, open));
    }
    let saved = (graph.nodes.iter()).filter(|one| matches!(one.kind, Kind::Saved { .. }));
    if saved.count() > FOLD_OVER {
        let folds = Fold::ALL.into_iter();
        stacks.extend(folds.filter_map(|why| fold(graph, why, open)));
    }
    stacks
}

fn fold(graph: &Graph, why: Fold, open: &BTreeSet<String>) -> Option<Stack> {
    let linked: HashSet<&str> = (graph.links.iter())
        .flat_map(|one| [one.from.as_str(), one.to.as_str()])
        .collect();
    // One that is still tried stays a card: it is about to change.
    let away = |one: &&Node| {
        matches!(one.kind, Kind::Saved { phase, .. } if phase == why.phase())
            && !linked.contains(one.id.as_str())
    };
    let mut members: Vec<&Node> = graph.nodes.iter().filter(away).collect();
    if members.len() < FOLD_MIN {
        return None;
    }
    members.sort_by_cached_key(|one| (name_key(&one.label), one.id.as_str()));
    let edges = (members.iter())
        .flat_map(|one| graph.routes.iter().filter(|route| route.to == one.id))
        .map(|route| route.id.clone())
        .collect();
    let (id, kind) = (why.id().to_owned(), StackKind::Folded(why));
    Some(Stack::new(id, kind, members, edges, 0, open))
}

/// What is chosen or pointed at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Focus {
    Node(String),
    /// A link or a way.
    Edge(String),
    Stack(String),
}

/// What a machine reaches and what reaches it, one step only, and how this app gets there. A link
/// does not go on: A linked to B and B to C gives the agents of A nothing on C.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Around {
    pub nodes: BTreeSet<String>,
    pub edges: BTreeSet<String>,
}

#[must_use]
pub fn around(graph: &Graph, stacks: &[Stack], focus: &Focus) -> Around {
    let mut found = Around::default();
    let mut sources = HashSet::new();
    let of_stack: HashSet<&str> = match focus {
        Focus::Stack(id) => (stacks.iter().filter(|one| one.id == *id))
            .flat_map(|one| one.edges.iter().map(String::as_str))
            .collect(),
        _ => HashSet::new(),
    };
    // A link both ways is one line: either of its links brings the other with it.
    let pair = match focus {
        Focus::Edge(id) => graph.two_way().get(id.as_str()).copied(),
        _ => None,
    };
    let touches = |edge: &str, from: &str, to: &str| match focus {
        Focus::Stack(_) => of_stack.contains(edge),
        Focus::Edge(id) => {
            id == edge || pair.is_some_and(|(one, other)| one.id == edge || other.id == edge)
        }
        Focus::Node(id) => id == from || id == to,
    };
    for route in &graph.routes {
        if touches(&route.id, CLIENT, &route.to) {
            found.edges.insert(route.id.clone());
            found.nodes.extend([CLIENT.to_owned(), route.to.to_owned()]);
        }
    }
    for link in &graph.links {
        if !touches(&link.id, &link.from, &link.to) {
            continue;
        }
        found.edges.insert(link.id.clone());
        found.nodes.extend([link.from.clone(), link.to.clone()]);
        if !matches!(focus, Focus::Node(id) if *id != link.to) {
            sources.insert(link.from.as_str());
        }
    }
    // This app gets there through whichever machine holds the link.
    for route in &graph.routes {
        if sources.contains(route.to.as_str()) {
            found.edges.insert(route.id.clone());
            found.nodes.insert(CLIENT.to_owned());
        }
    }
    if let Focus::Node(id) = focus
        && graph.node(id).is_some()
    {
        found.nodes.insert(id.clone());
    }
    found
}

/// Where a list of the same key is wanted, in the order things came.
fn push<K: Ord, V>(into: &mut BTreeMap<K, Vec<V>>, key: K, value: V) {
    into.entry(key).or_default().push(value);
}

#[cfg(test)]
mod tests;
