//! Where everything on the map stands. This app is at the left, the saved machines in the middle,
//! and machines seen only through a link at the right. Links to those run right of the machines,
//! links between two machines left of them, each on its own lane.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use super::{CLIENT, Edge, Graph, Kind, Node, Route, Stack, StackKind, by_name, push};

/// In the order of what they allow.
const ACCESS: [&str; 5] = [
    "read-only",
    "approval-required",
    "auto-accept-edits",
    "auto",
    "full-access",
];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    /// Closer to `other` than `gap` on both sides.
    fn near(&self, other: &Self, gap: f64) -> bool {
        other.x < self.x + self.width + gap
            && self.x < other.x + other.width + gap
            && other.y < self.y + self.height + gap
            && self.y < other.y + other.height + gap
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    pub x: f64,
    pub y: f64,
}

/// The tip of an arrowhead. All of them point to the right.
pub type Arrow = Place;

/// The line of one way to a machine, as an SVG path, and where the way is named on it.
#[derive(Clone, Debug, PartialEq)]
pub struct RouteLine {
    pub d: String,
    pub pill: Rect,
}

/// Room for what a link allows, in words.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Badge {
    pub rect: Rect,
    /// It grows to the right from the lane it sits on, else to the left.
    pub right: bool,
    /// There is no clear place for it: shown only while its link is looked at.
    pub on_demand: bool,
}

/// The second arrowhead of a link both ways, and the halves of its line.
#[derive(Clone, Debug, PartialEq)]
pub struct TwoWay {
    pub back_arrow: Arrow,
    pub forward: String,
    pub back: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinkLine {
    pub d: String,
    pub arrow: Arrow,
    pub two_way: Option<TwoWay>,
    /// Of a link between two saved machines.
    pub badge: Option<Badge>,
}

/// A line that a stack draws for all its machines.
#[derive(Clone, Debug, PartialEq)]
pub struct StackLine {
    /// The machine whose links these are; None for this app's ways.
    pub source: Option<String>,
    pub access: Option<String>,
    pub d: String,
    pub arrow: Option<Arrow>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct StackShape {
    /// Everything it takes: the sheets of a closed stack, or the card and the tray of an open one.
    pub rect: Rect,
    /// Its card. Opening the stack leaves it where it is.
    pub face: Rect,
    pub lines: Vec<StackLine>,
    /// Where an open stack has its machines, under its card.
    pub tray: Option<Rect>,
    /// In an open stack, the card for the machines that are not drawn.
    pub more: Option<Rect>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Client,
    Machines,
    Targets,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// Every machine drawn on its own. Those of a closed stack are not here.
    pub nodes: BTreeMap<String, Rect>,
    pub stacks: BTreeMap<String, StackShape>,
    pub routes: BTreeMap<String, RouteLine>,
    /// Links drawn one by one. Those of a stack are drawn by the stack.
    pub links: BTreeMap<String, LinkLine>,
    /// Where each column begins.
    pub columns: Vec<(Column, f64)>,
    pub width: f64,
    pub height: f64,
}

const HEADER: f64 = 28.0;
const CLIENT_HEIGHT: f64 = 44.0;
const PILL_HEIGHT: f64 = 18.0;
/// How far apart the names of the ways are in their column beside a card.
const ROUTE_PITCH: f64 = 22.0;
/// How far that column may reach into the gaps over and under its card's place.
const PILL_OVERHANG: f64 = 9.0;
const CARD: f64 = 56.0;
const CARD_TWO_LINES: f64 = 68.0;
/// The most characters of a name that the narrowest card has on one line.
const NAME_LINE: usize = 13;
/// Ways enter a card this far apart, and never wider than the spread.
const ENTRY_OF_ROUTES: (f64, f64) = (4.0, 10.0);
const TARGET: f64 = 44.0;
const STACK: f64 = 50.0;
/// The room of the line that says how many machines of a closed stack answer.
const STACK_PARTIAL: f64 = 20.0;
const STACK_LIFT: f64 = 8.0;
const CHIP_WIDTH: f64 = 124.0;
const CHIP_HEIGHT: f64 = 26.0;
const CHIP_GAP: f64 = 6.0;
/// Narrower than this a name cannot be read: a tray has one column less instead.
const CHIP_MIN_WIDTH: f64 = 60.0;
const FRAME_PAD: f64 = 8.0;
const TRAY_GAP: f64 = 4.0;
const GROUP_GAP: f64 = 28.0;
const BAY_GAP: f64 = 12.0;
const LANE_STEP: f64 = 14.0;
const LANE_CLEARANCE: f64 = 10.0;
const ARROW_LENGTH: f64 = 6.0;
/// The least run a link keeps from the last lane to a machine.
const LINK_RUN_MIN: f64 = 20.0;
/// How far apart the links of two machines enter a third.
const ENTRY_PITCH: f64 = 14.0;
const BETWEEN_STEP: f64 = 14.0;
/// Where links between machines meet a card: this far past its ways, so far apart, and so far
/// from its corner.
const PORT_FIRST: f64 = 10.0;
const PORT_PITCH: f64 = 12.0;
const PORT_MARGIN: f64 = 4.0;
const CORNER: f64 = 8.0;
const BADGE_WIDTH: f64 = 120.0;
const BADGE_HEIGHT: f64 = 20.0;
const BADGE_OVERHANG: f64 = 5.0;
const BADGE_GAP: f64 = 4.0;

/// A small map is made larger to fill its place, but no more than this.
const FIT_MAX_SCALE: f64 = 1.15;

/// Every measure across that the map can give up or take. Heights never change with the width, so
/// that only the columns move.
#[derive(Clone, Copy)]
struct Metrics {
    app: f64,
    /// The run from the card of this app to the names of the ways.
    wire: f64,
    pill: f64,
    /// The run from those to the card, in which they close up.
    pill_gap: f64,
    card: f64,
    target: f64,
    /// The run from the machines, past their lanes, to what they link to.
    link_run: f64,
    lane_first: f64,
    between_first: f64,
    between_last: f64,
}

const REGULAR: Metrics = Metrics {
    app: 136.0,
    wire: 72.0,
    pill: 82.0,
    pill_gap: 20.0,
    card: 164.0,
    target: 188.0,
    link_run: 92.0,
    lane_first: 24.0,
    between_first: 16.0,
    between_last: 6.0,
};
/// The least each can be with its words still whole.
const COMPACT: Metrics = Metrics {
    app: 124.0,
    wire: 28.0,
    pill: 72.0,
    pill_gap: 14.0,
    card: 148.0,
    target: 146.0,
    link_run: 36.0,
    lane_first: 18.0,
    between_first: 14.0,
    between_last: 4.0,
};
/// Past this the map is made larger instead.
const ROOMY: Metrics = Metrics {
    app: 148.0,
    wire: 112.0,
    pill: 88.0,
    pill_gap: 26.0,
    card: 180.0,
    target: 220.0,
    link_run: 132.0,
    lane_first: 24.0,
    between_first: 16.0,
    between_last: 6.0,
};

impl Metrics {
    fn towards(self, to: Self, t: f64) -> Self {
        let mix = |from: f64, to: f64| (from + (to - from) * t).floor();
        Self {
            app: mix(self.app, to.app),
            wire: mix(self.wire, to.wire),
            pill: mix(self.pill, to.pill),
            pill_gap: mix(self.pill_gap, to.pill_gap),
            card: mix(self.card, to.card),
            target: mix(self.target, to.target),
            link_run: mix(self.link_run, to.link_run),
            lane_first: mix(self.lane_first, to.lane_first),
            between_first: mix(self.between_first, to.between_first),
            between_last: mix(self.between_last, to.between_last),
        }
    }
}

/// What a tray has to stay within, read off the map with every stack closed: opening one neither
/// changes the scale nor moves a column.
#[derive(Clone, Copy)]
struct Room {
    width: f64,
    bay: Option<f64>,
}

#[allow(clippy::cast_precision_loss, reason = "the number of things on a map")]
fn num(count: usize) -> f64 {
    count as f64
}

fn sign(value: f64) -> f64 {
    if value == 0.0 { 0.0 } else { value.signum() }
}

/// Across, a run down or up at `via`, then across again, with rounded turns. Also the same cut
/// halfway along that run.
fn elbow(from: Place, via: f64, to: Place) -> (String, [String; 2]) {
    let (Place { x: x0, y: y0 }, Place { x: x1, y: y1 }) = (from, to);
    let dy = y1 - y0;
    let r = CORNER
        .min(dy.abs() / 2.0)
        .min((via - x0).abs())
        .min((x1 - via).abs());
    let down = sign(dy) * r;
    let (before, after) = (via - sign(via - x0) * r, via + sign(x1 - via) * r);
    let start = format!("M{x0} {y0}H{before}Q{via} {y0} {via} {}", y0 + down);
    let turn = y1 - down;
    let end = format!("V{turn}Q{via} {y1} {after} {y1}H{x1}");
    let mid = (y0 + y1) / 2.0;
    let halves = [format!("{start}V{mid}"), format!("M{via} {mid}{end}")];
    let whole = if dy.abs() < 1.0 {
        format!("M{x0} {y0}H{x1}")
    } else {
        format!("{start}{end}")
    };
    (whole, halves)
}

/// Straight to `fan`, across any lanes, then a curve.
fn curve(from: Place, to: Place, fan: f64) -> String {
    let (Place { x: x0, y: y0 }, Place { x: x1, y: y1 }) = (from, to);
    // A short run bends within itself, so it still arrives level.
    let reach = ((x1 - fan) * 0.6).min(24.0).max((x1 - fan) / 2.0);
    let lead = if fan > x0 {
        format!("H{fan}")
    } else {
        String::new()
    };
    let (one, other) = (fan + reach, x1 - reach);
    format!("M{x0} {y0}{lead}C{one} {y0} {other} {y1} {x1} {y1}")
}

/// As the web app's engine sorts a list of fewer than 64. The order it is used with is no order in the strict
/// sense, and Rust's own sort may give up on such a one.
fn sorted_by<T>(items: &mut [T], order: impl Fn(&T, &T) -> Ordering) {
    if items.len() < 2 {
        return;
    }
    let falling = order(&items[1], &items[0]) == Ordering::Less;
    let mut run = 2;
    while run < items.len() && (order(&items[run], &items[run - 1]) == Ordering::Less) == falling {
        run += 1;
    }
    if falling {
        items[..run].reverse();
    }
    for at in run..items.len() {
        let (mut left, mut right) = (0, at);
        while left < right {
            let middle = left + (right - left) / 2;
            if order(&items[at], &items[middle]) == Ordering::Less {
                right = middle;
            } else {
                left = middle + 1;
            }
        }
        items[left..=at].rotate_right(1);
    }
}

/// What a stack draws when it is open: the machines, and a card more when some are left out.
fn cells(stack: &Stack) -> usize {
    stack.shown().len() + usize::from(stack.members.len() > stack.shown().len())
}

/// What an open stack adds under its card.
fn tray_height(stack: &Stack, columns: usize) -> f64 {
    let rows = num(cells(stack).div_ceil(columns));
    TRAY_GAP + FRAME_PAD * 2.0 + rows * (CHIP_HEIGHT + CHIP_GAP) - CHIP_GAP
}

/// The place of chip `at` in the tray under a card.
fn chip(face: Rect, (columns, width): (usize, f64), at: usize) -> Rect {
    let chip = (width - FRAME_PAD * 2.0 - (num(columns) - 1.0) * CHIP_GAP) / num(columns);
    Rect {
        x: face.x + FRAME_PAD + num(at % columns) * (chip + CHIP_GAP),
        y: face.y
            + face.height
            + TRAY_GAP
            + FRAME_PAD
            + num(at / columns) * (CHIP_HEIGHT + CHIP_GAP),
        width: chip,
        height: CHIP_HEIGHT,
    }
}

/// One line into a machine or a stack, from the machine that holds the link.
struct Entry<'a> {
    key: String,
    from: &'a str,
}

/// What stands in the column at the right.
struct Item<'a> {
    id: &'a str,
    /// Else it is one machine.
    stack: Option<&'a Stack>,
    label: &'a str,
    access: &'a str,
    entries: Vec<Entry<'a>>,
}

/// What stands in the column of the saved machines.
#[derive(Clone, Copy)]
enum Member<'a> {
    Host(&'a Node),
    Fold(&'a Stack),
}

struct Row<'a> {
    members: Vec<Member<'a>>,
    items: Vec<Item<'a>>,
}

/// An item where it stands.
struct Placed<'a> {
    item: Item<'a>,
    y: f64,
    size: (f64, f64),
    /// Its height with its stack closed: where its card ends.
    closed: f64,
}

/// A machine's run to a row of shared ones.
struct Lane {
    id: String,
    from: f64,
    to: f64,
    /// Where its links turn off.
    branches: Vec<f64>,
}

impl Lane {
    fn passes(&self, at: f64) -> bool {
        at > self.from.min(self.to) && at < self.from.max(self.to)
    }

    /// What it costs to have this one nearer the cards than `outer`: every turn-off that crosses
    /// `outer`, and `outer` leaving its machine across this one.
    fn crossings(&self, outer: &Self) -> usize {
        let own = self.branches.iter().filter(|at| outer.passes(**at)).count();
        own + usize::from(self.passes(outer.from))
    }

    fn span(&self) -> f64 {
        (self.to - self.from).abs()
    }
}

/// A link between two saved machines.
struct Between<'a> {
    link: &'a Edge,
    from: usize,
    to: usize,
    two_way: bool,
    lane: usize,
}

impl Between<'_> {
    fn low(&self) -> usize {
        self.from.min(self.to)
    }

    fn high(&self) -> usize {
        self.from.max(self.to)
    }

    /// The other machine is further down than `host`.
    fn down(&self, host: usize) -> bool {
        self.low() == host
    }
}

struct Plan<'a> {
    graph: &'a Graph,
    stacks: &'a [Stack],
    metrics: Metrics,
    room: Room,
    /// The saved machines that are not folded away.
    hosts: Vec<&'a Node>,
    index: HashMap<&'a str, usize>,
    routes: HashMap<&'a str, Vec<&'a Route>>,
    /// The nearest lane first.
    between: Vec<Between<'a>>,
    lanes: usize,
    /// Machines with a link out, and on which side: true is down.
    leaves: HashSet<(usize, bool)>,
    /// The links that arrive there, as places in `between`.
    arrivals: HashMap<(usize, bool), Vec<usize>>,
}

impl<'a> Plan<'a> {
    fn new(graph: &'a Graph, stacks: &'a [Stack], metrics: Metrics, room: Room) -> Self {
        let folded: HashSet<&str> = (stacks.iter())
            .filter(|one| one.kind == StackKind::Offline)
            .flat_map(|one| one.members.iter().map(String::as_str))
            .collect();
        let hosts: Vec<&Node> = (graph.nodes.iter())
            .filter(|one| matches!(one.kind, Kind::Saved { .. }))
            .filter(|one| !folded.contains(one.id.as_str()))
            .collect();
        let index = (hosts.iter().enumerate())
            .map(|(at, one)| (one.id.as_str(), at))
            .collect();
        let mut routes: HashMap<&str, Vec<&Route>> = HashMap::new();
        for route in &graph.routes {
            routes.entry(route.to.as_str()).or_default().push(route);
        }
        let mut plan = Self {
            graph,
            stacks,
            metrics,
            room,
            hosts,
            index,
            routes,
            between: Vec::new(),
            lanes: 0,
            leaves: HashSet::new(),
            arrivals: HashMap::new(),
        };
        plan.find_between();
        plan
    }

    fn index_of(&self, id: &str) -> usize {
        self.index.get(id).copied().unwrap_or(0)
    }

    /// Shorter links take the lanes nearer the cards, and two share a lane when no machine lies
    /// between both pairs, so that a chain of links reads as one line.
    fn find_between(&mut self) {
        let pairs = self.graph.two_way();
        let mut between: Vec<Between<'a>> = (self.graph.links.iter())
            .filter_map(|link| {
                let from = *self.index.get(link.from.as_str())?;
                let to = *self.index.get(link.to.as_str())?;
                let pair = pairs.get(link.id.as_str());
                // One both ways is drawn once.
                (pair.is_none_or(|pair| pair.0.id == link.id)).then_some(Between {
                    link,
                    from,
                    to,
                    two_way: pair.is_some(),
                    lane: 0,
                })
            })
            .collect();
        between.sort_by(|left, right| {
            let reach = |one: &Between<'_>| one.high() - one.low();
            (reach(left).cmp(&reach(right))).then_with(|| left.link.id.cmp(&right.link.id))
        });
        let mut lanes: Vec<Vec<(usize, usize)>> = Vec::new();
        for link in &mut between {
            let (low, high) = (link.low(), link.high());
            let free = |lane: &Vec<(usize, usize)>| {
                !lane.iter().any(|one| one.0.max(low) < one.1.min(high))
            };
            link.lane = lanes.iter().position(free).unwrap_or(lanes.len());
            if link.lane == lanes.len() {
                lanes.push(Vec::new());
            }
            lanes[link.lane].push((low, high));
        }
        self.lanes = lanes.len();
        // Each arrowhead has a port of its own; links out on a side share one. One both ways
        // arrives at both its cards.
        for (at, link) in between.iter().enumerate() {
            let side = (link.from, link.down(link.from));
            if link.two_way {
                self.arrivals.entry(side).or_default().push(at);
            } else {
                self.leaves.insert(side);
            }
            let side = (link.to, link.down(link.to));
            self.arrivals.entry(side).or_default().push(at);
        }
        // The outer lane's nearer the middle, so that two never cross.
        for ports in self.arrivals.values_mut() {
            ports.sort_by_key(|at| std::cmp::Reverse(between[*at].lane));
        }
        self.between = between;
    }

    /// How many ways there are to a machine, and never none.
    fn ways(&self, id: &str) -> f64 {
        num(self.routes.get(id).map_or(0, Vec::len).max(1))
    }

    fn way_pitch(&self, id: &str) -> f64 {
        let ways = self.ways(id);
        if ways < 2.0 {
            0.0
        } else {
            ENTRY_OF_ROUTES.0.min(ENTRY_OF_ROUTES.1 / (ways - 1.0))
        }
    }

    /// How far from the middle of its card the outermost way enters.
    fn ways_extent(&self, id: &str) -> f64 {
        (self.ways(id) - 1.0) * self.way_pitch(id) * 0.5
    }

    fn port_pitch(&self, host: usize, down: bool) -> f64 {
        let side = (host, down);
        let ports =
            num(usize::from(self.leaves.contains(&side))
                + self.arrivals.get(&side).map_or(0, Vec::len));
        let node = self.hosts[host];
        let room = card_height(node) / 2.0 - PORT_MARGIN - self.ways_extent(&node.id) - PORT_FIRST;
        if ports < 2.0 {
            0.0
        } else {
            PORT_PITCH.min(room / (ports - 1.0))
        }
    }

    /// How far from the middle of the card of `host` the link `at` meets it.
    fn port(&self, at: usize, host: usize) -> f64 {
        let link = &self.between[at];
        let down = link.down(host);
        let side = (host, down);
        let port = if link.from == host && !link.two_way {
            0
        } else {
            let place = (self.arrivals.get(&side))
                .and_then(|ports| ports.iter().position(|one| *one == at));
            usize::from(self.leaves.contains(&side)) + place.unwrap_or(0)
        };
        let away = self.ways_extent(&self.hosts[host].id)
            + PORT_FIRST
            + num(port) * self.port_pitch(host, down);
        if down { away } else { -away }
    }

    /// The columns of an open stack's tray and how wide it is.
    fn tray(&self, stack: &Stack) -> (usize, f64) {
        if stack.kind == StackKind::Offline {
            return (1, self.metrics.card);
        }
        let closed = self.metrics.target + STACK_LIFT;
        let wide =
            |columns: usize| FRAME_PAD * 2.0 + num(columns) * (CHIP_WIDTH + CHIP_GAP) - CHIP_GAP;
        let wanted = match cells(stack) {
            ..=8 => 2,
            9..=19 => 3,
            _ => 4,
        };
        // With no room to spare, two narrow ones under the closed stack.
        if let Some(columns) = (2..=wanted).rev().find(|one| wide(*one) <= self.room.width) {
            return (columns, closed.max(wide(columns)));
        }
        let width = closed.max(self.room.width.min(wide(2)));
        let narrow = (width - FRAME_PAD * 2.0 - CHIP_GAP) / 2.0 < CHIP_MIN_WIDTH;
        (if narrow { 1 } else { 2 }, width)
    }

    /// The place a member takes in its column. With `open` false, as if its stack were closed.
    fn member_height(&self, member: Member<'_>, open: bool) -> f64 {
        match member {
            Member::Host(node) => {
                let names = (self.ways(&node.id) - 1.0) * ROUTE_PITCH + PILL_HEIGHT;
                card_height(node).max(names - PILL_OVERHANG * 2.0)
            }
            Member::Fold(stack) => {
                let tray = (open && stack.open).then(|| tray_height(stack, self.tray(stack).0));
                STACK + STACK_LIFT + tray.unwrap_or(0.0)
            }
        }
    }

    fn item_size(&self, item: &Item<'_>, open: bool) -> (f64, f64) {
        // Tall enough that each line in keeps its own entry.
        let least = 20.0 + (num(item.entries.len()) - 1.0) * ENTRY_PITCH;
        let Some(stack) = item.stack else {
            return (self.metrics.target, TARGET.max(least));
        };
        let partial = if stack.partial() { STACK_PARTIAL } else { 0.0 };
        let height = (STACK + partial).max(least) + STACK_LIFT;
        if open && stack.open {
            let (columns, width) = self.tray(stack);
            (width, height + tray_height(stack, columns))
        } else {
            (self.metrics.target + STACK_LIFT, height)
        }
    }

    /// Puts a stack where its card is, with its machines when it is open.
    fn put_stack(&self, into: &mut Layout, stack: &Stack, closed: Rect, face: Rect) {
        let mut shape = StackShape {
            rect: closed,
            face,
            lines: Vec::new(),
            tray: None,
            more: None,
        };
        if stack.open {
            let tray = self.tray(stack);
            let height = tray_height(stack, tray.0);
            shape.rect = Rect {
                width: tray.1,
                height: face.height + height,
                ..face
            };
            shape.tray = Some(Rect {
                x: face.x,
                y: face.y + face.height + TRAY_GAP,
                width: tray.1,
                height: height - TRAY_GAP,
            });
            let shown = stack.shown();
            for (at, member) in shown.iter().enumerate() {
                into.nodes.insert(member.clone(), chip(face, tray, at));
            }
            shape.more = (stack.members.len() > shown.len()).then(|| chip(face, tray, shown.len()));
        }
        into.stacks.insert(stack.id.clone(), shape);
    }

    /// What stands at the right: under each machine what only it links to, and what several link
    /// to, both by the place of the machine they stand at.
    fn items(&self) -> (HashMap<usize, Vec<Item<'a>>>, HashMap<usize, Vec<Item<'a>>>) {
        let stacked: HashSet<&str> = (self.stacks.iter())
            .flat_map(|one| one.edges.iter().map(String::as_str))
            .collect();
        let mut items: Vec<Item<'a>> = Vec::new();
        for stack in self.stacks {
            let StackKind::Targets(sources) = &stack.kind else {
                continue;
            };
            items.push(Item {
                id: &stack.id,
                stack: Some(stack),
                label: &stack.first,
                access: &sources[0].access,
                entries: (sources.iter())
                    .map(|one| Entry {
                        key: format!("{}<{}", stack.id, one.id),
                        from: &one.id,
                    })
                    .collect(),
            });
        }
        let mut into: HashMap<&str, Vec<&'a Edge>> = HashMap::new();
        for link in &self.graph.links {
            if !stacked.contains(link.id.as_str()) {
                into.entry(link.to.as_str()).or_default().push(link);
            }
        }
        for node in &self.graph.nodes {
            let Some(links) = into.get_mut(node.id.as_str()) else {
                continue;
            };
            if !matches!(node.kind, Kind::Target { .. }) {
                continue;
            }
            // From the top in the order of the machines, so the upper line is the upper one's.
            links.sort_by_key(|one| self.index_of(&one.from));
            items.push(Item {
                id: &node.id,
                stack: None,
                label: &node.label,
                access: &links[0].link.access,
                entries: (links.iter())
                    .map(|one| Entry {
                        key: one.id.clone(),
                        from: &one.from,
                    })
                    .collect(),
            });
        }
        let named = |left: &Item<'_>, right: &Item<'_>| {
            by_name(left.label, right.label).then_with(|| left.id.cmp(right.id))
        };
        let (mut own, mut shared): (Vec<_>, Vec<_>) =
            items.into_iter().partition(|one| one.entries.len() == 1);
        own.sort_by(|left, right| {
            let first = |one: &Item<'_>| {
                let access = ACCESS.iter().position(|known| *known == one.access);
                (one.stack.is_none(), std::cmp::Reverse(access))
            };
            (first(left).cmp(&first(right))).then_with(|| named(left, right))
        });
        // Under the middle one of those that link to it.
        let mean = |one: &Item<'_>| {
            let sum: usize = one.entries.iter().map(|one| self.index_of(one.from)).sum();
            num(sum) / num(one.entries.len())
        };
        shared.sort_by(|left, right| {
            (mean(left).total_cmp(&mean(right))).then_with(|| named(left, right))
        });
        let at_host = |items: Vec<Item<'a>>| {
            let mut found: HashMap<usize, Vec<Item<'a>>> = HashMap::new();
            for item in items {
                let at = self.index_of(item.entries[(item.entries.len() - 1) / 2].from);
                found.entry(at).or_default().push(item);
            }
            found
        };
        (at_host(own), at_host(shared))
    }

    /// The rows from the top. The number is the machine that a row of shared ones stands at.
    fn rows(&self) -> Vec<(Row<'a>, Option<usize>)> {
        let (mut own, mut shared) = self.items();
        let linked: HashSet<&str> = (self.graph.links.iter())
            .flat_map(|one| [one.from.as_str(), one.to.as_str()])
            .collect();
        let mut rows: Vec<(Row<'a>, Option<usize>)> = Vec::new();
        // The last row is a shared one, beside which a machine without links can stand.
        let beside = |rows: &mut Vec<(Row<'a>, Option<usize>)>, member| match rows.last_mut() {
            Some((row, Some(_))) => row.members.push(member),
            _ => rows.push((
                Row {
                    members: vec![member],
                    items: Vec::new(),
                },
                None,
            )),
        };
        for (at, host) in self.hosts.iter().enumerate() {
            if !linked.contains(host.id.as_str()) {
                beside(&mut rows, Member::Host(host));
                continue;
            }
            rows.push((
                Row {
                    members: vec![Member::Host(host)],
                    items: own.remove(&at).unwrap_or_default(),
                },
                None,
            ));
            if let Some(items) = shared.remove(&at) {
                let members = Vec::new();
                rows.push((Row { members, items }, Some(at)));
            }
        }
        for stack in self.stacks {
            if stack.kind == StackKind::Offline {
                beside(&mut rows, Member::Fold(stack));
            }
        }
        rows
    }

    fn draw(&self) -> Layout {
        let m = self.metrics;
        let mut into = Layout::default();
        let channel = if self.lanes == 0 {
            0.0
        } else {
            m.between_last + (num(self.lanes) - 1.0) * BETWEEN_STEP + m.between_first
        };
        let card_x = m.app + m.wire + m.pill + m.pill_gap + channel;
        // Rows are as far apart as if every stack were closed: an open one grows down from where
        // its card was, and moves only what its tray would cover.
        let mut placed: Vec<Placed<'a>> = Vec::new();
        // Which row of shared machines an item is in.
        let mut bands: Vec<Option<usize>> = Vec::new();
        let mut column: Vec<(Member<'a>, f64)> = Vec::new();
        // The middle of each member with every stack closed: these place the card of this app.
        let mut rest: Vec<f64> = Vec::new();
        let mut y = HEADER;
        let (mut card_floor, mut bay_floor) = (f64::NEG_INFINITY, f64::NEG_INFINITY);
        for (row, band) in self.rows() {
            let heights: Vec<f64> = (row.members.iter())
                .map(|one| self.member_height(*one, false))
                .collect();
            let sizes: Vec<f64> = (row.items.iter())
                .map(|one| self.item_size(one, false).1)
                .collect();
            let total = |all: &[f64], gap: f64| all.iter().fold(-gap, |sum, one| sum + one + gap);
            let cards = total(&heights, GROUP_GAP);
            let bay = total(&sizes, BAY_GAP);
            let height = cards.max(bay);
            let mut rest_y = y + (height - cards) / 2.0;
            for (member, own) in row.members.into_iter().zip(heights) {
                let card_y = rest_y.max(card_floor);
                match member {
                    Member::Host(node) => {
                        let middle = card_y + own / 2.0;
                        let card = card_height(node);
                        let rect = Rect {
                            x: card_x,
                            y: middle - card / 2.0,
                            width: m.card,
                            height: card,
                        };
                        into.nodes.insert(node.id.clone(), rect);
                        column.push((member, middle));
                        rest.push(rest_y + own / 2.0);
                    }
                    Member::Fold(stack) => {
                        let closed = Rect {
                            x: card_x,
                            y: card_y,
                            width: m.card,
                            height: own,
                        };
                        let face = Rect {
                            x: card_x,
                            y: card_y + STACK_LIFT,
                            width: m.card - STACK_LIFT,
                            height: STACK,
                        };
                        self.put_stack(&mut into, stack, closed, face);
                        column.push((member, face.y + face.height / 2.0));
                        rest.push(rest_y + STACK_LIFT + face.height / 2.0);
                    }
                }
                card_floor = card_y + self.member_height(member, true) + GROUP_GAP;
                rest_y += own + GROUP_GAP;
            }
            let mut rest_y = y + (height - bay) / 2.0;
            for (item, closed) in row.items.into_iter().zip(sizes) {
                let y = rest_y.max(bay_floor);
                let size = self.item_size(&item, true);
                bay_floor = y + size.1 + BAY_GAP;
                rest_y += closed + BAY_GAP;
                bands.push(band);
                placed.push(Placed {
                    item,
                    y,
                    size,
                    closed,
                });
            }
            y += height + GROUP_GAP;
        }
        into.height = (HEADER + CLIENT_HEIGHT)
            .max(y - GROUP_GAP)
            .max(card_floor - GROUP_GAP)
            .max(bay_floor - BAY_GAP);
        let middles: HashMap<&str, f64> = (column.iter())
            .filter_map(|(member, middle)| match member {
                Member::Host(node) => Some((node.id.as_str(), *middle)),
                Member::Fold(_) => None,
            })
            .collect();
        let bay = self.draw_targets(&mut into, card_x + m.card, &placed, &bands, &middles);
        let pills = self.draw_ways(&mut into, card_x, &column, &rest);
        self.draw_between(&mut into, card_x, &middles, &pills);
        into.columns.push((Column::Client, 0.0));
        if !column.is_empty() {
            into.columns.push((Column::Machines, card_x));
        }
        if !placed.is_empty() {
            into.columns.push((Column::Targets, bay));
        }
        into
    }

    /// What stands at the right and the links to it. Gives where that column begins.
    fn draw_targets(
        &self,
        into: &mut Layout,
        card_right: f64,
        placed: &[Placed<'a>],
        bands: &[Option<usize>],
        middles: &HashMap<&str, f64>,
    ) -> f64 {
        // What a line into an item points at: the machine, or the stack's card.
        let face = |one: &Placed<'_>| {
            let lift = if one.item.stack.is_some() {
                STACK_LIFT
            } else {
                0.0
            };
            (one.y + lift, one.closed - lift)
        };
        let middle = |id: &str| middles.get(id).copied().unwrap_or(0.0);
        // Where each line into an item arrives.
        let mut arrives: HashMap<&str, f64> = HashMap::new();
        // One lane per machine for each shared row it reaches.
        let mut turns: BTreeMap<(&str, usize), Vec<&str>> = BTreeMap::new();
        for (one, band) in placed.iter().zip(bands) {
            let (top, height) = face(one);
            let last = num(one.item.entries.len()) - 1.0;
            for (at, entry) in one.item.entries.iter().enumerate() {
                let y = top + height / 2.0 + (num(at) - last / 2.0) * ENTRY_PITCH;
                arrives.insert(&entry.key, y);
                if let Some(band) = band {
                    push(&mut turns, (entry.from, *band), entry.key.as_str());
                }
            }
        }
        let mut lanes: Vec<(Lane, Vec<&str>)> = (turns.into_iter())
            .map(|((host, band), keys)| {
                let from = middle(host);
                let branches: Vec<f64> = keys.iter().map(|key| arrives[key]).collect();
                let far = |far: f64, at: &f64| {
                    if (at - from).abs() > (far - from).abs() {
                        *at
                    } else {
                        far
                    }
                };
                let to = branches[1..].iter().fold(branches[0], far);
                let id = format!("{host}>{}", self.hosts[band].id);
                (
                    Lane {
                        id,
                        from,
                        to,
                        branches,
                    },
                    keys,
                )
            })
            .collect();
        lanes.sort_by(|left, right| left.0.id.cmp(&right.0.id));
        sorted_by(&mut lanes, |(left, _), (right, _)| {
            (left.crossings(right).cmp(&right.crossings(left)))
                .then_with(|| left.span().total_cmp(&right.span()))
        });
        let mut taken: Vec<Vec<(f64, f64)>> = Vec::new();
        let mut trunks: HashMap<&str, (f64, f64)> = HashMap::new();
        for (lane, keys) in &lanes {
            let (top, bottom) = (lane.from.min(lane.to), lane.from.max(lane.to));
            let free = |one: &Vec<(f64, f64)>| {
                !(one.iter())
                    .any(|one| one.0 < bottom + LANE_CLEARANCE && top - LANE_CLEARANCE < one.1)
            };
            let at = taken.iter().position(free).unwrap_or(taken.len());
            if at == taken.len() {
                taken.push(Vec::new());
            }
            taken[at].push((top, bottom));
            let x = card_right + self.metrics.lane_first + num(at) * LANE_STEP;
            trunks.extend(keys.iter().map(|key| (*key, (lane.from, x))));
        }
        let fan = if taken.is_empty() {
            card_right
        } else {
            card_right + self.metrics.lane_first + num(taken.len()) * LANE_STEP
        };
        // What an open stack pushed down can need a lane more. It comes out of the run to the
        // column while that has any to give, so that the column stays where it was.
        let bay = match self.room.bay {
            None => fan + self.metrics.link_run,
            Some(bay) => bay.max(fan + self.metrics.link_run.min(LINK_RUN_MIN)),
        };
        let line = |entry: &Entry<'_>| {
            let y = arrives[entry.key.as_str()];
            let to = Place {
                x: bay - ARROW_LENGTH,
                y,
            };
            let d = match trunks.get(entry.key.as_str()) {
                None => {
                    let y = middle(entry.from);
                    curve(Place { x: card_right, y }, to, fan)
                }
                Some((y, x)) => {
                    elbow(
                        Place {
                            x: card_right,
                            y: *y,
                        },
                        *x,
                        to,
                    )
                    .0
                }
            };
            (d, Place { x: bay, y })
        };
        into.width = fan;
        for one in placed {
            into.width = into.width.max(bay + one.size.0);
            let closed = Rect {
                x: bay,
                y: one.y,
                width: one.size.0,
                height: one.size.1,
            };
            let Some(stack) = one.item.stack else {
                into.nodes.insert(one.item.id.to_owned(), closed);
                for entry in &one.item.entries {
                    let (d, arrow) = line(entry);
                    let line = LinkLine {
                        d,
                        arrow,
                        two_way: None,
                        badge: None,
                    };
                    into.links.insert(entry.key.clone(), line);
                }
                continue;
            };
            let (y, height) = face(one);
            let width = self.metrics.target;
            let card = Rect {
                x: bay,
                y,
                width,
                height,
            };
            self.put_stack(into, stack, closed, card);
            let (Some(shape), StackKind::Targets(sources)) =
                (into.stacks.get_mut(&stack.id), &stack.kind)
            else {
                continue;
            };
            shape.lines = (one.item.entries.iter().zip(sources))
                .map(|(entry, source)| {
                    let (d, arrow) = line(entry);
                    StackLine {
                        source: Some(source.id.clone()),
                        access: Some(source.access.clone()),
                        d,
                        arrow: Some(arrow),
                    }
                })
                .collect();
        }
        bay
    }

    /// This app and its ways to the machines. They leave it a little apart, in the order they
    /// arrive, so that they never cross. Machines folded away have one for all.
    fn draw_ways(
        &self,
        into: &mut Layout,
        card_x: f64,
        column: &[(Member<'a>, f64)],
        rest: &[f64],
    ) -> Vec<Rect> {
        let m = self.metrics;
        let middle = match (rest.first(), rest.last()) {
            (Some(first), Some(last)) => (first + last) / 2.0,
            _ => HEADER + CLIENT_HEIGHT / 2.0,
        };
        let client = Rect {
            x: 0.0,
            y: middle - CLIENT_HEIGHT / 2.0,
            width: m.app,
            height: CLIENT_HEIGHT,
        };
        into.nodes.insert(CLIENT.to_owned(), client);
        // Whose it is, where it is named, and where it enters.
        let mut wires: Vec<(Result<&Route, &Stack>, f64, f64)> = Vec::new();
        for (member, middle) in column {
            match member {
                Member::Fold(stack) => wires.push((Err(stack), *middle, *middle)),
                Member::Host(node) => {
                    let routes = self.routes.get(node.id.as_str());
                    let routes = routes.map(Vec::as_slice).unwrap_or_default();
                    for (at, route) in routes.iter().enumerate() {
                        let away = num(at) - (num(routes.len()) - 1.0) / 2.0;
                        let enters = middle + away * self.way_pitch(&node.id);
                        wires.push((Ok(route), middle + away * ROUTE_PITCH, enters));
                    }
                }
            }
        }
        let pill_x = m.app + m.wire;
        let right = pill_x + m.pill;
        let close = right + m.pill_gap;
        let last = num(wires.len()) - 1.0;
        let fan = (CLIENT_HEIGHT - 20.0).min(last * 4.0);
        let mut pills = Vec::new();
        for (at, (whose, named, enters)) in wires.into_iter().enumerate() {
            let away = if last < 1.0 {
                0.0
            } else {
                (num(at) / last - 0.5) * fan
            };
            let from = Place {
                x: m.app,
                y: middle + away,
            };
            let to = Place {
                x: pill_x,
                y: named,
            };
            let closing = if enters == named {
                String::new()
            } else {
                let (one, other) = (right + m.pill_gap / 2.0, close - m.pill_gap / 2.0);
                format!("H{right}C{one} {named} {other} {enters} {close} {enters}")
            };
            let d = format!("{}{closing}H{card_x}", curve(from, to, m.app));
            match whose {
                Err(stack) => {
                    if let Some(shape) = into.stacks.get_mut(&stack.id) {
                        shape.lines.push(StackLine {
                            source: None,
                            access: None,
                            d,
                            arrow: None,
                        });
                    }
                }
                Ok(route) => {
                    let pill = Rect {
                        x: pill_x,
                        y: named - PILL_HEIGHT / 2.0,
                        width: m.pill,
                        height: PILL_HEIGHT,
                    };
                    into.height = into.height.max(pill.y + pill.height);
                    into.routes.insert(route.id.clone(), RouteLine { d, pill });
                    pills.push(pill);
                }
            }
        }
        pills
    }

    /// Links between machines. Each says what it allows on its own lane, in a gap between two
    /// cards, where that covers nothing.
    fn draw_between(
        &self,
        into: &mut Layout,
        card_x: f64,
        middles: &HashMap<&str, f64>,
        pills: &[Rect],
    ) {
        let end = |at: usize, host: usize| {
            let middle = middles.get(self.hosts[host].id.as_str());
            middle.copied().unwrap_or(0.0) + self.port(at, host)
        };
        let runs: Vec<(f64, f64, f64)> = (self.between.iter().enumerate())
            .map(|(at, link)| {
                let x = card_x - self.metrics.between_first - num(link.lane) * BETWEEN_STEP;
                (x, end(at, link.from), end(at, link.to))
            })
            .collect();
        let mut names: Vec<Rect> = Vec::new();
        for (at, link) in self.between.iter().enumerate() {
            let (x, from, to) = runs[at];
            let mut gaps = Vec::new();
            for host in link.low()..link.high() {
                let above = into.nodes[&self.hosts[host].id];
                let below = into.nodes[&self.hosts[host + 1].id];
                gaps.push(above.y + above.height + GROUP_GAP / 2.0);
                gaps.push(below.y - GROUP_GAP / 2.0);
            }
            if link.to < link.from {
                gaps.reverse();
            }
            let place = |gap: f64, right: bool| Badge {
                rect: Rect {
                    x: if right {
                        x - BADGE_OVERHANG
                    } else {
                        x + BADGE_OVERHANG - BADGE_WIDTH
                    },
                    y: gap - BADGE_HEIGHT / 2.0,
                    width: BADGE_WIDTH,
                    height: BADGE_HEIGHT,
                },
                right,
                on_demand: false,
            };
            let clear = |badge: &Badge| {
                let rect = badge.rect;
                let lane = |(other, run): (usize, &(f64, f64, f64))| {
                    other != at
                        && run.0 > rect.x
                        && run.0 < rect.x + rect.width
                        && run.1.min(run.2) < rect.y + rect.height
                        && run.1.max(run.2) > rect.y
                };
                !names.iter().any(|one| rect.near(one, BADGE_GAP))
                    && !runs.iter().enumerate().any(lane)
                    && !pills.iter().any(|one| rect.near(one, 0.0))
            };
            let mut places = gaps
                .iter()
                .flat_map(|gap| [place(*gap, true), place(*gap, false)]);
            let first = places.clone().next();
            let badge = match places.find(clear) {
                Some(badge) => {
                    names.push(badge.rect);
                    Some(badge)
                }
                None => first.map(|badge| Badge {
                    on_demand: true,
                    ..badge
                }),
            };
            let start = if link.two_way {
                card_x - ARROW_LENGTH
            } else {
                card_x
            };
            let tip = Place {
                x: card_x - ARROW_LENGTH,
                y: to,
            };
            let (d, [back, forward]) = elbow(Place { x: start, y: from }, x, tip);
            let line = LinkLine {
                d,
                arrow: Place { x: card_x, y: to },
                two_way: link.two_way.then_some(TwoWay {
                    back_arrow: Place { x: card_x, y: from },
                    forward,
                    back,
                }),
                badge,
            };
            into.links.insert(link.link.id.clone(), line);
        }
    }
}

/// A card is as high as its name needs, whatever is attached to it.
fn card_height(node: &Node) -> f64 {
    if node.label.encode_utf16().count() > NAME_LINE {
        CARD_TWO_LINES
    } else {
        CARD
    }
}

/// The map for a place of this width. It gives up room between things before it is made smaller,
/// and takes more on a wide one, up to a point. With no width it has its regular measures.
#[must_use]
pub fn layout(graph: &Graph, stacks: &[Stack], width: Option<f64>) -> Layout {
    let closed: Vec<Stack> = (stacks.iter().cloned())
        .map(|one| Stack { open: false, ..one })
        .collect();
    // The measures are those of the map with every stack closed.
    let (metrics, drawn) = measured(graph, &closed, width);
    if !stacks.iter().any(|one| one.open) {
        return drawn;
    }
    let bay = (drawn.columns.iter())
        .find(|one| one.0 == Column::Targets)
        .map(|one| one.1);
    let room = width.map_or(f64::INFINITY, |width| {
        // How much of the map is seen across at the scale it has while closed.
        let room = width - padding(width) * 2.0;
        room / FIT_MAX_SCALE.min(room / drawn.width) - bay.unwrap_or(0.0)
    });
    Plan::new(graph, stacks, metrics, Room { width: room, bay }).draw()
}

fn measured(graph: &Graph, stacks: &[Stack], width: Option<f64>) -> (Metrics, Layout) {
    let with = |metrics| {
        let room = Room {
            width: f64::INFINITY,
            bay: None,
        };
        (metrics, Plan::new(graph, stacks, metrics, room).draw())
    };
    let regular = with(REGULAR);
    let Some(width) = width else {
        return regular;
    };
    let room = width - padding(width) * 2.0;
    let narrow = room < regular.1.width;
    // Wider than the regular one, the map is made larger first.
    let wanted = if narrow { room } else { room / FIT_MAX_SCALE };
    if !narrow && wanted <= regular.1.width {
        return regular;
    }
    let limit = if narrow { COMPACT } else { ROOMY };
    let end = with(limit);
    let enough = if narrow {
        end.1.width >= wanted
    } else {
        end.1.width <= wanted
    };
    if enough {
        return end;
    }
    let t = (wanted - regular.1.width) / (end.1.width - regular.1.width);
    with(REGULAR.towards(limit, t))
}

/// The width a layout is made for: in steps, so that a window that changes is laid out rarely.
#[must_use]
pub fn layout_width(width: f64) -> f64 {
    (width / 16.0).floor() * 16.0
}

/// The margin around the map.
pub(super) fn padding(width: f64) -> f64 {
    if width < 720.0 { 16.0 } else { 28.0 }
}

pub(super) fn scale(room: f64, extent: f64, padding: f64) -> f64 {
    ((room - padding * 2.0) / extent.max(1.0)).max(0.01)
}

/// Where the map is in its place, and how large.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub x: f64,
    pub y: f64,
    pub scale: f64,
}

/// The whole map in the middle, as large as it can be.
#[must_use]
pub fn fit(layout: &Layout, width: f64, height: f64) -> View {
    let padding = padding(width);
    let scale = FIT_MAX_SCALE
        .min(scale(width, layout.width, padding))
        .min(scale(height, layout.height, padding));
    View {
        x: (width - layout.width * scale) / 2.0,
        y: (height - layout.height * scale) / 2.0,
        scale,
    }
}

/// How high the place of the map wants to be at this width.
#[must_use]
pub fn canvas_height(layout: &Layout, width: f64, least: f64, most: f64) -> f64 {
    let padding = padding(width);
    let scale = FIT_MAX_SCALE.min(scale(width, layout.width, padding));
    (layout.height * scale + padding * 2.0)
        .ceil()
        .min(most)
        .max(least)
}
