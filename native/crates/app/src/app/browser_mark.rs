//! Marking a live page, as the web app's annotation does in its desktop window: a press selects an
//! element, Shift adds more, a second press takes one away, and boxes and lines stand with them;
//! with a comment they go into the message as one chip and one picture. The page is the server's,
//! so the selecting and the outlines are its script's and everything else is here. Where the page
//! is not the person's to press, or the server cannot pick, only boxes and lines are marked. What
//! the page says is cut text.

use std::collections::HashMap;

use rune::{Key, KeyEvent, TextEdit, Tx};
use serde_json::{Value, json};
use talia_native_client::Action;
use talia_native_client::browser::{self, Act, Button, Control, Input, Said, Seen};
use talia_native_client::browser_draw::{self, Annotation, Mark, picked};
use talia_native_client::time::Millis;

use crate::app::Main;
use crate::app::browser::Live;
use crate::app::comment_help::Field;
use crate::app::notices::Notice;

/// How long a server has to answer.
const ANSWER: Millis = 5_000;
/// A dragged box smaller than this is a slip of the hand, in pixels of the page.
const SMALLEST: f64 = 3.0;
/// How wide a drawn line is, and the edge of a marked box, in pixels of the page (upstream's).
pub const STROKE: f64 = 4.0;
pub const EDGE: f64 = 2.0;

/// How long the panel's buttons take no press after it came: it may come under the pointer between
/// the two presses of a double click.
const GUARDED: Millis = 400;
/// Why only boxes and lines can be marked.
const NOT_YOURS: &str = "Take control of the page to select elements";
const NO_ANSWER: &str = "The page did not answer, so no element can be selected";
const TOO_OLD: &str = "This machine's server cannot pick elements. Update talia there.";

/// What the pointer does on the page, upstream's four.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum MarkTool {
    #[default]
    Select,
    Region,
    Draw,
    Erase,
}

/// A box or a line that is marked, in pixels of the page's view, where it stays as the page
/// scrolls.
#[derive(Clone, Debug, Default)]
pub struct Marks {
    /// Left, top, width, height.
    pub regions: Vec<picked::Place>,
    pub strokes: Vec<Vec<(f64, f64)>>,
}

/// The box round a line, with the room upstream gives it.
fn bounds(points: &[(f64, f64)]) -> picked::Place {
    let pad = STROKE + 3.0;
    let edge = |start: f64, pick: fn(f64, f64) -> f64, of: fn(&(f64, f64)) -> f64| {
        points.iter().map(of).fold(start, pick)
    };
    let left = edge(f64::INFINITY, f64::min, |at| at.0) - pad;
    let top = edge(f64::INFINITY, f64::min, |at| at.1) - pad;
    let right = edge(f64::NEG_INFINITY, f64::max, |at| at.0) + pad;
    let bottom = edge(f64::NEG_INFINITY, f64::max, |at| at.1) + pad;
    (left, top, right - left, bottom - top)
}

fn holds((left, top, width, height): picked::Place, (x, y): (f64, f64)) -> bool {
    x >= left && x <= left + width && y >= top && y <= top + height
}

/// The box from one corner to the other.
fn between(a: (f64, f64), b: (f64, f64)) -> picked::Place {
    (
        a.0.min(b.0),
        a.1.min(b.1),
        (a.0 - b.0).abs(),
        (a.1 - b.1).abs(),
    )
}

struct Submit {
    send: bool,
    attempt: u64,
    by: Millis,
}

/// The marking of a page that goes on.
struct Marking {
    /// Whether the server has begun picking elements for it.
    picks: bool,
    /// The comment was given the keyboard, which happens once.
    asked_to_type: bool,
    /// When the panel that is shown came.
    shown: Option<Millis>,
    /// Why it has not, where it has not.
    why: Option<&'static str>,
    /// Where the selected elements are, in pixels of the page's view.
    places: Vec<picked::Place>,
    /// The socket, by its number, over which it goes.
    socket: u64,
    thread: String,
    tab: String,
    url: String,
    selected: usize,
    submit: Option<Submit>,
    tool: MarkTool,
    marks: Marks,
    /// Where a press that drags a box or a line began, and the points since.
    drag: Vec<(f64, f64)>,
    pressing: bool,
}

impl Marking {
    fn has_marks(&self) -> bool {
        self.selected > 0 || !self.marks.regions.is_empty() || !self.marks.strokes.is_empty()
    }
}

#[derive(Default)]
pub struct State {
    /// The socket that was asked to pick and has not answered, and when that is given up, where
    /// anything waits for it.
    asked: Option<(u64, Option<Millis>)>,
    on: Option<Marking>,
    /// The socket of a marked page that is not shown, kept with what the server holds for it.
    kept: Option<Live>,
    /// What was typed about the marked parts, by thread and tab: it outlives the picking.
    comments: HashMap<(String, String), TextEdit>,
    attempts: u64,
    /// Whether the button held on the page went down while picking.
    pressed: bool,
    /// The thread whose message is to go now that the chip is in it, and until when that holds.
    send: Option<(String, Millis)>,
    /// How tall the panel was last laid out.
    panel: f32,
}

impl State {
    /// What was typed goes with the machine that is paired again.
    pub(super) fn take_over(&mut self, old: &mut State) {
        self.comments = std::mem::take(&mut old.comments);
    }

    /// Whether something is marked that the connection to the server held.
    pub(super) fn marked_something(&self) -> bool {
        self.on.as_ref().is_some_and(Marking::has_marks)
    }
}

impl Main {
    fn marking(&self) -> Option<&Marking> {
        let live = self.page.live.as_ref()?;
        (self.browser_mark.on.as_ref()).filter(|on| on.socket == live.number())
    }

    /// Whether the page that is shown is being marked.
    #[must_use]
    pub fn picking_element(&self) -> bool {
        self.marking().is_some()
    }

    /// Whether elements can be selected in this marking.
    #[must_use]
    pub fn mark_selects(&self) -> bool {
        self.marking().is_some_and(|on| on.picks)
    }

    /// Why only boxes and lines can be marked.
    #[must_use]
    pub fn mark_why_not(&self) -> Option<&'static str> {
        self.marking().and_then(|on| on.why)
    }

    /// The box round all that is marked, in pixels of the page's view.
    #[must_use]
    pub fn mark_bounds(&self) -> Option<picked::Place> {
        let on = self.marking()?;
        let places = (on.places.iter().copied())
            .filter(|one| one.2 > 0.0 && one.3 > 0.0)
            .chain(on.marks.regions.iter().copied())
            .chain(on.marks.strokes.iter().map(|one| bounds(one)));
        places.reduce(|a, b| {
            let (left, top) = (a.0.min(b.0), a.1.min(b.1));
            let right = (a.0 + a.2).max(b.0 + b.2);
            let bottom = (a.1 + a.3).max(b.1 + b.3);
            (left, top, right - left, bottom - top)
        })
    }

    #[must_use]
    pub fn mark_panel_height(&self) -> f32 {
        self.browser_mark.panel
    }

    /// The panel was laid out. True the first time of a marking, when its comment takes the
    /// keyboard: as the first thing is chosen.
    pub fn mark_panel_laid(&mut self, height: f32, now: Millis) -> bool {
        self.browser_mark.panel = height;
        let Some(on) = self.marking_mut() else {
            return false;
        };
        on.shown.get_or_insert(now);
        !std::mem::replace(&mut on.asked_to_type, true)
    }

    /// Whether the panel has been there long enough for a press to be meant for it.
    #[must_use]
    pub fn mark_buttons_live(&self, now: Millis) -> bool {
        let shown = self.marking().and_then(|on| on.shown);
        shown.is_none_or(|at| now - at >= GUARDED)
    }

    /// With nothing marked the panel is gone, and the next one comes anew.
    fn mark_emptied(&mut self) {
        if self.marked() == 0
            && let Some(on) = self.marking_mut()
        {
            on.shown = None;
        }
    }

    /// How many elements are selected.
    #[must_use]
    pub fn marked_elements(&self) -> usize {
        self.marking().map_or(0, |on| on.selected)
    }

    /// How much is marked: elements, boxes and lines.
    #[must_use]
    pub fn marked(&self) -> usize {
        self.marking().map_or(0, |on| {
            on.selected + on.marks.regions.len() + on.marks.strokes.len()
        })
    }

    /// The tool in the hand, while the page is being marked.
    #[must_use]
    pub fn mark_tool(&self) -> Option<MarkTool> {
        self.marking().map(|on| on.tool)
    }

    /// The boxes and lines to show over the page, the one being dragged among them.
    #[must_use]
    pub fn mark_shapes(&self) -> Marks {
        let Some(on) = self.marking() else {
            return Marks::default();
        };
        let mut marks = on.marks.clone();
        match (on.tool, on.drag.first(), on.drag.last()) {
            (MarkTool::Region, Some(&from), Some(&to)) if on.pressing => {
                marks.regions.push(between(from, to));
            }
            (MarkTool::Draw, ..) if on.pressing => marks.strokes.push(on.drag.clone()),
            _ => {}
        }
        marks
    }

    fn marking_mut(&mut self) -> Option<&mut Marking> {
        self.marking()?;
        self.browser_mark.on.as_mut()
    }

    pub fn take_mark_tool(&mut self, tool: MarkTool) {
        let Some(on) = self.marking_mut() else {
            return;
        };
        if on.tool == tool || tool == MarkTool::Select && !on.picks {
            return;
        }
        on.tool = tool;
        on.drag.clear();
        on.pressing = false;
        // The page no longer hears the pointer move: what it outlined under it goes.
        if tool != MarkTool::Select && on.picks {
            self.send_browser(&json!({"type": "pick", "op": "calm"}));
        }
    }

    /// The pointer on the page while a tool other than "Select" is in the hand. True when the page
    /// is not to hear of it.
    pub(crate) fn mark_pointer(&mut self, act: Act, at: (f64, f64), button: Button) -> bool {
        let Some(on) = self.marking_mut() else {
            return false;
        };
        if on.tool == MarkTool::Select {
            return false;
        }
        match act {
            Act::Down if button == Button::Left => {
                if on.tool == MarkTool::Erase {
                    if on.picks {
                        self.send_browser(&json!({"type": "pick", "op": "erase",
                            "x": at.0, "y": at.1}));
                    } else {
                        erase_mark(&mut on.marks, at);
                        self.mark_emptied();
                    }
                } else {
                    on.drag = vec![at];
                    on.pressing = true;
                }
            }
            Act::Move if on.pressing => {
                if on.drag.last() != Some(&at) {
                    on.drag.push(at);
                }
            }
            Act::Up if on.pressing => {
                on.pressing = false;
                let mut drag = std::mem::take(&mut on.drag);
                drag.push(at);
                drag.dedup();
                if on.tool == MarkTool::Draw {
                    if drag.len() > 1 {
                        on.marks.strokes.push(drag);
                    }
                    return true;
                }
                let (x, y, width, height) = between(drag[0], at);
                if width >= SMALLEST && height >= SMALLEST {
                    if !on.picks {
                        on.marks.regions.push((x, y, width, height));
                        return true;
                    }
                    // The elements inside are selected; a box round none stays as a box.
                    self.send_browser(&json!({"type": "pick", "op": "rect",
                        "x": x, "y": y, "width": width, "height": height}));
                }
            }
            _ => {}
        }
        true
    }

    /// The page answered a dragged box.
    pub(super) fn element_boxed(&mut self, message: &Value) {
        let number = |name: &str| message["rect"][name].as_f64();
        let rect = (number("x"), number("y"), number("width"), number("height"));
        let ((Some(x), Some(y), Some(width), Some(height)), Some(0)) =
            (rect, message["found"].as_u64())
        else {
            return;
        };
        if let Some(on) = self.marking_mut() {
            on.marks.regions.push((x, y, width, height));
        }
    }

    /// The page answered the eraser: where it took no element, a box goes, or else a line.
    pub(super) fn element_erased(&mut self, message: &Value) {
        let at = message["x"].as_f64().zip(message["y"].as_f64());
        let (Some(at), Some(false)) = (at, message["element"].as_bool()) else {
            return;
        };
        if let Some(on) = self.marking_mut() {
            erase_mark(&mut on.marks, at);
        }
        self.mark_emptied();
    }

    /// Whether what is selected is on its way to the message.
    #[must_use]
    pub fn mark_going(&self) -> bool {
        self.marking().is_some_and(|on| on.submit.is_some())
    }

    /// The comment's field.
    #[must_use]
    pub fn mark_comment(&self, thread: &str, tab: &str) -> Option<&TextEdit> {
        let key = (thread.to_owned(), tab.to_owned());
        self.browser_mark.comments.get(&key)
    }

    pub fn mark_comment_mut(&mut self, thread: &str, tab: &str) -> Option<&mut TextEdit> {
        let key = (thread.to_owned(), tab.to_owned());
        self.browser_mark.comments.get_mut(&key)
    }

    /// The comment's field of the marking that goes on, once something is marked.
    pub(super) fn mark_field(&self) -> Option<&TextEdit> {
        let on = self.marking().filter(|_| self.marked() > 0)?;
        self.mark_comment(&on.thread, &on.tab)
    }

    pub(super) fn mark_field_mut(&mut self) -> Option<&mut TextEdit> {
        self.mark_field()?;
        let on = self.browser_mark.on.as_ref()?;
        let key = (on.thread.clone(), on.tab.clone());
        self.browser_mark.comments.get_mut(&key)
    }

    /// Which field that is, so that words which were spoken go to it and to no other: the thread,
    /// and the page with the socket it is marked over.
    pub(super) fn mark_field_at(&self) -> Option<(String, String)> {
        let on = self.marking().filter(|_| self.marked() > 0)?;
        Some((on.thread.clone(), format!("{}#{}", on.tab, on.socket)))
    }

    /// Whether the server was asked to pick on the page that is shown and has not answered.
    #[must_use]
    pub(crate) fn asked_to_pick(&self) -> bool {
        let live = self.page.live.as_ref();
        live.zip(self.browser_mark.asked)
            .is_some_and(|(live, (number, _))| live.number() == number)
    }

    /// Whether a pointer message goes out marked as sent while picking. The release of a button
    /// that went down so is marked too, whatever has become of the picking.
    pub(super) fn mark_sent(&mut self, act: Act) -> bool {
        let picking = self.mark_selects()
            || self.asked_to_pick()
            || (act != Act::Down && self.browser_mark.pressed);
        match act {
            Act::Down => self.browser_mark.pressed = picking,
            Act::Up => self.browser_mark.pressed = false,
            Act::Move => {}
        }
        picking
    }

    /// The button: marking starts, or ends.
    pub fn toggle_element_pick(&mut self, now: Millis) {
        if self.picking_element() || self.asked_to_pick() {
            self.end_element_pick();
            return;
        }
        let Some(live) = self.page.live.as_ref().filter(|live| live.connected) else {
            return;
        };
        let yours = live.control.as_ref().is_some_and(Control::yours);
        let number = live.number();
        self.end_marking_elsewhere();
        if !yours {
            self.mark_without_picking(NOT_YOURS);
            return;
        }
        // Elements are selected only once the server says so: an older one says nothing.
        self.browser_mark.asked = Some((number, Some(now + ANSWER)));
        self.tell_browser(&Input::Pick(true));
    }

    /// Starts marking the page that is shown, with nothing in it yet.
    fn begin_marking(&mut self, picks: bool, why: Option<&'static str>) {
        let (Some(socket), Some(thread), Some(tab)) = (
            self.page.live.as_ref().map(|live| live.number()),
            self.thread_id().map(str::to_owned),
            self.page.live.as_ref().map(|live| live.tab.clone()),
        ) else {
            return;
        };
        let url = self.browser_tab(&tab).map(|tab| tab.url.clone());
        let key = (thread.clone(), tab.clone());
        let comments = &mut self.browser_mark.comments;
        comments.entry(key).or_insert_with(|| TextEdit::new(""));
        self.style_begins();
        self.browser_mark.on = Some(Marking {
            picks,
            asked_to_type: false,
            shown: None,
            why,
            places: Vec::new(),
            socket,
            thread,
            tab,
            url: url.unwrap_or_default(),
            selected: 0,
            submit: None,
            tool: if picks {
                MarkTool::Select
            } else {
                MarkTool::Draw
            },
            marks: Marks::default(),
            drag: Vec::new(),
            pressing: false,
        });
    }

    /// Boxes and lines only; a marking that goes on stays as it is.
    fn mark_without_picking(&mut self, why: &'static str) {
        if self.marking().is_none() {
            self.begin_marking(false, Some(why));
        } else if let Some(on) = &mut self.browser_mark.on {
            on.why = Some(why);
        }
    }

    /// The page, the control of it or the connection went: the marking goes, and what was typed
    /// stays for the next one.
    pub(super) fn marking_lost(&mut self, why: &str) {
        self.browser_mark.pressed = false;
        if !self.picking_element() && !self.asked_to_pick() {
            return;
        }
        let had = self.marked() > 0;
        let spoken = self.field_is_held(Field::Mark);
        if spoken {
            self.cancel_dictation();
        }
        self.end_element_pick();
        if had {
            let lost = if spoken {
                " What you were saying was not added."
            } else {
                ""
            };
            self.notify(Notice::error(format!(
                "{why} What you marked is gone; your comment is kept.{lost}"
            )));
        }
    }

    /// The shown page is being left. With something marked on it its socket is kept, and with it
    /// all that the server holds of the marking, until the page is shown again. The web app
    /// drops it here; what a person typed is not to vanish.
    pub(super) fn keep_marking(&mut self) -> bool {
        let marked =
            self.marked() > 0 && (self.page.live.as_ref()).is_some_and(|live| live.connected);
        if !marked {
            return false;
        }
        if let Some(on) = &mut self.browser_mark.on {
            on.drag.clear();
            on.pressing = false;
        }
        self.browser_mark.pressed = false;
        self.browser_mark.kept = self.page.live.take();
        true
    }

    /// The socket that was kept for this tab's marking, which is shown again.
    pub(super) fn marking_back(&mut self, thread: &str, tab: &str) -> bool {
        let same = |live: &mut Live| live.thread == thread && live.tab == tab;
        let Some(mut live) = self.browser_mark.kept.take_if(same) else {
            return false;
        };
        // The room may be another one now.
        live.say_size_again();
        self.page.live = Some(live);
        if self.mark_selects() {
            self.send_browser(&json!({"type": "pick", "op": "look"}));
        }
        self.marked_page_moved();
        true
    }

    /// Lets the kept socket go.
    pub(super) fn drop_kept_marking(&mut self) {
        if let Some(live) = self.browser_mark.kept.take()
            && !(self.browser.records).keeps(&live.thread, &live.tab, live.number())
        {
            self.act(Action::Unwatch {
                number: live.number(),
            });
        }
    }

    /// What the socket of a marked page that is not shown says. Only what becomes of the marking
    /// is heard: the rest is nobody's while the page is not looked at. True for that socket.
    pub(super) fn kept_marking_seen(&mut self, number: u64, seen: &Seen) -> bool {
        if (self.browser_mark.kept.as_ref()).is_none_or(|live| live.number() != number) {
            return false;
        }
        // It stands in for the shown one while it is heard.
        let mut other = self.browser_mark.kept.take();
        std::mem::swap(&mut self.page.live, &mut other);
        match seen {
            Seen::Lost => self.marking_lost("The connection to the page was lost."),
            Seen::Over { .. } => self.marking_lost("The page is gone."),
            Seen::Said(value) => match browser::said(value) {
                Some(Said::Control(control)) => {
                    if let Some(live) = &mut self.page.live {
                        live.control = Some(control);
                    }
                    self.marking_needs_control();
                }
                Some(Said::Selection(message)) => self.element_selection(&message),
                Some(Said::Picked(message)) => self.element_picked(message.as_ref()),
                Some(Said::Boxed(message)) => self.element_boxed(&message),
                Some(Said::Erased(message)) => self.element_erased(&message),
                _ => {}
            },
            Seen::Open | Seen::Size(..) => {}
        }
        std::mem::swap(&mut self.page.live, &mut other);
        self.browser_mark.kept = other;
        if self.browser_mark.on.is_none() {
            self.drop_kept_marking();
        }
        true
    }

    /// Ends it on the page that is shown; the page goes back to how it was. Another pane's is
    /// not this one's to end.
    pub fn end_element_pick(&mut self) {
        let (marking, asked) = (self.picking_element(), self.asked_to_pick());
        if asked || self.mark_selects() {
            self.tell_browser(&Input::Pick(false));
        }
        if marking {
            self.browser_mark.on = None;
        }
        if asked {
            self.browser_mark.asked = None;
        }
    }

    /// One page is marked at a time: what is begun elsewhere is ended first.
    fn end_marking_elsewhere(&mut self) {
        let off = Input::Pick(false).message();
        if self.browser_mark.kept.is_some() && self.browser_mark.marked_something() {
            self.notify(Notice::error(
                "What you marked on the other page is gone; its comment is kept.",
            ));
        }
        let on = self.browser_mark.on.take().map(|on| on.socket);
        let asked = self.browser_mark.asked.take().map(|(socket, _)| socket);
        for number in on.into_iter().chain(asked) {
            self.act(Action::Tell {
                number,
                message: off.clone().into(),
            });
        }
        self.drop_kept_marking();
    }

    /// "Cancel": ends it and forgets what was typed about it.
    pub fn discard_marking(&mut self) {
        self.cancel_field_dictation(Field::Mark);
        if let Some(on) = self.marking() {
            let key = (on.thread.clone(), on.tab.clone());
            self.browser_mark.comments.remove(&key);
        }
        self.end_element_pick();
    }

    /// The server has begun picking; false for one that picks a single element only.
    pub(super) fn element_picking(&mut self, many: bool) {
        if !self.asked_to_pick() {
            // The server began one that is no longer wanted here: it would take no presses.
            if !self.mark_selects() {
                self.tell_browser(&Input::Pick(false));
            }
            return;
        }
        if !many {
            self.end_asking();
            self.too_old_to_pick();
            return;
        }
        self.browser_mark.asked = None;
        // The page was taken over while it was marked without picking: the marks stay.
        if self.marking().is_none() {
            self.begin_marking(true, None);
        } else if let Some(on) = &mut self.browser_mark.on {
            (on.picks, on.why, on.tool) = (true, None, MarkTool::Select);
        }
    }

    /// Takes back the asking: the server is not to go on with it.
    fn end_asking(&mut self) {
        self.tell_browser(&Input::Pick(false));
        self.browser_mark.asked = None;
    }

    fn too_old_to_pick(&mut self) {
        self.mark_without_picking(TOO_OLD);
        self.notify(Notice::error(TOO_OLD));
    }

    /// The server says what is selected now.
    pub(super) fn element_selection(&mut self, message: &Value) {
        let elements = message["elements"].as_array();
        let count = elements.map_or(0, Vec::len);
        let places = (elements.into_iter().flatten())
            .filter_map(|one| {
                let number = |name: &str| one["rect"][name].as_f64();
                Some((
                    number("x")?,
                    number("y")?,
                    number("width")?,
                    number("height")?,
                ))
            })
            .collect();
        if self.mark_selects()
            && let Some(on) = &mut self.browser_mark.on
        {
            on.selected = count;
            on.places = places;
            self.style_selection(message);
        }
        self.mark_emptied();
    }

    /// A page that went to another address may have lost what was selected: the server is asked.
    /// Without picking there is nothing to ask, and another page ends it.
    pub(super) fn marked_page_moved(&mut self) {
        let Some(on) = self.marking() else {
            return;
        };
        let picks = on.picks;
        let Some(url) = self.browser_tab(&on.tab).map(|tab| tab.url.clone()) else {
            return;
        };
        if url == on.url {
            return;
        }
        let elsewhere = url.split('#').next() != on.url.split('#').next();
        if !picks && elsewhere {
            self.marking_lost("The page went somewhere else.");
            return;
        }
        if let Some(on) = &mut self.browser_mark.on {
            on.url = url;
        }
        if picks {
            self.send_browser(&json!({"type": "pick", "op": "look"}));
        }
    }

    /// Who holds the page changed: only that one picks on it.
    pub(super) fn marking_needs_control(&mut self) {
        let yours = (self.page.live.as_ref())
            .and_then(|live| live.control.as_ref())
            .is_some_and(Control::yours);
        let selects = self.mark_selects();
        if !yours {
            if selects || self.asked_to_pick() {
                self.marking_lost("You no longer have control of the page.");
            }
        } else if self.marking().is_some_and(|on| on.why == Some(NOT_YOURS))
            && !self.asked_to_pick()
        {
            // Taken over while it is marked: elements can be selected now.
            let number = self.page.live.as_ref().map(|live| live.number());
            if let Some(on) = &mut self.browser_mark.on {
                on.why = None;
            }
            // Nothing on the screen waits for this: where no answer comes, nothing changes.
            self.browser_mark.asked = number.map(|number| (number, None));
            self.tell_browser(&Input::Pick(true));
        }
    }

    /// "Add to message" and "Send": the server is asked for all of the selection.
    pub fn submit_marking(&mut self, send: bool, now: Millis) {
        let ready = self.marked() > 0 && self.marking().is_some_and(|on| on.submit.is_none());
        if !ready || !self.takes_drawing() || !self.room_for_one() {
            return;
        }
        if !(self.page.live.as_ref()).is_some_and(|live| live.connected) {
            self.notify(Notice::error("The page is not connected. Try again."));
            return;
        }
        self.browser_mark.attempts += 1;
        let attempt = self.browser_mark.attempts;
        if let Some(on) = &mut self.browser_mark.on {
            on.submit = Some(Submit {
                send,
                attempt,
                by: now + ANSWER,
            });
        }
        if self.mark_selects() {
            self.send_browser(&json!({"type": "pick", "op": "submit", "try": attempt}));
        } else {
            // Boxes and lines are all here: there is nothing to ask the page.
            self.element_picked(Some(&json!({"try": attempt})));
        }
    }

    /// The server's answer to that, or none where picking cannot go on.
    pub(super) fn element_picked(&mut self, message: Option<&Value>) {
        if self.marking().is_none() && !self.asked_to_pick() {
            return;
        }
        let Some(message) = message else {
            if self.asked_to_pick() {
                // It could not begin: boxes and lines can still be marked.
                self.browser_mark.asked = None;
                self.mark_without_picking("Elements cannot be selected on this page");
                self.notify(Notice::error("Could not pick an element on this page"));
            } else if self.mark_selects() {
                self.marking_lost("The page went on.");
            }
            return;
        };
        let asked = self.marking().and_then(|on| on.submit.as_ref());
        if asked.is_none_or(|one| message["try"].as_u64() != Some(one.attempt)) {
            return;
        }
        let Some(on) = &mut self.browser_mark.on else {
            return;
        };
        let Some(submit) = on.submit.take() else {
            return;
        };
        let (thread, tab) = (on.thread.clone(), on.tab.clone());
        if !self.add_marking(&thread, &tab, message) {
            return;
        }
        self.browser_mark.comments.remove(&(thread.clone(), tab));
        self.end_element_pick();
        if submit.send {
            self.browser_mark.send = Some((thread, submit.by));
        }
    }

    /// The chip into the thread's field and the picture of what is marked with the others.
    fn add_marking(&mut self, thread: &str, tab: &str, message: &Value) -> bool {
        if !self.takes_drawing() || !self.room_for_one() {
            return false;
        }
        let sent = picked::submitted(message);
        let live = self.page.live.as_ref();
        let Some((width, height, rgba)) = live.and_then(|live| live.picture.to_rgba()) else {
            self.notify(Notice::error("Could not take a picture of the page"));
            return false;
        };
        let view = sent.view.map_or_else(
            || {
                let page = live.and_then(|live| live.page);
                page.map_or(f64::from(width), |page| page.0)
            },
            |view| view.0,
        );
        let marks = (self.marking())
            .map(|on| on.marks.clone())
            .unwrap_or_default();
        let mut rgba = rgba.clone();
        paint(
            &mut rgba,
            (width, height),
            &marks,
            f64::from(width) / view.max(1.0),
        );
        let mut places = sent.places.clone();
        places.extend(&marks.regions);
        places.extend(marks.strokes.iter().map(|one| bounds(one)));
        let picture = picked::crop(&places, view, (width, height))
            .map(|cut| (size_of(cut), cropped(&rgba, width, cut)));
        // Of the marking's thread, which need not be the one that is shown.
        let page = (self.browser.threads.get(thread)).and_then(|tabs| tabs.get(tab));
        let page = page.map(|page| (page.url.clone(), page.title.clone()));
        let first = sent.elements.first().map(|one| &one.1);
        let words = |name: &str| first.and_then(|one| one[name].as_str()).map(str::to_owned);
        let annotation = Annotation {
            id: self.new_id("annotation").replace(':', "-"),
            page_url: words("pageUrl")
                // The tab's address may be that of an opened file, with its token.
                .or_else(|| page.as_ref().map(|page| picked::page_url(&page.0)))
                .unwrap_or_default(),
            page_title: words("pageTitle")
                .or_else(|| page.map(|page| page.1))
                .filter(|title| !title.is_empty()),
            comment: (self.mark_comment(thread, tab))
                .map(|edit| edit.text.trim().to_owned())
                .unwrap_or_default(),
            regions: marks.regions.len(),
            strokes: marks.strokes.len(),
            elements: sent.elements,
            selected: sent.selected,
            changes: sent.changes,
        };
        self.add_annotation(thread, &annotation, picture)
    }

    /// The message of "Send", once the chip is in it.
    pub(crate) fn send_marked(&mut self, now: Millis, tx: &mut Tx) {
        let Some((thread, by)) = self.browser_mark.send.take() else {
            return;
        };
        if now <= by {
            self.send_from(&thread, tx);
        }
    }

    /// The same right after the server's answers were taken in.
    pub(crate) fn send_marked_now(&mut self, tx: &mut Tx) {
        if let Some((thread, _)) = self.browser_mark.send.take() {
            self.send_from(&thread, tx);
        }
    }

    /// When an asking that got no answer is given up. Only the pane that shows the page it was
    /// asked of says so: the others have no such socket.
    pub(super) fn pick_due(&self) -> Option<Millis> {
        let submit = self.marking().and_then(|on| on.submit.as_ref());
        let asked = self.browser_mark.asked.filter(|_| self.asked_to_pick());
        let submit = submit.map(|one| one.by);
        asked.and_then(|(_, at)| at).into_iter().chain(submit).min()
    }

    pub(super) fn give_up_pick(&mut self, now: Millis) {
        if self.pick_due().is_none_or(|at| at > now) {
            return;
        }
        let asked = self.browser_mark.asked.and_then(|(_, at)| at);
        if self.asked_to_pick() && asked.is_some_and(|at| at <= now) {
            self.end_asking();
            self.mark_without_picking(NO_ANSWER);
            self.notify(Notice::error(
                "The page did not answer: it may be busy. If it is not, talia on this \
                 machine's server cannot pick elements yet: update it there.",
            ));
        } else if let Some(on) = self.marking_mut() {
            on.submit = None;
            self.notify(Notice::error(
                "No answer came from the page. Nothing was added.",
            ));
        }
    }

    /// Escape ends picking and V, R, D and E take a tool, as upstream has them; the page does not
    /// hear those.
    pub(super) fn marking_key(&mut self, down: bool, event: &KeyEvent) -> bool {
        let picking = self.picking_element() || self.asked_to_pick();
        // Escape first drops what is being spoken, and only then the marking.
        if down && event.key == Key::Escape && self.field_is_held(Field::Mark) {
            self.cancel_dictation();
            return true;
        }
        if down && event.key == Key::Escape && picking {
            self.end_element_pick();
            return true;
        }
        let mods = event.mods;
        let plain = !(mods.cmd || mods.ctrl || mods.alt || mods.logo);
        let Key::Text(text) = &event.key else {
            return false;
        };
        let tool = match text.to_lowercase().as_str() {
            "v" => MarkTool::Select,
            "r" => MarkTool::Region,
            "d" => MarkTool::Draw,
            "e" => MarkTool::Erase,
            _ => return false,
        };
        if !plain || !self.picking_element() {
            return false;
        }
        if down {
            self.take_mark_tool(tool);
        }
        true
    }
}

/// The boxes and lines onto a picture that has `scale` pixels for one of the page.
fn paint(rgba: &mut [u8], size: (u32, u32), marks: &Marks, scale: f64) {
    #[expect(clippy::cast_possible_truncation, reason = "pixels of a picture")]
    let held = |(x, y): (f64, f64)| ((x * scale) as f32, (y * scale) as f32);
    let mut drawn: Vec<Mark> = (marks.regions.iter())
        .map(|&(x, y, w, h)| Mark::Region(held((x, y)), held((x + w, y + h))))
        .collect();
    drawn.extend(
        (marks.strokes.iter()).map(|one| Mark::Stroke(one.iter().map(|at| held(*at)).collect())),
    );
    #[expect(clippy::cast_possible_truncation, reason = "pixels of a picture")]
    let width = (STROKE * scale) as f32;
    browser_draw::paint(rgba, size, &drawn, width);
}

fn size_of(cut: [u32; 4]) -> (u32, u32) {
    (cut[2], cut[3])
}

/// The pixels of a part of a picture that is `width` pixels wide.
fn cropped(rgba: &[u8], width: u32, [x, y, wide, high]: [u32; 4]) -> Vec<u8> {
    let row = width as usize * 4;
    let (from, length) = (x as usize * 4, wide as usize * 4);
    (y..y + high)
        .filter_map(|line| {
            let start = line as usize * row + from;
            rgba.get(start..start + length)
        })
        .flatten()
        .copied()
        .collect()
}

/// Takes the box that holds a point, or else the line.
fn erase_mark(marks: &mut Marks, at: (f64, f64)) {
    if let Some(found) = marks.regions.iter().position(|one| holds(*one, at)) {
        marks.regions.remove(found);
    } else if let Some(found) = (marks.strokes.iter()).position(|one| holds(bounds(one), at)) {
        marks.strokes.remove(found);
    }
}
