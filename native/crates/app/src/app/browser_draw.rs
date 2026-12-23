//! Drawing on a page of the preview browser: the picture it is drawn on, what is drawn, and how
//! both go with the message. A drawing belongs to its tab, and stays with it until it is added to
//! the message or thrown away.

use std::collections::HashMap;

use rune::{Pixels, TextEdit, Tx};
use serde_json::Value;
use talia_native_client::browser::{Control, Input};
use talia_native_client::browser_draw::{self, Annotation, Mark, picked};
use talia_native_client::send::{LARGEST_PICTURE, Picture};
use talia_native_client::time::Millis;

use crate::app::Main;
use crate::app::notices::Notice;

/// How wide a line is on the screen, as the web app draws it.
pub const WIDTH: f32 = 4.0;
/// How long a server has to say that it has begun picking.
const PICK_ANSWER: Millis = 5_000;
/// A box smaller than this on both sides is a slip of the hand.
const SMALLEST: f32 = 4.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool {
    Draw,
    Region,
}

pub struct Sheet {
    pub url: String,
    pub title: Option<String>,
    /// The page as it was when it was taken, which is what is drawn on.
    pub picture: Pixels,
    pub size: (u32, u32),
    rgba: Vec<u8>,
    pub marks: Vec<Mark>,
    pub tool: Tool,
    pub comment: TextEdit,
    /// The room the picture is fitted into, as it was last laid out.
    pub room: (f32, f32),
    drawing: bool,
}

impl Sheet {
    /// How large a pixel of the picture is in the room, and where the picture's corner is.
    #[must_use]
    pub fn fit(&self, (width, height): (f32, f32)) -> (f32, f32, f32) {
        let (wide, high) = (self.size.0 as f32, self.size.1 as f32);
        let scale = (width / wide).min(height / high).max(0.000_1);
        (
            scale,
            (width - wide * scale) / 2.0,
            (height - high * scale) / 2.0,
        )
    }

    /// The point of the picture under a point of the room, held inside it.
    fn point(&self, x: f32, y: f32) -> (f32, f32) {
        let (scale, left, top) = self.fit(self.room);
        (
            ((x - left) / scale).clamp(0.0, self.size.0 as f32),
            ((y - top) / scale).clamp(0.0, self.size.1 as f32),
        )
    }

    /// Whether there is anything to say.
    #[must_use]
    pub fn filled(&self) -> bool {
        !self.marks.is_empty() || !self.comment.text.trim().is_empty()
    }
}

#[derive(Default)]
pub struct State {
    /// The drawings being made, by thread and tab.
    sheets: HashMap<(String, String), Sheet>,
    /// The socket, by its number, over which an element of the page is being picked.
    picking: Option<u64>,
    /// The socket that was asked to pick and has not answered, and when that is given up.
    asked: Option<(u64, Millis)>,
}

impl Main {
    fn drawing_of(&self, tab: &str) -> Option<(String, String)> {
        Some((self.thread_id()?.to_owned(), tab.to_owned()))
    }

    /// The drawing being made on a tab of the open thread.
    #[must_use]
    pub fn page_drawing(&self, tab: &str) -> Option<&Sheet> {
        self.browser_draw.sheets.get(&self.drawing_of(tab)?)
    }

    pub fn page_drawing_mut(&mut self, tab: &str) -> Option<&mut Sheet> {
        let key = self.drawing_of(tab)?;
        self.browser_draw.sheets.get_mut(&key)
    }

    /// The same by its thread, for a field: what is typed comes to no pane.
    pub(crate) fn drawing_in(&mut self, thread: &str, tab: &str) -> Option<&mut Sheet> {
        let key = (thread.to_owned(), tab.to_owned());
        self.browser_draw.sheets.get_mut(&key)
    }

    /// Whether a drawing could go with a message now: the field holds the thread's own words.
    #[must_use]
    pub fn takes_drawing(&self) -> bool {
        self.thread_id().is_some()
            && self.new_draft().is_none()
            && self.with_pane(self.talk_pane(), |main| {
                main.editing_queued().is_none() && main.asking.is_none()
            }) == Some(true)
    }

    /// Takes the page as it looks, to draw on it.
    pub fn start_page_drawing(&mut self, tab: &str) {
        let Some(key) = self.drawing_of(tab) else {
            return;
        };
        let live = self.page.live.as_ref().filter(|live| live.tab == tab);
        let Some((width, height, rgba)) = live.and_then(|live| live.picture.to_rgba()) else {
            return;
        };
        let Some(page) = self.browser_tab(tab) else {
            return;
        };
        let sheet = Sheet {
            url: picked::page_url(&page.url),
            title: Some(page.title.clone()).filter(|title| !title.is_empty()),
            picture: Pixels::from_rgba(width, height, rgba.clone()),
            size: (width, height),
            rgba,
            marks: Vec::new(),
            tool: Tool::Draw,
            comment: TextEdit::new(""),
            room: (width as f32, height as f32),
            drawing: false,
        };
        self.leave_browser_page();
        self.browser_draw.sheets.entry(key).or_insert(sheet);
    }

    pub fn discard_drawing(&mut self, tab: &str) {
        if let Some(key) = self.drawing_of(tab) {
            self.browser_draw.sheets.remove(&key);
        }
    }

    /// The pointer on the drawing, at a point of its room.
    pub fn draw_at(&mut self, tab: &str, (x, y): (f32, f32), phase: rune::Phase) {
        let Some(sheet) = self.page_drawing_mut(tab) else {
            return;
        };
        let at = sheet.point(x, y);
        match phase {
            rune::Phase::Down => {
                sheet.marks.push(match sheet.tool {
                    Tool::Draw => Mark::Stroke(vec![at]),
                    Tool::Region => Mark::Region(at, at),
                });
                sheet.drawing = true;
            }
            _ if !sheet.drawing => {}
            rune::Phase::Move | rune::Phase::Up => {
                match sheet.marks.last_mut() {
                    Some(Mark::Stroke(points)) => {
                        if points.last() != Some(&at) {
                            points.push(at);
                        }
                    }
                    Some(Mark::Region(_, corner)) => *corner = at,
                    None => {}
                }
                if phase == rune::Phase::Up {
                    sheet.drawing = false;
                    let small = SMALLEST / sheet.fit(sheet.room).0;
                    if let Some(&Mark::Region(a, b)) = sheet.marks.last()
                        && (a.0 - b.0).abs() < small
                        && (a.1 - b.1).abs() < small
                    {
                        sheet.marks.pop();
                    }
                }
            }
        }
    }

    pub fn undo_mark(&mut self, tab: &str) {
        if let Some(sheet) = self.page_drawing_mut(tab) {
            sheet.marks.pop();
            sheet.drawing = false;
        }
    }

    /// Puts the drawing into the message: its chip into the field, its picture with the others.
    /// False when it stays on the page, with a word why.
    pub fn add_drawing(&mut self, tab: &str) -> bool {
        if !self.takes_drawing() || !self.page_drawing(tab).is_some_and(Sheet::filled) {
            return false;
        }
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return false;
        };
        if !self.room_for_one() {
            return false;
        }
        let id = self.new_id("annotation").replace(':', "-");
        let Some(sheet) = self.page_drawing(tab) else {
            return false;
        };
        let width = WIDTH / sheet.fit(sheet.room).0;
        let mut rgba = sheet.rgba.clone();
        browser_draw::paint(&mut rgba, sheet.size, &sheet.marks, width);
        let strokes = { sheet.marks.iter() }
            .filter(|mark| matches!(mark, Mark::Stroke(_)))
            .count();
        let annotation = Annotation {
            id: id.clone(),
            page_url: sheet.url.clone(),
            page_title: sheet.title.clone(),
            comment: sheet.comment.text.clone(),
            regions: sheet.marks.len() - strokes,
            strokes,
            element: None,
        };
        let size = sheet.size;
        if !self.add_annotation(&thread, &annotation, size, &rgba) {
            return false;
        }
        self.discard_drawing(tab);
        true
    }

    /// The chip into the thread's field, the marked picture with the others.
    fn add_annotation(
        &mut self,
        thread: &str,
        annotation: &Annotation,
        size: (u32, u32),
        rgba: &[u8],
    ) -> bool {
        let name = browser_draw::picture_name(&annotation.id);
        let picture = png(size, rgba).and_then(|bytes| Picture::new(&name, bytes));
        let Some(picture) = picture else {
            let most = LARGEST_PICTURE / (1024 * 1024);
            self.notify(Notice::error(format!(
                "The picture of the page is over {most} MB. Make the panel smaller and try again."
            )));
            return false;
        };
        let record = browser_draw::record(annotation);
        let link = browser_draw::link(&record);
        self.in_message_of(thread, |main| {
            let words = main.draft_words();
            let words = words.trim_end();
            let words = if words.is_empty() {
                format!("{link} ")
            } else {
                format!("{words} {link} ")
            };
            main.set_draft_words(&words);
        });
        // Kept with the other records of what words link to: it goes with them and with the draft.
        self.keep_records(vec![record]);
        self.attach(picture);
        true
    }

    /// Whether an element is being picked on the page that is shown.
    #[must_use]
    pub fn picking_element(&self) -> bool {
        let live = self.page.live.as_ref();
        live.is_some_and(|live| Some(live.number()) == self.browser_draw.picking)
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
        // On only once the server says so: an older one says nothing.
        self.browser_draw.asked = Some((live.number(), now + PICK_ANSWER));
        self.tell_browser(&Input::Pick(true));
    }

    /// Whether the server was asked to pick on the page that is shown and has not answered.
    #[must_use]
    pub(crate) fn asked_to_pick(&self) -> bool {
        let live = self.page.live.as_ref();
        live.zip(self.browser_draw.asked)
            .is_some_and(|(live, (number, _))| live.number() == number)
    }

    pub fn end_element_pick(&mut self) {
        if self.picking_element() || self.asked_to_pick() {
            self.tell_browser(&Input::Pick(false));
        }
        self.browser_draw.picking = None;
        self.browser_draw.asked = None;
    }

    /// The server has begun picking.
    pub(super) fn element_picking(&mut self) {
        if self.asked_to_pick() {
            self.browser_draw.picking = self.browser_draw.asked.take().map(|(number, _)| number);
        }
    }

    /// When an asking that got no answer is given up. Only the pane that shows the page it was
    /// asked of says so: the others have no such socket.
    pub(super) fn pick_due(&self) -> Option<Millis> {
        let asked = self.browser_draw.asked.filter(|_| self.asked_to_pick());
        asked.map(|(_, at)| at)
    }

    pub(super) fn give_up_pick(&mut self, now: Millis) {
        if self.pick_due().is_none_or(|at| at > now) {
            return;
        }
        self.end_element_pick();
        self.notify(Notice::error(
            "The page did not answer: it may be busy. If it is not, talia on this machine's \
             server cannot pick elements yet: update it there.",
        ));
    }

    /// The server says what was picked, or that nothing can be.
    pub(super) fn element_picked(&mut self, raw: Option<&Value>) {
        if !self.picking_element() && !self.asked_to_pick() {
            return;
        }
        self.browser_draw.picking = None;
        self.browser_draw.asked = None;
        let Some(element) = raw.and_then(picked::element) else {
            self.notify(Notice::error("Could not pick an element on this page"));
            return;
        };
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        if !self.takes_drawing() || !self.room_for_one() {
            return;
        }
        let live = self.page.live.as_ref();
        let Some((width, height, rgba)) = live.and_then(|live| live.picture.to_rgba()) else {
            return;
        };
        let mut rgba = rgba.clone();
        if let Some((from, to)) = raw.and_then(|raw| picked::place(raw, (width, height))) {
            let mark = [Mark::Region(from, to)];
            browser_draw::paint(&mut rgba, (width, height), &mark, WIDTH);
        }
        let words = |name: &str| element[name].as_str().map(str::to_owned);
        let annotation = Annotation {
            id: self.new_id("annotation").replace(':', "-"),
            page_url: words("pageUrl").unwrap_or_default(),
            page_title: words("pageTitle").filter(|title| !title.is_empty()),
            comment: String::new(),
            regions: 0,
            strokes: 0,
            element: Some(element),
        };
        self.add_annotation(&thread, &annotation, (width, height), &rgba);
    }

    /// "Send": the drawing goes into the message and the message goes.
    pub fn send_drawing(&mut self, tab: &str, tx: &mut Tx) {
        let thread = self.thread_id().map(str::to_owned);
        let Some(thread) = thread.filter(|_| self.add_drawing(tab)) else {
            return;
        };
        // A message goes from its conversation, which comes back where the page has its place.
        if self.pane_of(&thread).is_none() {
            self.open_thread(&thread);
        }
        if let Some(pane) = self.pane_of(&thread) {
            self.in_pane(pane, |main| main.send(tx));
        }
    }
}

fn png((width, height): (u32, u32), rgba: &[u8]) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(rgba).ok()?;
    writer.finish().ok()?;
    Some(bytes)
}
