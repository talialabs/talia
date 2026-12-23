//! Marking the elements of a live page, as the web app's annotation does in its desktop window: a
//! press selects one, Shift adds more, a second press takes one away; with a comment they go into
//! the message as one chip and one picture. The page is the server's, so the selecting and the
//! outlines are its script's and everything else is here. What the page says is cut text.

use std::collections::HashMap;

use rune::{Key, KeyEvent, TextEdit, Tx};
use serde_json::{Value, json};
use talia_native_client::Action;
use talia_native_client::browser::{Act, Button, Control, Input};
use talia_native_client::browser_draw::{self, Annotation, Mark, picked};
use talia_native_client::time::Millis;

use crate::app::Main;
use crate::app::notices::Notice;

/// How long a server has to answer.
const ANSWER: Millis = 5_000;
/// A dragged box smaller than this is a slip of the hand, in pixels of the page.
const SMALLEST: f64 = 3.0;
/// How wide a drawn line is, and the edge of a marked box, in pixels of the page (upstream's).
pub const STROKE: f64 = 4.0;
pub const EDGE: f64 = 2.0;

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

/// The picking that the server has begun.
struct Marking {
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

#[derive(Default)]
pub struct State {
    /// The socket that was asked to pick and has not answered, and when that is given up.
    asked: Option<(u64, Millis)>,
    on: Option<Marking>,
    /// What was typed about the marked parts, by thread and tab: it outlives the picking.
    comments: HashMap<(String, String), TextEdit>,
    attempts: u64,
    /// Whether the button held on the page went down while picking.
    pressed: bool,
    /// The thread whose message is to go now that the chip is in it, and until when that holds.
    send: Option<(String, Millis)>,
}

impl Main {
    fn marking(&self) -> Option<&Marking> {
        let live = self.page.live.as_ref()?;
        (self.browser_mark.on.as_ref()).filter(|on| on.socket == live.number())
    }

    /// Whether elements are being picked on the page that is shown.
    #[must_use]
    pub fn picking_element(&self) -> bool {
        self.marking().is_some()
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
        if on.tool == tool {
            return;
        }
        on.tool = tool;
        on.drag.clear();
        on.pressing = false;
        // The page no longer hears the pointer move: what it outlined under it goes.
        if tool != MarkTool::Select {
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
                    self.send_browser(&json!({"type": "pick", "op": "erase",
                        "x": at.0, "y": at.1}));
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
        let Some(on) = self.marking_mut() else {
            return;
        };
        let marks = &mut on.marks;
        if let Some(found) = marks.regions.iter().position(|one| holds(*one, at)) {
            marks.regions.remove(found);
        } else if let Some(found) = (marks.strokes.iter()).position(|one| holds(bounds(one), at)) {
            marks.strokes.remove(found);
        }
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
        let picking = self.picking_element()
            || self.asked_to_pick()
            || (act != Act::Down && self.browser_mark.pressed);
        match act {
            Act::Down => self.browser_mark.pressed = picking,
            Act::Up => self.browser_mark.pressed = false,
            Act::Move => {}
        }
        picking
    }

    /// The page's socket broke or is over: the picking on it is gone with it.
    pub(super) fn marking_lost(&mut self) {
        if self.picking_element() {
            self.browser_mark.on = None;
        }
        if self.asked_to_pick() {
            self.browser_mark.asked = None;
        }
        self.browser_mark.pressed = false;
    }

    /// The button: picking starts, or ends.
    pub fn toggle_element_pick(&mut self, now: Millis) {
        if self.picking_element() || self.asked_to_pick() {
            self.end_element_pick();
            return;
        }
        let Some(live) = self.page.live.as_ref().filter(|live| live.connected) else {
            return;
        };
        if !live.control.as_ref().is_some_and(Control::yours) {
            self.notify(Notice::error("Take control of the page to pick an element"));
            return;
        }
        let number = live.number();
        self.end_marking_elsewhere();
        // On only once the server says so: an older one says nothing.
        self.browser_mark.asked = Some((number, now + ANSWER));
        self.tell_browser(&Input::Pick(true));
    }

    /// Ends it on the page that is shown; the page goes back to how it was. Another pane's is
    /// not this one's to end.
    pub fn end_element_pick(&mut self) {
        let (marking, asked) = (self.picking_element(), self.asked_to_pick());
        if marking || asked {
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
        let on = self.browser_mark.on.take().map(|on| on.socket);
        let asked = self.browser_mark.asked.take().map(|(socket, _)| socket);
        for number in on.into_iter().chain(asked) {
            self.act(Action::Tell {
                number,
                message: off.clone().into(),
            });
        }
    }

    /// "Cancel": ends it and forgets what was typed about it.
    pub fn discard_marking(&mut self) {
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
            if !self.picking_element() {
                self.tell_browser(&Input::Pick(false));
            }
            return;
        }
        if !many {
            self.end_element_pick();
            self.too_old_to_pick();
            return;
        }
        let Some((socket, _)) = self.browser_mark.asked.take() else {
            return;
        };
        let (Some(thread), Some(tab)) = (
            self.thread_id().map(str::to_owned),
            self.page.live.as_ref().map(|live| live.tab.clone()),
        ) else {
            return;
        };
        let url = self.browser_tab(&tab).map(|tab| tab.url.clone());
        let key = (thread.clone(), tab.clone());
        let comments = &mut self.browser_mark.comments;
        comments.entry(key).or_insert_with(|| TextEdit::new(""));
        self.browser_mark.on = Some(Marking {
            socket,
            thread,
            tab,
            url: url.unwrap_or_default(),
            selected: 0,
            submit: None,
            tool: MarkTool::default(),
            marks: Marks::default(),
            drag: Vec::new(),
            pressing: false,
        });
    }

    fn too_old_to_pick(&mut self) {
        self.notify(Notice::error(
            "This machine's server cannot pick elements. Update talia there.",
        ));
    }

    /// The server says what is selected now.
    pub(super) fn element_selection(&mut self, message: &Value) {
        let count = message["elements"].as_array().map_or(0, Vec::len);
        if self.marking().is_some()
            && let Some(on) = &mut self.browser_mark.on
        {
            on.selected = count;
        }
    }

    /// A page that went to another address may have lost what was selected: the server is asked.
    pub(super) fn marked_page_moved(&mut self) {
        let Some(on) = self.marking() else {
            return;
        };
        let url = self.browser_tab(&on.tab).map(|tab| tab.url.clone());
        if url.as_ref().is_some_and(|url| *url != on.url) {
            if let Some(on) = &mut self.browser_mark.on {
                on.url = url.unwrap_or_default();
            }
            self.send_browser(&json!({"type": "pick", "op": "look"}));
        }
    }

    /// The page lost its place to another: only the one who holds it picks on it.
    pub(super) fn marking_needs_control(&mut self) {
        let yours = (self.page.live.as_ref())
            .and_then(|live| live.control.as_ref())
            .is_some_and(Control::yours);
        if !yours {
            self.end_element_pick();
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
        self.send_browser(&json!({"type": "pick", "op": "submit", "try": attempt}));
    }

    /// The server's answer to that, or none where picking cannot go on.
    pub(super) fn element_picked(&mut self, message: Option<&Value>) {
        if self.marking().is_none() && !self.asked_to_pick() {
            return;
        }
        let Some(message) = message else {
            self.browser_mark.on = None;
            self.browser_mark.asked = None;
            self.notify(Notice::error("Could not pick an element on this page"));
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
        let page = self.browser_tab(tab);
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
        asked.map(|(_, at)| at).into_iter().chain(submit).min()
    }

    pub(super) fn give_up_pick(&mut self, now: Millis) {
        if self.pick_due().is_none_or(|at| at > now) {
            return;
        }
        if self.asked_to_pick() {
            self.end_element_pick();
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
