//! The map of machines and links on the settings page "Environments" (`EnvironmentsMap.tsx`,
//! `EnvironmentsMapDetails.tsx`): this app, the machines it has saved, the machines only those
//! link to, and under the map what is known of the one that is chosen.

use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

use rune::{
    Color, Cursor, Drag, El, Icon, Key, KeyEvent, LineCap, MagnifyEvent, Path, Phase as Hold,
    PointerEvent, ScrollSpec, Shape, TextEdit, TextStyle, Tx, col, el, icon, row, text,
};
use rune_kit::TextInput;
use talia_native_client::handoff::{Health, Link};
use talia_native_client::linking;
use talia_native_client::machines_map::{
    Action, Around, Arrow, CLIENT, Column, Edge, Focus, Fold, Graph, Kind, Known, Layout, Node,
    Phase, Place, Rect, RouteState, Stack, StackKind, StackShape, around, moves::search, stacks,
};
use talia_native_client::time::millis;
use talia_native_client::usage::date_time_local;
use talia_native_parts::button::{Button, IconButton, Size, Square, Variant};
use talia_native_parts::values;

use crate::app::machines_map::Frame;
use crate::app::map_links::{Over, PLUS, over, plus};
use crate::app::{App, Main};
use crate::glance_view::machine_sign;
use crate::icons;
use crate::look::{Look, SMALL_MEDIUM, TINY, TINY_MEDIUM};

/// Under this width the page has its list instead: the names would be too small to read.
pub(crate) const ROOM: f32 = 480.0;
/// A list of more machines than this has a field to narrow it.
const LONG: usize = 9;
/// What a link allows, from the least to the most: its line gets heavier and darker.
const WIDTHS: [f32; 5] = [1.25, 1.75, 2.25, 2.75, 3.5];
const STRENGTHS: [f32; 5] = [0.4, 0.5, 0.62, 0.76, 0.9];
/// What is not in focus steps back; lines more than cards, for they cross each other.
const BACK: f32 = 0.4;
const LINE_BACK: f32 = 0.25;
/// How near a line the pointer is on it.
const REACH: f32 = 7.0;
const NAME: TextStyle = TINY_MEDIUM.lh(16.0);
const FINE: TextStyle = TextStyle::new(11.0, 400.0).lh(16.0);
/// The cards in an open stack are this low, and have one line.
const COMPACT: f64 = 32.0;
/// One step of the buttons and the keys.
const LARGER: f64 = 1.25;
const SMALLER: f64 = 0.8;
/// The room of the line in a stack's card that says how many machines answer.
const PARTIAL: f32 = 20.0;

#[allow(clippy::cast_possible_truncation)]
fn pt(number: f64) -> f32 {
    number as f32
}

fn at(rect: Rect, one: El) -> El {
    one.absolute(pt(rect.x), pt(rect.y))
        .w(pt(rect.width))
        .h(pt(rect.height))
}

fn count(number: usize, one: &str, more: &str) -> String {
    format!("{number} {}", if number == 1 { one } else { more })
}

/// How much a link allows, of five.
fn level(access: &str) -> usize {
    let known = linking::ACCESS.iter().position(|one| one.0 == access);
    known.unwrap_or_default()
}

fn access_words(access: &str) -> &'static str {
    linking::ACCESS[level(access)].1
}

fn attention(health: &Health) -> bool {
    *health != Health::Reachable(None)
}

/// The worst first.
fn trouble(health: &Health) -> u8 {
    match health {
        Health::Expired => 0,
        Health::Failing(_) => 1,
        Health::Unreachable(_) => 2,
        Health::Reachable(Some(_)) => 3,
        Health::Reachable(None) => 4,
    }
}

fn tone(look: &Look, health: &Health) -> Color {
    match health {
        Health::Expired | Health::Failing(_) => look.failed,
        Health::Unreachable(_) | Health::Reachable(None) => look.muted,
        Health::Reachable(Some(_)) => look.waiting,
    }
}

fn health_words(health: &Health) -> String {
    match health {
        Health::Expired => "Expired".to_owned(),
        Health::Unreachable(_) => "Not answering".to_owned(),
        Health::Failing(_) => "Failing".to_owned(),
        Health::Reachable(None) => "Reachable".to_owned(),
        Health::Reachable(Some(days)) => {
            format!(
                "Expires in {days} {}",
                if *days == 1 { "day" } else { "days" }
            )
        }
    }
}

/// Its line says the same without a colour.
fn health_dash(health: &Health) -> &'static [f32] {
    match health {
        Health::Expired => &[1.0, 5.0],
        Health::Failing(_) => &[8.0, 3.0, 1.0, 3.0],
        Health::Unreachable(_) => &[5.0, 4.0],
        Health::Reachable(_) => &[],
    }
}

/// The colour, the width and the dashes of a way's line.
fn way_line(look: &Look, state: RouteState) -> (Color, f32, &'static [f32]) {
    match state {
        RouteState::InUse => (look.done, 1.75, &[]),
        RouteState::Standby => (look.muted.alpha(0.6), 1.0, &[]),
        RouteState::Trying => (look.waiting, 1.0, &[1.0, 4.0]),
        RouteState::Down | RouteState::Idle => (look.muted.alpha(0.6), 1.0, &[4.0, 4.0]),
    }
}

fn way_words(state: RouteState) -> &'static str {
    match state {
        RouteState::InUse => "In use",
        RouteState::Standby => "Standby",
        RouteState::Trying => "Connecting",
        RouteState::Down | RouteState::Idle => "Not connected",
    }
}

fn dot(look: &Look, phase: Phase) -> Color {
    match phase {
        Phase::Connected => look.done,
        Phase::Connecting | Phase::Reconnecting | Phase::Unapproved => look.waiting,
        Phase::Offline | Phase::Off => look.muted.alpha(0.5),
    }
}

/// One drawn line, in the coordinates of the map.
struct Stroke {
    d: String,
    width: f32,
    ink: Color,
    dash: &'static [f32],
}

/// The strokes of one way or link and the tips of its arrows. The first says that it is in focus.
type Line = (bool, Vec<Stroke>, Vec<(String, Color)>);

/// A line in dashes: drawn and left out in turn, in points.
fn stroke(shape: Shape, line: &Stroke) -> Shape {
    if line.dash.is_empty() {
        return shape.stroke_svg(&line.d, line.width, LineCap::Round, line.ink);
    }
    let mut shape = shape;
    for part in Path::from_svg(&line.d).subpaths {
        let mut points = part.points;
        if part.closed
            && let Some(&first) = points.first()
        {
            points.push(first);
        }
        let length: f32 = { points.windows(2) }
            .map(|two| (two[1][0] - two[0][0]).hypot(two[1][1] - two[0][1]))
            .sum();
        let mut from = 0.0;
        let mut dashes = line.dash.iter().cycle();
        while from < length
            && let (Some(on), Some(off)) = (dashes.next(), dashes.next())
        {
            let piece = rune::shape::slice(&points, from, (from + on).min(length));
            for two in piece.windows(2) {
                shape = shape.line(two[0], two[1], line.width, LineCap::Round, line.ink);
            }
            from += on + off;
        }
    }
    shape
}

fn arrow(tip: Arrow, long: f64, wide: f64) -> String {
    let (x, y) = (tip.x, tip.y);
    format!(
        "M{} {}L{x} {y}L{} {}Z",
        x - long,
        y - wide,
        x - long,
        y + wide
    )
}

/// The outline of a box in dashes, which borders do not have.
pub(crate) fn dashed(
    [width, height]: [f32; 2],
    radius: f32,
    thick: f32,
    ink: Color,
    dash: &'static [f32],
) -> Shape {
    let (w, h, r, half) = (width - thick, height - thick, radius, thick / 2.0);
    let d = format!(
        "M{r} {half}H{}A{r} {r} 0 0 1 {w} {r}V{}A{r} {r} 0 0 1 {} {h}H{r}A{r} {r} 0 0 1 {half} {}V{r}A{r} {r} 0 0 1 {r} {half}Z",
        w - r,
        h - r,
        w - r,
        h - r,
    );
    let line = Stroke {
        d,
        width: thick,
        ink,
        dash,
    };
    stroke(Shape::new(), &line)
}

fn dashed_edge(width: f32, height: f32, radius: f32, ink: Color, dash: &'static [f32]) -> El {
    el().absolute(0.0, 0.0)
        .w(width)
        .h(height)
        .shape_with(move |_, _| dashed([width, height], radius, 1.0, ink, dash))
}

/// Five rising bars, filled as far as the link allows.
fn meter(access: &str, ink: Color) -> El {
    let level = level(access);
    el().w(19.0).h(12.0).shape_with(move |_, _| {
        let mut shape = Shape::new();
        for (step, x) in [0.0, 4.0, 8.0, 12.0, 16.0].into_iter().enumerate() {
            let height = 4.0 + x / 2.0;
            let ink = if step <= level {
                ink
            } else {
                ink.alpha(ink.a * 0.22)
            };
            shape = shape.rounded_rect([x, 12.0 - height, 3.0, height], 0.75, ink);
        }
        shape
    })
}

fn health_sign(look: &Look, health: &Health) -> El {
    let ink = tone(look, health);
    match health {
        Health::Expired => icon(&icons::CLOSE, 12.0).color(ink),
        Health::Failing(_) => icon(&icons::WARNING, 12.0).color(ink),
        Health::Reachable(Some(_)) => icon(&icons::CLOCK, 12.0).color(ink),
        Health::Unreachable(_) => el().size(8.0, 8.0).radius(4.0).border(1.0, ink),
        Health::Reachable(None) => el().size(8.0, 8.0).radius(4.0).fill(look.done),
    }
}

/// The map as it is drawn now, for the parts of the picture.
struct Drawn<'a> {
    look: &'a Look,
    app: &'a App,
    graph: &'a Graph,
    stacks: &'a [Stack],
    layout: &'a Layout,
    frame: &'a Rc<Frame>,
    /// The machines a search names. None: nothing is searched for.
    matches: Option<BTreeSet<String>>,
    /// What is in focus, and what goes with it. Everything where nothing is.
    focus: Option<&'a Focus>,
    lit: Option<Around>,
    /// What the pointer is over that draws the plus of a machine, given with it.
    pulled: Option<(&'a str, Over)>,
}

impl Drawn<'_> {
    fn chosen(&self, focus: &Focus) -> bool {
        self.app.machines.map.chosen.as_ref() == Some(focus)
    }

    /// The plus is over this machine: letting it go asks about a link to it.
    fn goes_to(&self, node: &str) -> bool {
        matches!(&self.pulled, Some((_, Over::Machine(to) | Over::Stack(to))) if to == node)
    }

    /// What letting go of the plus of `source` there starts.
    fn starts(&self, source: &str, target: &str) -> Option<Action> {
        let picked = &self.app.machines.map.picked;
        { self.graph }.link_action(self.stacks, picked, source, Some(target))
    }

    fn line_lit(&self, id: &str) -> bool {
        self.lit.as_ref().is_none_or(|lit| lit.edges.contains(id))
    }

    fn node_lit(&self, id: &str) -> bool {
        self.lit.as_ref().is_none_or(|lit| lit.nodes.contains(id))
    }

    fn found(&self, id: &str) -> bool {
        self.matches.as_ref().is_none_or(|all| all.contains(id))
    }

    fn stack_lit(&self, stack: &Stack) -> bool {
        self.lit.is_none() || stack.edges.iter().any(|one| self.line_lit(one))
    }

    fn label(&self, id: &str) -> &str {
        self.graph.node(id).map_or("", |one| one.label.as_str())
    }

    fn edges_to(&self, id: &str) -> Vec<&Edge> {
        self.graph.links.iter().filter(|one| one.to == id).collect()
    }

    /// Every line, those in focus last: they lie over the others.
    fn lines(&self) -> El {
        let look = self.look;
        let mut strokes: Vec<Line> = Vec::new();
        for route in &self.graph.routes {
            let Some(line) = self.layout.routes.get(&route.id) else {
                continue;
            };
            let lit = self.line_lit(&route.id);
            let (ink, width, dash) = way_line(look, route.state);
            let ink = if lit {
                ink
            } else {
                ink.alpha(ink.a * LINE_BACK)
            };
            let line = Stroke {
                d: line.d.clone(),
                width,
                ink,
                dash,
            };
            strokes.push((lit, vec![line], Vec::new()));
        }
        for stack in self.stacks {
            let Some(shape) = self.layout.stacks.get(&stack.id) else {
                continue;
            };
            for line in &shape.lines {
                let mine = { line.source.as_ref() }.is_none_or(|one| self.node_lit(one));
                let lit = self.stack_lit(stack) && mine;
                let (mut ink, width, dash) = match &line.access {
                    // One line for the ways to all of them, none in use.
                    None => way_line(look, RouteState::Idle),
                    Some(access) => {
                        let level = level(access);
                        let strong = self.lit.is_some() && lit;
                        let strength = if strong { 1.0 } else { STRENGTHS[level] };
                        (look.text.alpha(strength), WIDTHS[level], [].as_slice())
                    }
                };
                if !lit {
                    ink = ink.alpha(ink.a * LINE_BACK);
                }
                let tip = line.arrow.map(|tip| (arrow(tip, 8.0, 4.5), ink));
                let line = Stroke {
                    d: line.d.clone(),
                    width,
                    ink,
                    dash,
                };
                strokes.push((lit, vec![line], tip.into_iter().collect()));
            }
        }
        let both = self.graph.two_way();
        for edge in &self.graph.links {
            let Some(line) = self.layout.links.get(&edge.id) else {
                continue;
            };
            let chosen = self.chosen(&Focus::Edge(edge.id.clone()));
            let focused = chosen || (self.lit.is_some() && self.line_lit(&edge.id));
            let level = level(&edge.link.access);
            let strength = match () {
                () if focused => 1.0,
                () if self.lit.is_some() => STRENGTHS[level] * LINE_BACK,
                () => STRENGTHS[level],
            };
            let back = both.get(edge.id.as_str()).map(|(_, back)| *back);
            // A link both ways has two halves, each into the machine it reaches: trouble of one
            // direction shows at its own end.
            let parts = match (&line.two_way, back) {
                (Some(two), Some(back)) => vec![
                    (&two.forward, line.arrow, &edge.health),
                    (&two.back, two.back_arrow, &back.health),
                ],
                _ => vec![(&line.d, line.arrow, &edge.health)],
            };
            let mut lines = Vec::new();
            let mut tips = Vec::new();
            for (d, tip, health) in parts {
                let ink = match () {
                    () if chosen => look.link,
                    () if attention(health) => tone(look, health),
                    () => look.text,
                };
                let ink = ink.alpha(ink.a * strength);
                lines.push(Stroke {
                    d: d.clone(),
                    // Heavier too, for who does not see the colour.
                    width: WIDTHS[level] + if chosen { 1.0 } else { 0.0 },
                    ink,
                    dash: health_dash(health),
                });
                tips.push((arrow(tip, 7.0, 4.0), ink));
            }
            strokes.push((focused || self.lit.is_none(), lines, tips));
        }
        strokes.sort_by_key(|one| one.0);
        el().absolute(0.0, 0.0)
            .w(pt(self.layout.width))
            .h(pt(self.layout.height))
            .shape_with(move |_, _| {
                let mut shape = Shape::new();
                for (_, lines, tips) in &strokes {
                    for line in lines {
                        shape = stroke(shape, line);
                    }
                    for (tip, ink) in tips {
                        shape = shape.fill_svg(tip, *ink);
                    }
                }
                shape
            })
    }

    /// The names on the ways. A name stays solid when it steps back, so no line shows through.
    fn way_names(&self) -> Vec<El> {
        let look = self.look;
        let names = self.graph.routes.iter().filter_map(|route| {
            let pill = self.layout.routes.get(&route.id)?.pill;
            let lit = self.line_lit(&route.id);
            let (ink, edge) = match route.state {
                _ if !lit => (look.muted.alpha(0.45), look.line),
                RouteState::InUse => (look.text, look.done.alpha(0.7)),
                RouteState::Trying => (look.muted, look.waiting.alpha(0.6)),
                RouteState::Standby | RouteState::Down | RouteState::Idle => {
                    (look.muted, look.line)
                }
            };
            Some(
                at(pill, row())
                    .key(format!("map-way:{}", route.id))
                    .center()
                    .px(6.0)
                    .radius(pt(pill.height) / 2.0)
                    .fill(look.panel)
                    .border(1.0, edge)
                    .child(text(route.route.clone()).font(FINE).color(ink).truncate()),
            )
        });
        names.collect()
    }

    /// What can be chosen on the map, at its place.
    fn part(&self, key: String, rect: Rect, focus: Focus, name: String) -> El {
        let look = self.look;
        let under = matches!(&focus, Focus::Node(id) | Focus::Stack(id) if self.goes_to(id));
        // A machine drawn on its own can be picked for a link to several.
        let pick = match &focus {
            Focus::Node(id) if id != CLIENT => Some(id.clone()),
            _ => None,
        };
        let picked = pick
            .as_ref()
            .is_some_and(|id| self.app.machines.map.picked.contains(id));
        let name = if picked {
            format!("{name}, selected")
        } else {
            name
        };
        let (by_space, by_press) = (pick.clone(), pick);
        let chosen = self.chosen(&focus);
        let edge = look.link;
        let (over, held, pressed) = (focus.clone(), focus.clone(), focus);
        let frame = Rc::clone(self.frame);
        let one = at(rect, row())
            .key(key)
            .role("button")
            .label(name)
            .focusable(true)
            .press_on_return()
            .checked(chosen)
            .items_center()
            .fill(look.raised)
            .hover_border(look.muted)
            .on_hover_change(move |app: &mut App, on: bool, _: &mut Tx| {
                app.point_on_map(&over, on);
            })
            .on_focus_change(move |app: &mut App, on: bool, tx: &mut Tx| {
                app.point_on_map(&held, on);
                if on && tx.focus_visible() {
                    app.reveal_on_map(&frame, rect);
                }
            })
            .on_key(move |app: &mut App, event: &KeyEvent, tx: &mut Tx| {
                let plain = !(event.mods.ctrl || event.mods.alt || event.mods.cmd);
                match &by_space {
                    Some(id) if plain && event.key == Key::Text(" ".to_owned()) => {
                        if !tx.key_repeat() {
                            app.pick_on_map(id);
                        }
                        true
                    }
                    _ => false,
                }
            })
            .on_press(move |app: &mut App, tx: &mut Tx| {
                let mods = tx.mods();
                match &by_press {
                    Some(id) if mods.shift || mods.cmd || mods.ctrl => app.pick_on_map(id),
                    _ => app.choose_on_map(pressed.clone()),
                }
            });
        let one = one.children(picked.then(|| {
            el().key("map-picked")
                .absolute(-7.0, -7.0)
                .size(16.0, 16.0)
                .radius(8.0)
                .center()
                .fill(edge)
                .child(icon(&icons::CHECK, 11.0).color(look.panel))
        }));
        if chosen || under || picked {
            one.border(2.0, edge)
        } else {
            one.border(1.0, look.line)
        }
    }

    fn node(&self, node: &Node, rect: Rect) -> El {
        let lit = match &self.pulled {
            // The others cannot be linked to.
            Some((source, _)) => *source == node.id || self.starts(source, &node.id).is_some(),
            None => self.node_lit(&node.id) && self.found(&node.id),
        };
        let key = format!("map-node:{}", node.id);
        let focus = Focus::Node(node.id.clone());
        let one = match &node.kind {
            Kind::Client => self.client(node, key, rect, focus),
            Kind::Target { .. } => self.target(node, key, rect, focus),
            Kind::Saved { phase, .. } if rect.height < COMPACT => {
                let state = phase_words(*phase);
                self.part(key, rect, focus, format!("{}, {state}", node.label))
                    .radius(6.0)
                    .px(8.0)
                    .gap(6.0)
                    .child(el().size(8.0, 8.0).radius(4.0).fill(dot(self.look, *phase)))
                    .child(short_name(self.look, &node.label))
            }
            Kind::Saved { phase, outgoing } => {
                self.saved(node, *phase, outgoing, (key, rect, focus))
            }
        };
        one.opacity(if lit { 1.0 } else { BACK })
    }

    /// The plus on the edge of a machine that can link: drawn to another machine, or pressed, it
    /// opens the dialog. It never links by itself.
    fn plus(&self, main: &Main, node: &Node) -> Option<El> {
        const SIZE: f64 = PLUS;
        let rect = self.layout.nodes.get(&node.id)?;
        if !matches!(node.kind, Kind::Saved { .. }) || rect.height < COMPACT {
            return None;
        }
        if !self.app.links_from(main, &node.id) {
            return None;
        }
        let look = self.look;
        let at_edge = plus(self.frame, &node.id)?;
        let place = Rect {
            x: at_edge.x - SIZE / 2.0,
            y: at_edge.y - SIZE / 2.0,
            width: SIZE,
            height: SIZE,
        };
        let id = node.id.clone();
        let (pulled, pressed) = (id.clone(), id);
        let [frame, seen] = [(); 2].map(|()| Rc::clone(self.frame));
        let lit = match &self.pulled {
            Some((source, _)) => *source == node.id,
            None => self.node_lit(&node.id) && self.found(&node.id),
        };
        Some(
            at(place, el())
                .key(format!("map-plus:{}", node.id))
                .role("button")
                .label(format!("Link {} to another machine", node.label))
                .help(format!("Link {} to another machine", node.label))
                .focusable(true)
                .press_on_return()
                .radius(pt(SIZE) / 2.0)
                .center()
                .fill(look.link)
                .opacity(if lit { 1.0 } else { BACK })
                .cursor(Cursor::Crosshair)
                .on_focus_change(move |app: &mut App, on: bool, tx: &mut Tx| {
                    if on && tx.focus_visible() {
                        app.reveal_on_map(&seen, place);
                    }
                })
                .on_press(move |app: &mut App| app.link_from_map(&pressed, None))
                .on_drag(
                    move |app: &mut App, drag: &mut Drag, _: &mut Tx| match drag.phase {
                        Hold::Down => app.grab_plus(&frame, &pulled),
                        Hold::Move => app.pull_plus(&frame, drag),
                        Hold::Up => app.drop_plus(&frame, drag),
                    },
                )
                .child(icon(&icons::PLUS, 12.0).color(look.panel)),
        )
    }

    /// The line from a plus to the pointer, and what letting go there does.
    fn pull(&self) -> Option<El> {
        let look = self.look;
        let (source, over) = self.pulled.as_ref()?;
        let to = self.app.machines.map.pull.as_ref()?.on_map(self.frame)?;
        let from = plus(self.frame, source)?;
        let ink = look.link;
        let d = format!(
            "M{} {}C{} {} {} {} {} {}",
            from.x,
            from.y,
            from.x + 48.0,
            from.y,
            to.x - 48.0,
            to.y,
            to.x,
            to.y
        );
        let line = el()
            .absolute(0.0, 0.0)
            .w(pt(self.layout.width))
            .h(pt(self.layout.height))
            .shape_with(move |_, _| {
                stroke(
                    Shape::new(),
                    &Stroke {
                        d: d.clone(),
                        width: 1.75,
                        ink,
                        dash: &[5.0, 4.0],
                    },
                )
            });
        let own = self.label(source);
        let words = match over {
            Over::Machine(target) | Over::Stack(target) => match self.starts(source, target) {
                Some(Action::Several(nodes)) => {
                    format!(
                        "Link {own} to {}…",
                        count(nodes.len(), "machine", "machines")
                    )
                }
                Some(Action::NeedCodes(nodes)) => {
                    format!("{} machines each need a pairing code", nodes.len())
                }
                Some(Action::One(Some((to, offer)))) => {
                    let verb = if offer.renews {
                        "Renew the link from"
                    } else {
                        "Link"
                    };
                    format!("{verb} {own} to {}…", self.label(&to))
                }
                Some(Action::One(None)) | None => "Cannot link to this".to_owned(),
            },
            Over::Nothing => "Drop on a machine to link".to_owned(),
        };
        // Beside the pointer, on the side with more room: it says who is linked to whom, and is
        // never cut off.
        let (x, y) = (pt(to.x), pt(to.y));
        let wide = pt(self.layout.width);
        let side = if y + 44.0 > pt(self.layout.height) {
            y - 38.0
        } else {
            y + 14.0
        };
        let place = if x > wide / 2.0 {
            row()
                .absolute(0.0, side)
                .w((x - 14.0).max(0.0))
                .child(el().grow(1.0))
        } else {
            row().absolute(x + 14.0, side).w((wide - x - 14.0).max(0.0))
        };
        let hint = row()
            .key("map-pull-hint")
            .role("status")
            .px(8.0)
            .py(4.0)
            .radius(6.0)
            .fill(look.raised)
            .border(1.0, look.line)
            .child(text(words).font(FINE).color(look.text).wrap());
        Some(
            el().key("map-pull")
                .absolute(0.0, 0.0)
                .child(line)
                .child(place.child(hint)),
        )
    }

    fn client(&self, node: &Node, key: String, rect: Rect, focus: Focus) -> El {
        self.part(key, rect, focus, node.label.clone())
            .radius(pt(rect.height) / 2.0)
            .px(14.0)
            .gap(8.0)
            .child(icon(&icons::APP_WINDOW, 16.0).color(self.look.muted))
            .child(name(self.look, &node.label, NAME))
    }

    fn saved(
        &self,
        node: &Node,
        phase: Phase,
        outgoing: &Known,
        (key, rect, focus): (String, Rect, Focus),
    ) -> El {
        let look = self.look;
        let out = self.graph.links.iter().filter(|one| one.from == node.id);
        let status = status_words(phase, outgoing, out.count());
        let mut said = vec![node.label.clone(), status.clone()];
        if phase != Phase::Connected {
            said.push("links unknown".to_owned());
        }
        let ways = self.graph.routes.iter().filter(|one| one.to == node.id);
        said.extend(ways.map(|one| format!("{}: {}", one.route, way_words(one.state))));
        let environment = node.id.strip_prefix("env:").unwrap_or(&node.id);
        let sign = { self.app.screen_of(environment) }.map_or(&icons::SERVER, |one| {
            machine_sign(one.server_config().machine())
        });
        let failed = phase == Phase::Connected && matches!(outgoing, Known::Failed(_));
        self.part(key, rect, focus, said.join(", "))
            .radius(8.0)
            .px(10.0)
            .gap(8.0)
            .child(
                el().size(24.0, 24.0)
                    .radius(6.0)
                    .center()
                    .fill(look.hover)
                    .child(icon(sign, 14.0).color(look.text))
                    .child(
                        el().absolute(17.0, 17.0)
                            .size(10.0, 10.0)
                            .radius(5.0)
                            .fill(dot(look, phase))
                            .border(2.0, look.raised),
                    ),
            )
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(
                        text(node.label.clone())
                            .font(NAME)
                            .color(look.text)
                            .wrap_anywhere()
                            .max_lines(2),
                    )
                    .child(
                        text(status)
                            .font(FINE)
                            .color(if failed { look.failed } else { look.muted })
                            .truncate(),
                    ),
            )
    }

    /// A machine known only through links to it.
    fn target(&self, node: &Node, key: String, rect: Rect, focus: Focus) -> El {
        let look = self.look;
        let into = self.edges_to(&node.id);
        // With one link its access is named. Of several, the one in focus says what it may do.
        let focused: Vec<&&Edge> = { into.iter() }
            .filter(|one| self.lit.is_some() && self.line_lit(&one.id))
            .collect();
        let shown = match (into.as_slice(), focused.as_slice()) {
            ([one], _) => Some(*one),
            (_, [one]) => Some(**one),
            _ => None,
        };
        let first = shown.or_else(|| into.iter().copied().min_by_key(|one| trouble(&one.health)));
        let mut said = vec![node.label.clone(), "known only through a link".to_owned()];
        said.extend(
            into.iter()
                .map(|one| format!("from {}: {}", self.label(&one.from), link_words(one))),
        );
        let compact = rect.height < COMPACT;
        let mut one = self
            .part(key, rect, focus.clone(), said.join(", "))
            .radius(if compact { 6.0 } else { 8.0 })
            .px(if compact { 6.0 } else { 10.0 })
            .gap(if compact { 5.0 } else { 8.0 });
        let Some(first) = first else {
            return one.child(name(look, &node.label, NAME));
        };
        if !self.chosen(&focus) && !self.goes_to(&node.id) && attention(&first.health) {
            let ink = tone(look, &first.health).alpha(0.7);
            let dash = health_dash(&first.health);
            one = if dash.is_empty() || matches!(first.health, Health::Failing(_)) {
                one.border(1.0, ink)
            } else {
                let radius = if compact { 6.0 } else { 8.0 };
                one.border(0.0, look.line).child(dashed_edge(
                    pt(rect.width),
                    pt(rect.height),
                    radius,
                    ink,
                    dash,
                ))
            };
        }
        let one = one.child(
            el().w(12.0)
                .center()
                .child(health_sign(look, &first.health)),
        );
        if compact {
            return one.child(short_name(look, &node.label));
        }
        let (words, ink) = match shown {
            None => (
                count(into.len(), "link in", "links in"),
                tone(look, &first.health),
            ),
            Some(shown) if attention(&shown.health) => (
                format!(
                    "{} · {}",
                    shown.link.access_words(),
                    health_words(&shown.health)
                ),
                tone(look, &shown.health),
            ),
            Some(shown) => (shown.link.access_words().to_owned(), look.muted),
        };
        one.child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(name(look, &node.label, NAME))
                .child(text(words).font(FINE).color(ink).truncate()),
        )
        .children(shown.map(|one| meter(&one.link.access, look.muted)))
    }

    /// What a link allows, on its line.
    fn badges(&self) -> Vec<El> {
        let look = self.look;
        let both = self.graph.two_way();
        let badges = self.graph.links.iter().filter_map(|edge| {
            let badge = self.layout.links.get(&edge.id)?.badge?;
            let focus = Focus::Edge(edge.id.clone());
            let chosen = self.chosen(&focus);
            // Without a clear place of its own it is there only while its link is in focus.
            if badge.on_demand && !chosen && self.focus != Some(&focus) {
                return None;
            }
            let back = both.get(edge.id.as_str()).map(|(_, back)| *back);
            let health = back
                .map(|back| &back.health)
                .into_iter()
                .chain([&edge.health])
                .min_by_key(|one| trouble(one))?;
            let lit = self.line_lit(&edge.id);
            let ink = match () {
                () if chosen => look.link,
                () if !lit => look.muted.alpha(0.45),
                () => tone(look, health),
            };
            let (over, pressed) = (focus.clone(), focus);
            let pill = row()
                .key(format!("map-link:{}", edge.id))
                .role("button")
                .label(self.link_name(edge, back))
                .focusable(true)
                .press_on_return()
                .checked(chosen)
                .h_full()
                .max_w_full()
                .px(6.0)
                .gap(6.0)
                .items_center()
                .radius(pt(badge.rect.height) / 2.0)
                .fill(look.raised)
                .border(1.0, if chosen { look.link } else { look.line })
                .on_hover_change(move |app: &mut App, on: bool, _: &mut Tx| {
                    app.point_on_map(&over, on);
                })
                .on_press(move |app: &mut App| app.choose_on_map(pressed.clone()))
                .children(back.map(|_| icon(&icons::ARROWS_DOWN_UP, 12.0).color(ink)))
                .child(meter(&edge.link.access, ink))
                .child(
                    text(edge.link.access_words())
                        .font(FINE)
                        .color(ink)
                        .truncate(),
                );
            // It hangs off its own lane and grows away from the lanes beside it.
            let place = at(badge.rect, row()).key(format!("map-link-place:{}", edge.id));
            Some(if badge.right {
                place.child(pill)
            } else {
                place.child(el().grow(1.0)).child(pill)
            })
        });
        badges.collect()
    }

    fn link_name(&self, edge: &Edge, back: Option<&Edge>) -> String {
        let (from, to) = (self.label(&edge.from), self.label(&edge.to));
        match back {
            None => format!("Link from {from} to {to}: {}", link_words(edge)),
            Some(back) => format!(
                "Two-way link between {from} and {to}, {}. {from} to {to}: {}. {to} to {from}: {}",
                edge.link.access_words(),
                health_words(&edge.health),
                health_words(&back.health)
            ),
        }
    }

    fn stack(&self, stack: &Stack, shape: &StackShape) -> El {
        let look = self.look;
        let all = stack.members.len();
        let range = range(stack);
        let fold = match stack.kind {
            StackKind::Folded(why) => Some(fold_words(why)),
            StackKind::Targets(_) => None,
        };
        let focus = Focus::Stack(stack.id.clone());
        let said = match &stack.kind {
            StackKind::Folded(why) => {
                let why = fold_words(*why);
                format!("{why}: {all} environments with no links, {range}")
            }
            StackKind::Targets(sources) => {
                let from: Vec<&str> = sources.iter().map(|one| self.label(&one.id)).collect();
                format!(
                    "{range}, {all} machines linked from {}. {} of {all} reachable",
                    from.join(", "),
                    stack.reachable
                )
            }
        };
        let face = shape.face;
        let band = if stack.partial() { PARTIAL } else { 0.0 };
        let (title, under) = if let Some(why) = fold {
            let pill = row()
                .px(6.0)
                .radius(8.0)
                .fill(look.hover)
                .child(text(all.to_string()).font(FINE).color(look.muted));
            (
                row().gap(6.0).child(name(look, why, NAME)).child(pill),
                row().child(text(range).font(FINE).color(look.muted).truncate()),
            )
        } else {
            let only = match &stack.kind {
                StackKind::Targets(sources) if sources.len() == 1 => sources.first(),
                _ => None,
            };
            (
                row().child(name(look, &range, NAME)),
                row()
                    .gap(6.0)
                    .items_center()
                    .children(only.map(|one| meter(&one.access, look.muted)))
                    .child(
                        text(count(all, "machine", "machines"))
                            .font(FINE)
                            .color(look.muted),
                    ),
            )
        };
        // The machine that is chosen is inside: its card shows that.
        let holds = matches!(&self.app.machines.map.chosen, Some(Focus::Node(id))
            if stack.members.contains(id) && !self.layout.nodes.contains_key(id));
        let mut card = self
            .part(format!("map-stack:{}", stack.id), face, focus.clone(), said)
            .radius(8.0)
            .clip_rounded(8.0);
        if holds {
            card = card.border(2.0, look.link);
        } else if stack.partial() && !self.chosen(&focus) {
            card = card.border(1.0, look.waiting.alpha(0.6));
        }
        let part_of = (stack.reachable * 100) / all.max(1);
        #[allow(clippy::cast_precision_loss)]
        let part_of = part_of as f32 / 100.0;
        let answering = stack.partial().then(|| {
            let words = match stack.reachable {
                0 => "None reachable".to_owned(),
                some => format!("{some} reachable"),
            };
            row()
                .h(PARTIAL)
                .w_full()
                .px(10.0)
                .gap(6.0)
                .items_center()
                .fill(look.waiting.alpha(0.16))
                .child(icon(&icons::WARNING, 12.0).color(look.waiting))
                .child(text(words).font(FINE).color(look.text))
                .child(
                    row()
                        .grow(1.0)
                        .h(4.0)
                        .radius(2.0)
                        .fill(look.waiting.alpha(0.25))
                        .child(el().h_full().w_frac(part_of).radius(2.0).fill(look.waiting)),
                )
        });
        let card = card.child(
            col()
                .w_full()
                .h_full()
                .child(
                    col()
                        .grow(1.0)
                        .min_h(0.0)
                        .justify_center()
                        .pl(10.0)
                        .pr(32.0)
                        .child(title)
                        .child(under),
                )
                .children(answering),
        );
        let sheet = |lift: f64| {
            let rect = Rect {
                x: face.x + lift,
                y: face.y - lift,
                ..face
            };
            at(rect, el())
                .radius(8.0)
                .fill(look.raised)
                .border(1.0, look.line)
        };
        let hidden = all - stack.shown().len();
        let toggle = match () {
            () if stack.open => "Collapse these machines".to_owned(),
            () if hidden > 0 => {
                format!("Show the first {} machines on the map", stack.shown().len())
            }
            () => "Show each machine on the map".to_owned(),
        };
        let id = stack.id.clone();
        let [frame, seen, more_seen] = [(); 3].map(|()| Rc::clone(self.frame));
        let sign = if stack.open {
            &icons::CHEVRONS_IN
        } else {
            &icons::CHEVRONS_OUT
        };
        let toggle = IconButton::new(sign, toggle)
            .size(Square::Micro)
            .icon_size(14.0)
            .build(look.paint())
            .key(format!("map-stack-toggle:{}", stack.id))
            .expanded(stack.open)
            .press_on_return()
            .absolute(
                pt(face.x + face.width) - 27.0,
                pt(face.y) + (pt(face.height) - band) / 2.0 - 10.0,
            )
            .on_press(move |app: &mut App| app.toggle_stack(&id, &frame))
            .on_focus_change(move |app: &mut App, on: bool, tx: &mut Tx| {
                if on && tx.focus_visible() {
                    app.reveal_on_map(&seen, face);
                }
            });
        let more = shape.more.map(|rect| {
            let words = format!("and {hidden} more");
            let wide = rune::text::measure(&words, &[], FINE, None).0;
            // In a box as small as a machine's the number is what counts.
            let words = if wide + 2.0 * 8.0 + 2.0 <= pt(rect.width) {
                words
            } else {
                format!("+{hidden}")
            };
            at(rect, row())
                .key(format!("map-stack-more:{}", stack.id))
                .role("button")
                .label(format!("and {hidden} more"))
                .checked(self.chosen(&focus))
                .focusable(true)
                .press_on_return()
                .px(8.0)
                .items_center()
                .radius(6.0)
                .border(1.0, look.line)
                .hover_border(look.muted)
                .on_press(move |app: &mut App| app.show_in_details(Some(focus.clone())))
                .on_focus_change(move |app: &mut App, on: bool, tx: &mut Tx| {
                    if on && tx.focus_visible() {
                        app.reveal_on_map(&more_seen, rect);
                    }
                })
                .child(text(words).font(FINE).color(look.muted).truncate())
        });
        el().key(format!("map-stack-parts:{}", stack.id))
            .absolute(0.0, 0.0)
            .w(pt(self.layout.width))
            .h(pt(self.layout.height))
            .opacity(
                if self.stack_lit(stack) && stack.members.iter().any(|one| self.found(one)) {
                    1.0
                } else {
                    BACK
                },
            )
            .children((!stack.open).then(|| sheet(8.0)))
            .children((!stack.open).then(|| sheet(4.0)))
            .children(shape.tray.map(|rect| {
                at(rect, el())
                    .radius(values::CARD)
                    .fill(look.text.alpha(0.03))
                    .border(1.0, look.line)
            }))
            .child(card)
            .child(toggle)
            .children(more)
    }

    fn columns(&self) -> Vec<El> {
        let titles = self.layout.columns.iter().map(|(column, x)| {
            let words = match column {
                Column::Client => "This app",
                Column::Machines => "Environments",
                Column::Targets => "Linked machines",
            };
            text(words)
                .font(FINE)
                .color(self.look.muted)
                .absolute(pt(*x), 0.0)
        });
        titles.collect()
    }
}

fn name(look: &Look, words: &str, font: TextStyle) -> El {
    text(words.to_owned())
        .font(font)
        .color(look.text)
        .truncate()
}

/// A name in a small box. Names in a row often differ in their ends alone, so the middle is cut, and
/// the pointer shows the whole.
fn short_name(look: &Look, words: &str) -> El {
    text(words.to_owned())
        .font(FINE)
        .color(look.text)
        .min_w(0.0)
        .truncate_middle()
        .help_when_truncated(words.to_owned())
}

fn range(stack: &Stack) -> String {
    if stack.first == stack.last {
        stack.first.clone()
    } else {
        format!("{} … {}", stack.first, stack.last)
    }
}

fn link_words(edge: &Edge) -> String {
    format!(
        "{}, {}",
        edge.link.access_words(),
        health_words(&edge.health)
    )
}

fn fold_words(why: Fold) -> &'static str {
    match why {
        Fold::Offline => "Offline",
        Fold::Off => "Switched off",
    }
}

fn phase_words(phase: Phase) -> &'static str {
    match phase {
        Phase::Connected => "Connected",
        Phase::Connecting => "Connecting…",
        Phase::Reconnecting => "Reconnecting…",
        Phase::Unapproved => "Waiting for approval",
        Phase::Offline => "Offline",
        Phase::Off => "Off",
    }
}

fn status_words(phase: Phase, outgoing: &Known, links: usize) -> String {
    let words = match outgoing {
        _ if phase != Phase::Connected => phase_words(phase),
        Known::Loading => "Loading links…",
        Known::Failed(_) => "Links could not be loaded",
        Known::Off => "Linked environments is off",
        Known::Unknown => "Links not readable from here",
        Known::Loaded if links == 0 => "No links out",
        Known::Loaded => return count(links, "link out", "links out"),
    };
    words.to_owned()
}

/// Where the lines of the links run, to tell which one the pointer is on.
struct Lines {
    links: Vec<(String, Vec<[f32; 2]>)>,
    cards: Vec<Rect>,
    /// Where the names on the links are, by link.
    badges: HashMap<String, Rect>,
}

impl Lines {
    fn new(layout: &Layout) -> Self {
        let links = layout.links.iter().map(|(id, line)| {
            let parts = Path::from_svg(&line.d).subpaths.into_iter();
            (id.clone(), parts.flat_map(|one| one.points).collect())
        });
        let stacks = layout
            .stacks
            .values()
            .map(|one| one.tray.unwrap_or(one.face));
        Self {
            links: links.collect(),
            badges: { layout.links.iter() }
                .filter_map(|(id, line)| Some((id.clone(), line.badge?.rect)))
                .collect(),
            cards: layout.nodes.values().copied().chain(stacks).collect(),
        }
    }

    /// The nearest link the pointer is on, unless it is on a card that lies over it. On the name of
    /// the link that is pointed at it stays that one: the name is mostly beside its line.
    fn at(&self, x: f32, y: f32, pointed: Option<&Focus>) -> Option<&str> {
        let on = |card: &Rect| {
            (pt(card.x)..pt(card.x + card.width)).contains(&x)
                && (pt(card.y)..pt(card.y + card.height)).contains(&y)
        };
        if let Some(Focus::Edge(id)) = pointed
            && self.badges.get(id).is_some_and(on)
        {
            return self.badges.get_key_value(id).map(|(id, _)| id.as_str());
        }
        if self.cards.iter().any(on) {
            return None;
        }
        let far = |points: &[[f32; 2]]| {
            { points.windows(2) }
                .map(|two| {
                    let [[a, b], [c, d]] = [two[0], two[1]];
                    let (w, h) = (c - a, d - b);
                    let long = (w * w + h * h).max(f32::EPSILON);
                    let along = (((x - a) * w + (y - b) * h) / long).clamp(0.0, 1.0);
                    (x - a - along * w).hypot(y - b - along * h)
                })
                .fold(f32::INFINITY, f32::min)
        };
        { self.links.iter() }
            .map(|(id, points)| (far(points), id))
            .filter(|(far, _)| *far <= REACH)
            .min_by(|one, other| one.0.total_cmp(&other.0))
            .map(|(_, id)| id.as_str())
    }
}

/// The map with its legend over it and the details under it. `column` is how wide it can be.
pub(crate) fn map(look: &Look, app: &App, main: &Main, column: f32) -> El {
    let graph = app.machines_graph(main);
    let state = &app.machines.map;
    let stacks = stacks(&graph, &state.open);
    let width = f64::from(column) - 2.0;
    let frame = Rc::new(app.map_frame(&graph, &stacks, width));
    let (layout, view) = (&frame.layout, frame.view);
    let matches = search(&graph, &state.find.text);
    let there = |focus: &Focus| match focus {
        Focus::Node(id) => graph.node(id).is_some(),
        Focus::Edge(id) => { graph.links.iter() }.any(|one| one.id == *id),
        Focus::Stack(id) => stacks.iter().any(|one| one.id == *id),
    };
    let chosen = state.chosen.as_ref().filter(|one| there(one));
    // While a plus is drawn to a machine, only where it can go matters.
    let pull = state.pull.as_ref().filter(|one| one.at.is_some());
    let focus = state.pointed.as_ref().filter(|one| there(one)).or(chosen);
    let focus = focus.filter(|_| pull.is_none());
    let drawn = Drawn {
        look,
        app,
        graph: &graph,
        stacks: &stacks,
        layout,
        frame: &frame,
        matches: matches.as_ref().map(|all| all.iter().cloned().collect()),
        focus,
        lit: focus.map(|one| around(&graph, &stacks, one)),
        pulled: pull.map(|one| {
            (
                one.source.as_str(),
                over(&graph, &stacks, &state.picked, &frame, one),
            )
        }),
    };
    let lines = Rc::new(Lines::new(layout));
    let ground = Rc::clone(&lines);
    let scene = el()
        .key("map-scene")
        .absolute(pt(view.x), pt(view.y))
        .w(pt(layout.width))
        .h(pt(layout.height))
        .origin(0.0, 0.0)
        .scale(pt(view.scale))
        .child(drawn.lines())
        .children(drawn.columns())
        .children(drawn.way_names())
        .children(drawn.badges())
        .children(
            stacks
                .iter()
                .filter_map(|one| Some(drawn.stack(one, layout.stacks.get(&one.id)?))),
        )
        .children(
            graph
                .nodes
                .iter()
                .filter_map(|one| Some(drawn.node(one, *layout.nodes.get(&one.id)?))),
        )
        .children(graph.nodes.iter().filter_map(|one| drawn.plus(main, one)))
        .children(drawn.pull());
    // From the place of the map to the map.
    let on_map = move |x: f32, y: f32| {
        let scale = pt(view.scale);
        ((x - pt(view.x)) / scale, (y - pt(view.y)) / scale)
    };
    let boxed = state.boxed.as_ref().and_then(|one| one.rect).map(|rect| {
        at(rect, el())
            .key("map-box")
            .fill(look.link.alpha(0.12))
            .border(1.0, look.link)
    });
    let [dragged, pinched, keyed] = [(); 3].map(|()| Rc::clone(&frame));
    let canvas = el()
        .key("map-canvas")
        .role("group")
        .label("Map of your machines")
        .directional_focus()
        .w_full()
        .h(pt(frame.height))
        .clip_rounded(0.0)
        .cursor(if state.dragged() {
            Cursor::Grabbing
        } else {
            Cursor::Grab
        })
        .on_hover_change(|app: &mut App, on: bool, _: &mut Tx| {
            if !on {
                app.point_at_line(None);
            }
        })
        .on_pointer_move_local(move |app: &mut App, at: PointerEvent, _: &mut Tx| {
            let (x, y) = on_map(at.x, at.y);
            let link = lines.at(x, y, app.machines.map.pointed.as_ref());
            app.point_at_line(link);
        })
        .on_background_press(move |app: &mut App, tx: &mut Tx| {
            // With Shift the ground begins a box.
            if tx.mods().shift {
                return;
            }
            let link = tx.press_point().and_then(|at| {
                let (x, y) = on_map(at.x, at.y);
                ground.at(x, y, app.machines.map.pointed.as_ref())
            });
            let link = link.map(str::to_owned);
            app.press_line(link.as_deref());
        })
        .on_drag(
            move |app: &mut App, drag: &mut Drag, _: &mut Tx| match drag.phase {
                Hold::Down if drag.press_mods().shift => app.grab_box(&dragged),
                Hold::Move if drag.press_mods().shift => app.pull_box(&dragged, drag),
                Hold::Up if drag.press_mods().shift => app.drop_box(&dragged, drag),
                Hold::Down => app.grab_map(&dragged),
                Hold::Move => app.drag_map(&dragged, [drag.dx, drag.dy]),
                Hold::Up => app.let_go_of_map(&dragged, drag.cancelled()),
            },
        )
        // A pinch, or the wheel with Control or Command. The wheel alone is the page's.
        .on_magnify(move |app: &mut App, event: MagnifyEvent, _: &mut Tx| {
            let at = Place {
                x: f64::from(event.x),
                y: f64::from(event.y),
            };
            app.zoom_map(&pinched, f64::from(1.0 + event.delta), Some(at));
            true
        })
        .on_key(move |app: &mut App, event: &KeyEvent, _: &mut Tx| keys(app, event, &keyed))
        .child(scene)
        .children(boxed);
    // One for each machine that can be asked: it is asked when it can be, and the others are not.
    let asks = app.link_hosts(main).into_iter().map(|id| {
        el().key(format!("map-asks:{id}"))
            .on_mount(move |app: &mut App, _: &mut Tx| app.ask_map_links(&id))
    });
    let asks = el().key("map-asks").absolute(0.0, 0.0).children(asks);
    let card = col()
        .key("machines-map")
        .radius(values::CARD)
        .border(1.0, look.line)
        .clip_rounded(values::CARD)
        // Place and size change together: gliding, what is under the pointer would not stay there,
        // and what is under the map would lie over it while it grows.
        .instant_changes()
        .on_unmount(|app: &mut App, _: &mut Tx| app.leave_map());
    look.card_face(card)
        .child(asks)
        .child(tools(
            look,
            app,
            &graph,
            &frame,
            matches.as_ref().map(Vec::len),
        ))
        .children(state.help.then(|| how_to(look, app)))
        .children(need_codes(look, app, &graph))
        .child(canvas)
        .child(under(look, &graph, &frame))
        .child(
            col()
                .key("map-details")
                .role("group")
                .label("Details")
                .min_h(64.0)
                .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
                .child(details(&drawn, main, chosen)),
        )
}

/// The keys of the map, while something on it has the keyboard.
fn keys(app: &mut App, event: &KeyEvent, frame: &Frame) -> bool {
    if event.mods.ctrl || event.mods.alt || event.mods.cmd {
        return false;
    }
    match &event.key {
        Key::Text(typed) if typed == "+" || typed == "=" => app.zoom_map(frame, LARGER, None),
        Key::Text(typed) if typed == "-" => app.zoom_map(frame, SMALLER, None),
        Key::Text(typed) if typed == "0" => app.fit_map(),
        Key::Escape if app.machines.map.chosen.is_some() => app.show_in_details(None),
        _ => return false,
    }
    true
}

/// Escape clears a field, and only from an empty one goes on to the page.
fn cleared(field: &mut TextEdit, event: &KeyEvent) -> bool {
    let clears = event.key == Key::Escape && !field.text.is_empty();
    if clears {
        *field = TextEdit::new("");
    }
    clears
}

/// Over the map: finding a machine, and how many have that name.
fn tools(look: &Look, app: &App, graph: &Graph, frame: &Rc<Frame>, found: Option<usize>) -> El {
    let to = Rc::clone(frame);
    let field = TextInput::new(&app.machines.map.find)
        .label("Find a machine on the map")
        .placeholder("Find a machine")
        .width(None)
        .height(28.0)
        .text_style(TINY)
        .leading_icon(&icons::SEARCH)
        .leading_icon_size(12.0)
        .on_edit(|app: &mut App| &mut app.machines.map.find)
        .on_submit(move |app: &mut App, _: &mut Tx| app.go_to_found(&to))
        .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
            cleared(&mut app.machines.map.find, event)
        })
        .build(&look.kit)
        .key("map-find");
    let found = found.map(|count| match count {
        0 => "No machine by that name".to_owned(),
        1 => "1 match".to_owned(),
        more => format!("{more} matches"),
    });
    row()
        .key("map-tools")
        .px(12.0)
        .py(6.0)
        .gap(12.0)
        .items_center()
        .flex_wrap()
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .child(el().key("map-find-place").w(192.0).child(field))
        .children(found.map(|words| {
            text(words)
                .key("map-found")
                .role("status")
                .font(FINE)
                .color(look.muted)
        }))
        .child(el().key("map-tools-gap").grow(1.0))
        .children(picked(look, app, graph))
        .children((!app.link_sources().is_empty()).then(|| {
            let several = small("Link several…").help(SEVERAL).build(look.paint());
            several
                .on_press(|app: &mut App| app.link_several_on_map())
                .key("map-link-several")
                .press_on_return()
        }))
        .child(
            tool(look, "map-help", &icons::HELP, "How to use the map", false)
                .expanded(app.machines.map.help)
                .on_press(|app: &mut App| app.machines.map.help = !app.machines.map.help),
        )
}

const SEVERAL: &str = "Shift-click or Shift-drag to select several";

/// How many machines are picked for a link to several.
fn picked(look: &Look, app: &App, graph: &Graph) -> Option<El> {
    let picked = &app.machines.map.picked;
    let count = graph
        .nodes
        .iter()
        .filter(|one| picked.contains(&one.id))
        .count();
    (count > 0).then(|| {
        row()
            .key("map-picked-count")
            .gap(4.0)
            .items_center()
            .child(
                text(format!("{count} selected"))
                    .role("status")
                    .font(FINE)
                    .color(look.text),
            )
            .child(button(look, "map-pick-none", "Clear", |app, _| {
                app.machines.map.picked.clear();
            }))
    })
}

/// The help for the map.
fn how_to(look: &Look, app: &App) -> El {
    let mut lines = vec!["Select a machine to manage it."];
    if !app.link_sources().is_empty() {
        lines.push("Drag a plus onto a machine to link them.");
        lines.push(SEVERAL);
    }
    lines.push("A link reaches one machine and stops there.");
    col()
        .key("map-how-to")
        .role("group")
        .label("How to use the map")
        .px(12.0)
        .py(8.0)
        .gap(4.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
        .children(
            lines
                .into_iter()
                .map(|words| note(look, format!("• {words}"))),
        )
}

/// Several machines were meant and this app has a session on none of them: each needs a code, and
/// is linked by itself.
fn need_codes(look: &Look, app: &App, graph: &Graph) -> Option<El> {
    let (source, machines) = app.machines.map.need_codes.as_ref()?;
    graph.node(source)?;
    let nodes: Vec<&Node> = machines.iter().filter_map(|id| graph.node(id)).collect();
    let words = match nodes.len() {
        0 => return None,
        1 => "1 machine needs a pairing code".to_owned(),
        some => format!("{some} machines each need a pairing code"),
    };
    let one = |node: &Node| {
        let (from, to) = (source.clone(), node.id.clone());
        let key = format!("map-with-code:{}", node.id);
        button(
            look,
            &key,
            &format!("Link {}…", node.label),
            move |app, _| {
                app.machines.map.need_codes = None;
                app.link_on_map(&from, Some(&to));
            },
        )
    };
    Some(
        col()
            .key("map-need-codes")
            .role("status")
            .px(12.0)
            .py(8.0)
            .gap(8.0)
            .border_sides([0.0, 0.0, 1.0, 0.0], look.line)
            .child(
                row()
                    .gap(8.0)
                    .items_center()
                    .child(note(look, words).grow(1.0))
                    .child(
                        tool(
                            look,
                            "map-need-codes-close",
                            &icons::CLOSE,
                            "Dismiss",
                            false,
                        )
                        .on_press(|app: &mut App| app.machines.map.need_codes = None),
                    ),
            )
            .child(
                row()
                    .key("map-with-codes")
                    .gap(6.0)
                    .flex_wrap()
                    .children(nodes.into_iter().map(one)),
            ),
    )
}

/// A small button that shows a sign.
fn tool(look: &Look, key: &str, sign: &'static Icon, words: &str, off: bool) -> El {
    IconButton::new(sign, words)
        .size(Square::Xs)
        .icon_size(14.0)
        .help(words)
        .unavailable(off)
        .build(look.paint())
        .key(key.to_owned())
        .press_on_return()
}

/// Under the map: what its lines mean, and its size.
fn under(look: &Look, graph: &Graph, frame: &Rc<Frame>) -> El {
    let (out, larger) = (Rc::clone(frame), Rc::clone(frame));
    let words = "Fit the map to view";
    let whole = tool(look, "map-fit", &icons::MAXIMIZE, words, !frame.moved);
    let whole = if frame.moved {
        whole.on_press(|app: &mut App| app.fit_map())
    } else {
        whole
    };
    row()
        .key("map-under")
        .px(12.0)
        .py(4.0)
        .gap(12.0)
        .items_center()
        .child(legend(look, graph).grow(1.0).min_w(0.0))
        .child(
            row()
                .gap(2.0)
                .child(
                    tool(look, "map-smaller", &icons::MINUS, "Zoom out", false)
                        .on_press(move |app: &mut App| app.zoom_map(&out, SMALLER, None)),
                )
                .child(
                    tool(look, "map-larger", &icons::PLUS, "Zoom in", false)
                        .on_press(move |app: &mut App| app.zoom_map(&larger, LARGER, None)),
                )
                .child(whole),
        )
}

/// How the two families of lines are read: ways by their state, links by their weight.
fn legend(look: &Look, graph: &Graph) -> El {
    let sample = |words: &str, line: El| {
        row()
            .gap(6.0)
            .items_center()
            .child(line)
            .child(text(words.to_owned()).font(FINE).color(look.muted))
    };
    let way = |words: &str, state: RouteState| {
        let (ink, width, dash) = way_line(look, state);
        let line = el().w(18.0).h(4.0).shape_with(move |_, _| {
            let d = "M0 2H18".to_owned();
            stroke(
                Shape::new(),
                &Stroke {
                    d,
                    width: width + 0.25,
                    ink,
                    dash,
                },
            )
        });
        sample(words, line)
    };
    let ink = look.text.alpha(0.7);
    let link = el()
        .w(22.0)
        .h(6.0)
        .shape_with(move |_, _| Shape::new().fill_svg("M0 3L22 0.5V5.5Z", ink));
    let both = el().w(22.0).h(8.0).shape_with(move |_, _| {
        Shape::new()
            .line([5.0, 4.0], [17.0, 4.0], 1.75, LineCap::Butt, ink)
            .fill_svg("M0 4L6 0.5V7.5ZM22 4L16 0.5V7.5Z", ink)
    });
    row()
        .key("map-legend")
        .role("group")
        .label("How to read the lines")
        .gap(12.0)
        .items_center()
        .flex_wrap()
        .child(way("In use", RouteState::InUse))
        .child(way("Standby", RouteState::Standby))
        .child(way("Offline", RouteState::Down))
        .children((!graph.links.is_empty()).then(|| sample("Link", link)))
        .children((!graph.two_way().is_empty()).then(|| sample("Two-way", both)))
}

fn section() -> El {
    col().px(16.0).py(12.0).gap(10.0)
}

fn head(look: &Look, title: &str, detail: Option<String>) -> El {
    row()
        .grow(1.0)
        .min_w(0.0)
        .gap(8.0)
        .items_center()
        .flex_wrap()
        .child(
            text(title.to_owned())
                .role("heading")
                .font(SMALL_MEDIUM)
                .color(look.text)
                .wrap_anywhere(),
        )
        .children(detail.map(|words| text(words).font(TINY).color(look.muted).wrap()))
}

fn note(look: &Look, words: impl Into<String>) -> El {
    text(words.into()).font(TINY).color(look.muted).wrap()
}

fn small(words: &str) -> Button {
    Button::new(words)
        .variant(Variant::Secondary)
        .size(Size::Compact)
}

fn button(look: &Look, key: &str, words: &str, press: impl Fn(&mut App, &mut Tx) + 'static) -> El {
    small(words)
        .build(look.paint())
        .on_press(press)
        .key(key.to_owned())
        .press_on_return()
}

/// What is known of the chosen one, and what can be done with it.
fn details(drawn: &Drawn, main: &Main, chosen: Option<&Focus>) -> El {
    let (look, graph) = (drawn.look, drawn.graph);
    match chosen {
        None => summary(look, graph),
        Some(Focus::Node(id)) => match graph.node(id) {
            Some(node) => node_details(drawn, main, node),
            None => summary(look, graph),
        },
        Some(Focus::Stack(id)) => match drawn.stacks.iter().find(|one| one.id == *id) {
            Some(stack) => stack_details(drawn, stack),
            None => summary(look, graph),
        },
        Some(Focus::Edge(id)) => {
            let both = graph.two_way();
            if let Some((one, back)) = both.get(id.as_str()) {
                return section()
                    .child(note(look, "Two links, one each way."))
                    .child(link_details(drawn, main, one))
                    .child(link_details(drawn, main, back));
            }
            match graph.links.iter().find(|one| one.id == *id) {
                Some(edge) => section().child(link_details(drawn, main, edge)),
                None => summary(look, graph),
            }
        }
    }
}

fn summary(look: &Look, graph: &Graph) -> El {
    let all = graph.summary();
    let bad = graph
        .links
        .iter()
        .filter(|one| attention(&one.health))
        .count();
    let machines = count(all.machines, "machine", "machines");
    let title = match all.links {
        None => machines,
        Some(0) => format!("{machines}, no links"),
        Some(some) => format!("{machines}, {}", count(some, "link", "links")),
    };
    let detail = match () {
        () if all.loading => Some("Loading links…".to_owned()),
        () if bad > 0 => Some(count(bad, "needs attention", "need attention")),
        () => None,
    };
    section().child(row().child(head(look, &title, detail)))
}

/// A row of the details that leads on: what it is about, more of it, and its state at the end.
fn leads(look: &Look, key: String, to: Focus, named: String, parts: Vec<El>) -> El {
    row()
        .key(key)
        .role("button")
        .label(named)
        .focusable(true)
        .press_on_return()
        .min_h(28.0)
        .px(6.0)
        .gap(12.0)
        .items_center()
        .radius(6.0)
        .hover_fill(look.hover)
        .on_press(move |app: &mut App| app.show_in_details(Some(to.clone())))
        .children(parts)
}

/// A cell of such a row. All of them share the room that is left.
fn cell(words: &str, font: TextStyle, ink: Color) -> El {
    el().grow(1.0)
        .flex_basis(0.0)
        .min_w(0.0)
        .child(text(words.to_owned()).font(font).color(ink).truncate())
}

fn state_cell(look: &Look, health: &Health, words: String) -> El {
    // As wide in every row, so that the cells before it stand under each other.
    row()
        .min_w(150.0)
        .gap(6.0)
        .items_center()
        .child(health_sign(look, health))
        .child(text(words).font(TINY).color(tone(look, health)))
}

fn when(at: &str) -> String {
    millis(at).map_or_else(|| at.to_owned(), date_time_local)
}

/// Links of one machine, one row each, under what they have in common.
fn links(
    drawn: &Drawn,
    title: Option<String>,
    key: &str,
    edges: &[&Edge],
    other: fn(&Edge) -> &str,
    more: Option<El>,
) -> El {
    let look = drawn.look;
    let rows = edges.iter().map(|edge| {
        let label = drawn.label(other(edge));
        let state = if attention(&edge.health) {
            health_words(&edge.health)
        } else {
            format!("Expires {}", when(&edge.link.expires_at))
        };
        let address = edge.link.urls.first().map_or("", String::as_str);
        leads(
            look,
            format!("{key}:{}", edge.id),
            Focus::Edge(edge.id.clone()),
            format!("{label}, {}, {state}", edge.link.access_words()),
            vec![
                meter(&edge.link.access, look.text),
                cell(label, TINY_MEDIUM, look.text),
                cell(edge.link.access_words(), TINY, look.muted),
                cell(address, TINY, look.muted),
                state_cell(look, &edge.health, state),
            ],
        )
    });
    col()
        .key(key.to_owned())
        .gap(4.0)
        .child(
            row()
                .gap(12.0)
                .items_center()
                .children(title.map(|words| text(words).font(TINY_MEDIUM).color(look.text)))
                .children(more),
        )
        .children((!edges.is_empty()).then(|| scrolled(&format!("{key}-rows"), rows.collect())))
}

/// Rows of which only some are in sight at once.
fn scrolled(key: &str, rows: Vec<El>) -> El {
    col()
        .key(key.to_owned())
        .max_h(252.0)
        .scroll(ScrollSpec::default())
        .children(rows)
}

fn node_details(drawn: &Drawn, main: &Main, node: &Node) -> El {
    let (look, app, graph) = (drawn.look, drawn.app, drawn.graph);
    let into = drawn.edges_to(&node.id);
    match &node.kind {
        Kind::Client => {
            let phases = graph.nodes.iter().filter_map(|one| match one.kind {
                Kind::Saved { phase, .. } => Some(phase),
                _ => None,
            });
            let phases: Vec<Phase> = phases.collect();
            let on = phases
                .iter()
                .filter(|one| **one == Phase::Connected)
                .count();
            let detail = format!("{on} of {} connected", phases.len());
            section()
                .child(row().child(head(look, &node.label, Some(detail))))
                .child(note(
                    look,
                    "Each line from here is a saved route to an environment.",
                ))
        }
        Kind::Target { address } => {
            let host = address.clone();
            let add = button(look, "map-add", "Add environment", move |app, _| {
                app.add_environment(host.as_deref());
            });
            let detail = "Known only through a link".to_owned();
            section()
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(head(look, &node.label, Some(detail)))
                        .child(add),
                )
                .children(into.into_iter().map(|one| link_details(drawn, main, one)))
                .child(note(look, "Not connected, so its links are not shown."))
        }
        Kind::Saved { phase, outgoing } => {
            let out: Vec<&Edge> = { graph.links.iter() }
                .filter(|one| one.from == node.id)
                .collect();
            let label = &node.label;
            let said = match outgoing {
                _ if *phase != Phase::Connected => {
                    Some("Not connected, so its links are not shown.".to_owned())
                }
                Known::Off => Some(format!(
                    "To link from {label}, turn on Linked environments in its Labs settings."
                )),
                Known::Unknown => Some(format!("This app may not read the links {label} holds.")),
                Known::Failed(why) => {
                    Some(format!("Could not load the links {label} holds: {why}"))
                }
                Known::Loading => Some("Loading linked environments…".to_owned()),
                Known::Loaded => None,
            };
            let known = *phase == Phase::Connected && *outgoing == Known::Loaded;
            let add = app.links_from(main, &node.id).then(|| {
                let id = node.id.clone();
                button(look, "map-link-add", "Link", move |app, _| {
                    app.link_from_map(&id, None);
                })
                .label(format!("Link {} to another machine", node.label))
            });
            let out_title = match out.len() {
                0 => "Links to no one".to_owned(),
                some => format!("Links to {}", count(some, "machine", "machines")),
            };
            let in_title = match into.len() {
                0 => "No known machine links here".to_owned(),
                some => format!("Linked from {}", count(some, "machine", "machines")),
            };
            col()
                .children(crate::environments_page::entry_of(
                    look, app, main, &node.id,
                ))
                .child(
                    section()
                        .border_sides([1.0, 0.0, 0.0, 0.0], look.line)
                        .children(said.map(|words| note(look, words)))
                        .children((known || add.is_some()).then(|| {
                            let title = known.then_some(out_title);
                            links(drawn, title, "map-links-out", &out, |one| &one.to, add)
                        }))
                        .child(links(
                            drawn,
                            Some(in_title),
                            "map-links-in",
                            &into,
                            |one| &one.from,
                            None,
                        )),
                )
        }
    }
}

fn stack_details(drawn: &Drawn, stack: &Stack) -> El {
    let look = drawn.look;
    let all = stack.members.len();
    let detail = match &stack.kind {
        StackKind::Folded(_) => {
            format!("{} · No links", count(all, "environment", "environments"))
        }
        StackKind::Targets(sources) => {
            let from: Vec<&str> = sources.iter().map(|one| drawn.label(&one.id)).collect();
            let mut parts = vec![count(all, "machine", "machines"), from.join(", ")];
            if let [only] = sources.as_slice() {
                parts.push(access_words(&only.access).to_owned());
            }
            parts.push(match stack.reachable {
                0 => "None reachable".to_owned(),
                some => format!("{some} reachable"),
            });
            parts.join(" · ")
        }
    };
    let id = stack.id.clone();
    let frame = Rc::clone(drawn.frame);
    let words = if stack.open {
        "Collapse"
    } else {
        "Show on map"
    };
    let toggle = button(look, "map-stack-show", words, move |app, _| {
        app.toggle_stack(&id, &frame)
    });
    let mut into: HashMap<&str, Vec<&Edge>> = HashMap::new();
    for edge in &drawn.graph.links {
        into.entry(edge.to.as_str()).or_default().push(edge);
    }
    let long = all > LONG;
    let typed = &drawn.app.machines.map.members;
    let narrowed = search(drawn.graph, &typed.text).filter(|_| long);
    let of = narrowed.as_ref().map(|found| {
        let shown = stack.members.iter().filter(|one| found.contains(one));
        format!("{} of {all}", shown.count())
    });
    let filter = long.then(|| {
        row()
            .key("map-members-filter")
            .gap(12.0)
            .items_center()
            .child(
                el().w(224.0).child(
                    TextInput::new(typed)
                        .label("Filter these machines by name")
                        .placeholder("Filter by name")
                        .width(None)
                        .height(28.0)
                        .text_style(TINY)
                        .on_edit(|app: &mut App| &mut app.machines.map.members)
                        .on_key_preview(|app: &mut App, event: &KeyEvent, _: &mut Tx| {
                            cleared(&mut app.machines.map.members, event)
                        })
                        .build(&look.kit)
                        .key("map-members-find"),
                ),
            )
            .children(of.map(|words| note(look, words).role("status")))
    });
    let shown = { stack.members.iter() }
        .filter(|one| narrowed.as_ref().is_none_or(|found| found.contains(one)));
    let rows = shown.filter_map(|id| {
        let node = drawn.graph.node(id)?;
        let edges = into.get(id.as_str()).map_or(&[][..], Vec::as_slice);
        let (said, address) = match (&node.kind, edges) {
            (Kind::Saved { phase, .. }, _) => (phase_words(*phase).to_owned(), ""),
            (Kind::Target { address }, edges) => (
                match edges {
                    [one] => one.link.access_words().to_owned(),
                    _ => count(edges.len(), "link in", "links in"),
                },
                address.as_deref().unwrap_or_default(),
            ),
            (Kind::Client, _) => return None,
        };
        let worst = edges.iter().min_by_key(|one| trouble(&one.health));
        let state = worst.map(|one| health_words(&one.health));
        let named = [Some(node.label.clone()), Some(said.clone()), state.clone()];
        let named: Vec<String> = named.into_iter().flatten().collect();
        let mut parts = vec![
            cell(&node.label, TINY_MEDIUM, look.text),
            cell(&said, TINY, look.muted),
            cell(address, TINY, look.muted),
        ];
        parts.extend(
            worst
                .zip(state)
                .map(|(one, words)| state_cell(look, &one.health, words)),
        );
        Some(leads(
            look,
            format!("map-member:{id}"),
            Focus::Node(id.clone()),
            named.join(", "),
            parts,
        ))
    });
    section()
        .child(
            row()
                .gap(8.0)
                .items_center()
                .child(head(look, &range(stack), Some(detail)))
                .child(toggle),
        )
        .children(filter)
        .child(scrolled("map-members", rows.collect()))
}

/// One link in full.
fn link_details(drawn: &Drawn, main: &Main, edge: &Edge) -> El {
    let look = drawn.look;
    let (from, to) = (drawn.label(&edge.from), drawn.label(&edge.to));
    let back = drawn.graph.link_back_offered(edge) && drawn.app.links_from(main, &edge.to);
    let back = back.then(|| {
        let (source, target) = (edge.to.clone(), edge.from.clone());
        let key = format!("map-link-back:{}", edge.id);
        button(look, &key, "Link back…", move |app, _| {
            app.link_on_map(&source, Some(&target));
        })
        .label(format!("Link {to} back to {from}…"))
    });
    let forget = drawn.app.links_from(main, &edge.from).then(|| {
        let source = edge.from.strip_prefix("env:").unwrap_or(&edge.from);
        let busy = drawn.app.screen_of(source).is_some_and(|one| {
            { &one.handoff.link.forgetting }.contains(&edge.link.environment_id)
        });
        let asked = edge.clone();
        Button::new(if busy { "Forgetting…" } else { "Forget" })
            .variant(Variant::DestructiveOutline)
            .size(Size::Compact)
            .disabled(busy)
            .build(look.paint())
            .on_press(move |app: &mut App, _: &mut Tx| app.ask_forget_on_map(&asked))
            .key(format!("map-link-forget:{}", edge.id))
            .press_on_return()
            .label(format!("Forget the link from {from} to {to}"))
    });
    let link: &Link = &edge.link;
    let end = |side: &str, id: &str| {
        let to = Focus::Node(id.to_owned());
        let name = text(drawn.label(id).to_owned())
            .font(SMALL_MEDIUM)
            .color(look.text)
            .wrap_anywhere();
        // Its details are these: there is nothing to lead to.
        if drawn.chosen(&to) {
            return el().px(4.0).child(name);
        }
        el().key(format!("map-{side}:{}", edge.id))
            .role("button")
            .label(format!("Show {} on the map", drawn.label(id)))
            .focusable(true)
            .press_on_return()
            .px(4.0)
            .radius(4.0)
            .hover_fill(look.hover)
            .on_press(move |app: &mut App| app.show_in_details(Some(to.clone())))
            .child(name)
    };
    let fact = |title: &str, value: El| {
        row()
            .gap(16.0)
            .child(
                el().w(72.0)
                    .child(text(title.to_owned()).font(TINY).color(look.muted)),
            )
            .child(col().grow(1.0).min_w(0.0).child(value))
    };
    let words = |words: String, ink: Color| text(words).font(TINY).color(ink).wrap();
    let access = linking::ACCESS[level(&link.access)];
    let ink = if attention(&edge.health) {
        tone(look, &edge.health)
    } else {
        look.text
    };
    col()
        .key(format!("map-link-details:{}", edge.id))
        .gap(6.0)
        .child(
            row()
                .gap(4.0)
                .items_center()
                .flex_wrap()
                .child(end("link-from", &edge.from))
                .child(icon(&icons::ARROW_RIGHT, 14.0).color(look.muted))
                .child(end("link-to", &edge.to))
                .child(el().grow(1.0))
                .children(back)
                .children(forget),
        )
        .child(fact(
            "Access",
            col()
                .gap(2.0)
                .child(
                    row()
                        .gap(8.0)
                        .items_center()
                        .child(meter(&link.access, look.text))
                        .child(text(access.1).font(TINY_MEDIUM).color(look.text)),
                )
                .child(note(look, access.2)),
        ))
        .child(fact(
            "Status",
            row()
                .gap(6.0)
                .items_center()
                .child(health_sign(look, &edge.health))
                .child(words(edge.health.words(), ink).grow(1.0).min_w(0.0)),
        ))
        .child(fact("Expires", words(when(&link.expires_at), look.text)))
        .child(fact(
            "Addresses",
            text(link.urls.join("\n"))
                .font(TINY)
                .color(look.text)
                .wrap_anywhere(),
        ))
}
