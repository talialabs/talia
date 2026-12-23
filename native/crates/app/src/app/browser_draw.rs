//! Drawing on a page of the preview browser: the picture it is drawn on, what is drawn, and how
//! both go with the message. A drawing belongs to its tab, and stays with it until it is added to
//! the message or thrown away.

use std::collections::HashMap;

use rune::{Pixels, TextEdit, Tx};
use serde_json::Value;
use talia_native_client::browser_draw::{self, Annotation, Mark};
use talia_native_client::send::{LARGEST_PICTURE, Picture};

use crate::app::Main;
use crate::app::notices::Notice;

/// How wide a line is on the screen, as the web app draws it.
pub const WIDTH: f32 = 4.0;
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
    /// The records of the drawings that were added, by thread.
    records: HashMap<String, Vec<Value>>,
}

impl Main {
    fn drawing_of(&self, tab: &str) -> Option<(String, String)> {
        Some((self.thread_id()?.to_owned(), tab.to_owned()))
    }

    /// The drawing being made on a tab of the open thread.
    #[must_use]
    pub fn drawing(&self, tab: &str) -> Option<&Sheet> {
        self.browser_draw.sheets.get(&self.drawing_of(tab)?)
    }

    pub fn drawing_mut(&mut self, tab: &str) -> Option<&mut Sheet> {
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
            && self.editing_queued().is_none()
            && self.asking.is_none()
    }

    /// Takes the page as it looks, to draw on it.
    pub fn start_drawing(&mut self, tab: &str) {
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
            url: page.url.clone(),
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
        let Some(sheet) = self.drawing_mut(tab) else {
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
        if let Some(sheet) = self.drawing_mut(tab) {
            sheet.marks.pop();
            sheet.drawing = false;
        }
    }

    /// Puts the drawing into the message: its chip into the field, its picture with the others.
    /// False when it stays on the page, with a word why.
    pub fn add_drawing(&mut self, tab: &str) -> bool {
        if !self.takes_drawing() || !self.drawing(tab).is_some_and(Sheet::filled) {
            return false;
        }
        if !self.room_for_one() {
            return false;
        }
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return false;
        };
        let id = self.new_id("annotation").replace(':', "-");
        let Some(sheet) = self.drawing(tab) else {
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
        };
        let name = browser_draw::picture_name(&id);
        let picture = png(sheet.size, &rgba).and_then(|bytes| Picture::new(&name, bytes));
        let Some(picture) = picture else {
            let most = LARGEST_PICTURE / (1024 * 1024);
            self.notify(Notice::error(format!(
                "The picture of the page is over {most} MB. Make the panel smaller and try again."
            )));
            return false;
        };
        let record = browser_draw::record(&annotation);
        let words = self.draft_words();
        let words = words.trim_end();
        let link = browser_draw::link(&record);
        let words = if words.is_empty() {
            format!("{link} ")
        } else {
            format!("{words} {link} ")
        };
        self.set_draft_words(&words);
        self.browser_draw
            .records
            .entry(thread)
            .or_default()
            .push(record);
        self.attach(picture);
        self.discard_drawing(tab);
        true
    }

    /// "Send": the drawing goes into the message and the message goes.
    pub fn send_drawing(&mut self, tab: &str, tx: &mut Tx) {
        if self.add_drawing(tab) {
            self.send(tx);
        }
    }

    /// The `context` of a message with these words: what `already` holds, and its drawings.
    pub(crate) fn drawing_context(
        &self,
        thread: &str,
        words: &str,
        already: Option<Value>,
    ) -> Option<Value> {
        let records = self.browser_draw.records.get(thread).into_iter().flatten();
        browser_draw::context(already, words, records)
    }

    /// The records of a thread that one of these texts links to: what its draft keeps.
    pub(super) fn linked_drawings(&self, thread: &str, texts: &[&str]) -> Vec<Value> {
        let records = self.browser_draw.records.get(thread).into_iter().flatten();
        records
            .filter(|record| {
                texts
                    .iter()
                    .any(|words| browser_draw::linked(words, record))
            })
            .cloned()
            .collect()
    }

    /// What was kept on disk for a thread's words.
    pub(super) fn restore_drawings(&mut self, thread: &str, records: Vec<Value>) {
        if !records.is_empty() {
            let kept = self.browser_draw.records.entry(thread.to_owned());
            kept.or_default().extend(records);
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
