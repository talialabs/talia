//! Marking the elements of a live page, as the web app's annotation does in its desktop window: a
//! press selects one, Shift adds more, a second press takes one away; with a comment they go into
//! the message as one chip and one picture. The page is the server's, so the selecting and the
//! outlines are its script's and everything else is here. What the page says is cut text.

use std::collections::HashMap;

use rune::{Key, TextEdit, Tx};
use serde_json::{Value, json};
use talia_native_client::browser::{Control, Input};
use talia_native_client::browser_draw::{Annotation, picked};
use talia_native_client::time::Millis;

use crate::app::Main;
use crate::app::notices::Notice;

/// How long a server has to answer.
const ANSWER: Millis = 5_000;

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
}

#[derive(Default)]
pub struct State {
    /// The socket that was asked to pick and has not answered, and when that is given up.
    asked: Option<(u64, Millis)>,
    on: Option<Marking>,
    /// What was typed about the marked parts, by thread and tab: it outlives the picking.
    comments: HashMap<(String, String), TextEdit>,
    attempts: u64,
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
        self.browser_mark.asked = Some((live.number(), now + ANSWER));
        self.tell_browser(&Input::Pick(true));
    }

    /// Ends it; the page goes back to how it was.
    pub fn end_element_pick(&mut self) {
        if self.picking_element() || self.asked_to_pick() {
            self.tell_browser(&Input::Pick(false));
        }
        self.browser_mark.on = None;
        self.browser_mark.asked = None;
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
        self.style_begins();
        self.browser_mark.on = Some(Marking {
            socket,
            thread,
            tab,
            url: url.unwrap_or_default(),
            selected: 0,
            submit: None,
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
            self.style_selection(message);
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
        let ready = self
            .marking()
            .is_some_and(|on| on.selected > 0 && on.submit.is_none());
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
        let picture = picked::crop(&sent.places, view, (width, height))
            .map(|cut| (size_of(cut), cropped(&rgba, width, cut)));
        let page = self.browser_tab(tab);
        let page = page.map(|page| (page.url.clone(), page.title.clone()));
        let first = sent.elements.first().map(|one| &one.1);
        let words = |name: &str| first.and_then(|one| one[name].as_str()).map(str::to_owned);
        let annotation = Annotation {
            id: self.new_id("annotation").replace(':', "-"),
            page_url: words("pageUrl")
                .or_else(|| page.as_ref().map(|page| page.0.clone()))
                .unwrap_or_default(),
            page_title: words("pageTitle")
                .or_else(|| page.map(|page| page.1))
                .filter(|title| !title.is_empty()),
            comment: (self.mark_comment(thread, tab))
                .map(|edit| edit.text.trim().to_owned())
                .unwrap_or_default(),
            regions: 0,
            strokes: 0,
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

    /// When an asking that got no answer is given up.
    pub(super) fn pick_due(&self) -> Option<Millis> {
        let submit = self.browser_mark.on.as_ref();
        let submit = submit.and_then(|on| on.submit.as_ref()).map(|one| one.by);
        let asked = self.browser_mark.asked.map(|(_, at)| at);
        asked.into_iter().chain(submit).min()
    }

    pub(super) fn give_up_pick(&mut self, now: Millis) {
        if self.browser_mark.asked.is_some_and(|(_, at)| at <= now) {
            let shown = self.asked_to_pick();
            self.end_element_pick();
            self.browser_mark.asked = None;
            if shown {
                self.too_old_to_pick();
            }
        }
        let late = (self.browser_mark.on.as_mut()).and_then(|on| {
            let late = on.submit.as_ref().is_some_and(|one| one.by <= now);
            late.then(|| on.submit.take())
        });
        if late.is_some() && self.marking().is_some() {
            self.notify(Notice::error(
                "No answer came from the page. Nothing was added.",
            ));
        }
    }

    /// Escape ends picking, and the page does not hear it.
    pub(super) fn marking_key(&mut self, down: bool, key: &Key) -> bool {
        let picking = self.picking_element() || self.asked_to_pick();
        let ends = down && *key == Key::Escape && picking;
        if ends {
            self.end_element_pick();
        }
        ends
    }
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
