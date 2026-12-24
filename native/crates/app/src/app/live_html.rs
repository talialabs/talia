//! A page an agent showed, run (the web app's frame, `HtmlRenderFrame`): the server runs it in a
//! browser it throws away, and the socket of the preview browser's kind brings its pictures and
//! takes the pointer and the keys. The still picture stays until the page is pointed at, or at once
//! for one that moves, and comes back when the page leaves the screen.

use std::collections::{HashMap, HashSet};

use rune::{KeyEvent, Pixels, WakeKey};
use talia_native_client::Action;
use talia_native_client::browser::stream::{NOT_SERVED, Seen, Watch};
use talia_native_client::browser::{self, Act, Button, Input, Mouse, Said, SelectMenu};
use talia_native_client::html::{self, Page, Told};

use super::browser::{Pressed, page_key, painter};
use super::html::{Place, Size, Spot};
use super::mcp_frame;
use super::notices::Notice;
use super::{Main, Millis, links::Followed};

/// How many pages run at once here; the server has a limit of its own.
pub const MOST: usize = 2;
/// How long after a press a link may open, the way there and back included (the server holds a
/// stricter time of its own).
pub const PRESSED: Millis = 5_000;
/// How long the pointer rests on a still page before it is run: one that only passes over starts
/// no browser.
const REST: Millis = 150;
pub(super) const REST_WAKE: WakeKey = WakeKey::new(140);
/// The server takes no more of one paste.
const MOST_TYPED: usize = 10_000;

/// One page that runs.
pub struct Live {
    pub spot: Spot,
    pub page: Page,
    /// The still picture it stands in place of.
    pub size: Size,
    /// Its height in CSS pixels.
    pub height: u32,
    pub number: u64,
    /// Another for every socket, so that a late picture of the one before lands nowhere.
    pub picture: Pixels,
    /// A picture has come: until then the still one stays.
    pub ready: bool,
    pub connected: bool,
    pub cursor: String,
    pub select: Option<SelectMenu>,
    /// How wide the element that takes the input is, in points.
    width: f32,
    held: u8,
    at: (f64, f64),
    keys: Vec<(String, String, u32)>,
    used: u64,
    /// When a press went to the page, until a link was opened for it.
    pub(super) armed: Option<Millis>,
    /// When what runs is an MCP app: its host.
    pub app: Option<Box<mcp_frame::Run>>,
}

impl Live {
    pub(super) fn new(
        spot: Spot,
        page: Page,
        size: Size,
        height: u32,
        number: u64,
        app: Option<Box<mcp_frame::Run>>,
    ) -> Self {
        Self {
            spot,
            page,
            size,
            height,
            number,
            picture: Pixels::new(),
            ready: false,
            connected: false,
            cursor: String::new(),
            select: None,
            width: 0.0,
            held: 0,
            at: (0.0, 0.0),
            keys: Vec::new(),
            used: 0,
            armed: None,
            app,
        }
    }
}

#[derive(Default)]
pub struct State {
    pages: Vec<Live>,
    /// Why a page was not run or was closed, until the pointer leaves it.
    refused: HashMap<(Spot, String), String>,
    /// The pictures that moved when the server drew them.
    moving: HashSet<(String, Size)>,
    /// Links pressed, for the window to open.
    links: Vec<(Spot, String, bool)>,
    /// Scrolls nothing in a page took.
    scrolls: Vec<(Spot, f64)>,
    copied: Option<String>,
    clock: u64,
    /// The time, for what has to have just been.
    now: Millis,
    /// The still page the pointer rests on, and when it has rested enough.
    resting: Option<(Spot, String, Millis)>,
}

impl State {
    /// Whether a press is recent enough to open a link; it opens one.
    pub(super) fn pressed(&mut self, number: u64) -> bool {
        let now = self.now;
        let armed = self.number(number).and_then(|one| one.armed.take());
        armed.is_some_and(|at| now - at <= PRESSED)
    }

    #[must_use]
    pub fn all(&self) -> &[Live] {
        &self.pages
    }

    #[must_use]
    pub fn get(&self, spot: Spot, attachment: &str) -> Option<&Live> {
        self.pages
            .iter()
            .find(|one| one.spot == spot && one.page.attachment == attachment)
    }

    #[must_use]
    pub fn refused(&self, spot: Spot, attachment: &str) -> Option<&str> {
        let key = (spot, attachment.to_owned());
        self.refused.get(&key).map(String::as_str)
    }

    pub(super) fn push(&mut self, mut live: Live) {
        self.clock += 1;
        live.used = self.clock;
        self.pages.push(live);
    }

    pub(super) fn copy(&mut self, text: String) {
        self.copied = Some(text);
    }

    pub(super) fn open_link(&mut self, spot: Spot, url: String) {
        self.links.push((spot, url, false));
    }

    pub(super) fn number(&mut self, number: u64) -> Option<&mut Live> {
        self.pages.iter_mut().find(|one| one.number == number)
    }

    pub(super) fn moves(&mut self, attachment: &str, size: Size, moves: bool) {
        let of = (attachment.to_owned(), size);
        if moves {
            self.moving.insert(of);
        } else {
            self.moving.remove(&of);
        }
    }

    pub(super) fn is_moving(&self, attachment: &str, size: Size) -> bool {
        self.moving.contains(&(attachment.to_owned(), size))
    }
}

impl Main {
    /// Runs the page a spot shows, if it can be. `by_hand` when the person pointed at it: then
    /// the one looked at longest ago makes room.
    pub fn run_page(&mut self, spot: Spot, attachment: &str, by_hand: bool) {
        let Some((page, size, height)) = self.html.runnable(spot, attachment) else {
            return;
        };
        self.html.live.clock += 1;
        let used = self.html.live.clock;
        if let Some(live) = self
            .html
            .live
            .pages
            .iter_mut()
            .find(|one| one.spot == spot && one.page.attachment == attachment)
        {
            live.used = used;
            return;
        }
        let key = (spot, attachment.to_owned());
        if by_hand {
            self.html.live.refused.remove(&key);
        } else if self.html.live.pages.len() >= MOST
            || self.html.live.refused.contains_key(&key)
            || !self.html.live.is_moving(attachment, size)
        {
            return;
        }
        if !self.room_for_live() {
            if by_hand {
                self.say_no_room("The page was not run");
            }
            return;
        }
        let number = self.watch_number();
        let live = Live::new(spot, page, size, height, number, None);
        let watch = Watch {
            path: html::live_path(
                &live.page,
                (size.width, height),
                size.scale,
                size.dark,
                size.background,
            ),
            paint: painter(live.picture.clone()),
        };
        self.html.live.push(live);
        self.html.version += 1;
        self.act(Action::Watch { number, watch });
    }

    /// What the time is, told before anything that has to have just happened is looked at.
    pub fn page_time(&mut self, now: Millis) {
        self.html.live.now = now;
    }

    /// The pointer came onto a still page. When to look again is given back.
    pub fn page_hovered(&mut self, spot: Spot, attachment: &str, now: Millis) -> Millis {
        let due = now + REST;
        self.html.live.resting = Some((spot, attachment.to_owned(), due));
        due
    }

    /// Runs the page the pointer has rested on long enough.
    pub fn run_rested(&mut self, now: Millis) -> bool {
        let rested = |(_, _, due): &mut (Spot, String, Millis)| *due <= now;
        let Some((spot, attachment, _)) = self.html.live.resting.take_if(rested) else {
            return false;
        };
        self.run_page(spot, &attachment, true);
        true
    }

    /// The pointer left a page: a refusal is not held against the next time.
    pub fn left_page(&mut self, spot: Spot, attachment: &str) {
        let key = (spot, attachment.to_owned());
        let here = |(at, name, _): &mut (Spot, String, Millis)| *at == spot && name == attachment;
        self.html.live.resting.take_if(here);
        if self.html.live.refused.remove(&key).is_some() {
            self.html.version += 1;
        }
    }

    /// Closes what was looked at longest ago until there is room for one more. An app that is
    /// not done with what it asked for stays; false when that leaves no room.
    pub(super) fn room_for_live(&mut self) -> bool {
        while self.html.live.pages.len() >= MOST {
            let free = |one: &&Live| !one.app.as_ref().is_some_and(|run| run.busy());
            let pages = self.html.live.pages.iter().filter(free);
            let Some(number) = pages.min_by_key(|one| one.used).map(|one| one.number) else {
                return false;
            };
            self.close_live(number);
        }
        true
    }

    /// Every place is held by an app that is not done.
    pub(super) fn say_no_room(&mut self, what: &str) {
        let why = "Answer what the other apps are waiting for first.";
        self.notify(Notice::error(what).text(why));
    }

    pub(super) fn close_live(&mut self, number: u64) {
        let pages = &mut self.html.live.pages;
        let Some(at) = pages.iter().position(|one| one.number == number) else {
            return;
        };
        pages.remove(at);
        self.mcp_frame.closed(number);
        self.html.version += 1;
        self.act(Action::Unwatch { number });
    }

    /// Closes the pages that no spot shows any more, or shows in another size.
    pub(super) fn sync_live_pages(&mut self) {
        let gone: Vec<u64> = self
            .html
            .live
            .pages
            .iter()
            .filter(|live| match &live.app {
                // An app stays for as long as its row is there.
                Some(_) => self.pane_ref(live.spot.pane).is_none(),
                None => !self
                    .html
                    .still_shows(live.spot, &live.page.attachment, live.size),
            })
            .map(|live| live.number)
            .collect();
        for number in gone {
            self.close_live(number);
        }
    }

    /// Nothing runs on a server that is put aside or left.
    pub(super) fn close_live_pages(&mut self) {
        while let Some(number) = self.html.live.pages.first().map(|one| one.number) {
            self.close_live(number);
        }
        self.html.live.links.clear();
        self.html.live.scrolls.clear();
    }

    /// What a watched socket says, if it is a page's. False for another's.
    pub fn page_socket(&mut self, number: u64, seen: &Seen) -> bool {
        let Some(live) = self.html.live.number(number) else {
            return false;
        };
        match seen {
            Seen::Open => {
                live.connected = true;
                self.app_opened(number);
            }
            Seen::Size(..) => {
                live.ready = true;
                self.html.version += 1;
            }
            // What it had is gone with the connection: the still picture is shown again, and
            // the next point at it runs it anew.
            Seen::Lost => self.close_live(number),
            Seen::Over { code, reason } => {
                let key = (live.spot, live.page.attachment.clone());
                let app = live.app.as_ref().filter(|_| *code == NOT_SERVED);
                let why = if let Some(run) = app {
                    let server = &run.app.app.server;
                    format!(
                        "The {server} app needs a newer talia server on this environment. Update \
                         the server to use it."
                    )
                } else if reason.is_empty() {
                    "This page cannot be run.".to_owned()
                } else {
                    reason.clone()
                };
                self.close_live(number);
                self.html.live.refused.insert(key, why);
            }
            Seen::Said(value) if value["type"] == "app" => {
                if live.app.is_some() {
                    self.app_said(number, &value["data"]);
                }
            }
            Seen::Said(value) => match (html::told(value), browser::said(value)) {
                (Some(Told::Link { url, held }), _) => {
                    // Only what the person just pressed, and once.
                    // An app asks its host for a link.
                    let (spot, page) = (live.spot, live.app.is_none());
                    if page && self.html.live.pressed(number) {
                        self.html.live.links.push((spot, url, held));
                    }
                }
                (Some(Told::Chain(by)), _) => {
                    let spot = live.spot;
                    self.html.live.scrolls.push((spot, by));
                }
                (Some(Told::Cursor(cursor)), _) => {
                    live.cursor = cursor;
                    self.html.version += 1;
                }
                (None, Some(Said::Select(menu))) => {
                    live.select = Some(menu);
                    self.html.version += 1;
                }
                (None, Some(Said::SelectClosed)) => {
                    live.select = None;
                    self.html.version += 1;
                }
                (None, Some(Said::Clipboard(text))) => self.html.live.copied = Some(text),
                _ => {}
            },
        }
        true
    }

    fn tell_page(&mut self, number: u64, input: &Input) {
        let connected = self
            .html
            .live
            .number(number)
            .is_some_and(|one| one.connected);
        if connected {
            self.act(Action::Tell {
                number,
                message: input.message().into(),
            });
        }
    }

    /// The element that takes a page's input was laid out this wide.
    pub fn page_laid_out(&mut self, number: u64, width: f32) {
        if let Some(live) = self.html.live.number(number) {
            live.width = width;
        }
    }

    /// A point of the element in the page's own points.
    fn page_point(live: &Live, (x, y): (f32, f32)) -> (f64, f64) {
        let scale = if live.width > 0.0 {
            f64::from(live.size.width) / f64::from(live.width)
        } else {
            1.0
        };
        let within = |value: f32, most: u32| {
            (f64::from(value) * scale).clamp(0.0, f64::from(most.saturating_sub(1)))
        };
        (within(x, live.size.width), within(y, live.height))
    }

    /// A mouse button went down or up, or the pointer moved.
    #[expect(clippy::too_many_arguments, reason = "what a pointer event holds")]
    pub fn page_mouse(
        &mut self,
        number: u64,
        act: Act,
        point: (f32, f32),
        button: Button,
        clicks: u32,
        modifiers: u8,
        now: Millis,
    ) {
        self.html.live.now = now;
        self.html.live.clock += 1;
        let used = self.html.live.clock;
        let Some(live) = self.html.live.number(number) else {
            return;
        };
        let at = Self::page_point(live, point);
        match act {
            Act::Down => {
                live.held |= button.bit();
                live.used = used;
            }
            Act::Up => {
                live.held &= !button.bit();
                live.armed = Some(now);
            }
            Act::Move => {}
        }
        live.at = at;
        let held = live.held;
        let button = match act {
            Act::Move if held & 1 != 0 => Button::Left,
            Act::Move if held & 2 != 0 => Button::Right,
            Act::Move if held & 4 != 0 => Button::Middle,
            Act::Move => Button::None,
            _ => button,
        };
        self.tell_page(
            number,
            &Input::Mouse(Mouse {
                act,
                at,
                button,
                held,
                clicks,
                modifiers,
                picking: false,
            }),
        );
    }

    /// The wheel or two fingers moved over a page, down and right for positive numbers.
    pub fn page_wheel(&mut self, number: u64, point: (f32, f32), by: (f32, f32), modifiers: u8) {
        let Some(live) = self.html.live.number(number) else {
            return;
        };
        let at = Self::page_point(live, point);
        let by = (f64::from(by.0), f64::from(by.1));
        self.tell_page(number, &Input::Wheel { at, by, modifiers });
    }

    /// A key on a page.
    pub fn page_key(&mut self, number: u64, down: bool, event: &KeyEvent, now: Millis) -> Pressed {
        // Escape is the person's way out of a full screen, whatever runs in it.
        if matches!(event.key, rune::Key::Escape) && self.mcp_frame.is_full(number) {
            if down {
                self.leave_full();
            }
            return Pressed::Done;
        }
        // Escape and Tab close the open list of a `<select>`, and the page gets nothing of them.
        if matches!(event.key, rune::Key::Escape | rune::Key::Tab)
            && let Ok((_, (name, ..))) = page_key(true, event)
        {
            let live = self.html.live.number(number);
            let held = live.is_some_and(|live| live.keys.iter().any(|(one, ..)| *one == name));
            if (down && self.page_unlist(number)) || (!down && !held) {
                return Pressed::Done;
            }
        }
        let (input, (key, code, key_code)) = match page_key(down, event) {
            Ok(sent) => sent,
            Err(pressed) => return pressed,
        };
        self.html.live.now = now;
        let Some(live) = self.html.live.number(number) else {
            return Pressed::No;
        };
        live.keys
            .retain(|(name, at, _)| *name != key || *at != code);
        if down {
            live.keys.push((key, code, key_code));
            // Return on a focused link presses it, Return or Space a focused button.
            if matches!(event.key, rune::Key::Enter) || live.keys.last().is_some_and(|k| k.2 == 32)
            {
                live.armed = Some(now);
            }
        }
        self.tell_page(number, &input);
        Pressed::Done
    }

    pub fn page_type(&mut self, number: u64, text: String) {
        let text: String = text.chars().take(MOST_TYPED).collect();
        if !text.is_empty() {
            self.tell_page(number, &Input::Text(text));
        }
    }

    /// A page lost the keyboard: what is still held down is let go.
    pub fn leave_page(&mut self, number: u64) {
        let Some(live) = self.html.live.number(number) else {
            return;
        };
        live.armed = None;
        let held = std::mem::take(&mut live.held);
        let keys = std::mem::take(&mut live.keys);
        let at = live.at;
        for (key, code, key_code) in keys {
            self.tell_page(
                number,
                &Input::Key {
                    down: false,
                    key,
                    code,
                    key_code,
                    text: None,
                    modifiers: 0,
                },
            );
        }
        for button in [Button::Left, Button::Right, Button::Middle] {
            if held & button.bit() != 0 {
                self.tell_page(
                    number,
                    &Input::Mouse(Mouse {
                        act: Act::Up,
                        at,
                        button,
                        held: 0,
                        clicks: 1,
                        modifiers: 0,
                        picking: false,
                    }),
                );
            }
        }
    }

    /// Closes a page's list with nothing chosen. Whether one was open.
    pub fn page_unlist(&mut self, number: u64) -> bool {
        let live = self.html.live.number(number);
        let open = live.is_some_and(|live| live.select.take().is_some());
        self.html.version += u64::from(open);
        open
    }

    /// Chooses an entry of a page's list.
    pub fn page_choose(&mut self, number: u64, index: usize) {
        let Some(menu) = self
            .html
            .live
            .number(number)
            .and_then(|one| one.select.take())
        else {
            return;
        };
        self.html.version += 1;
        self.tell_page(number, &Input::Select { id: menu.id, index });
    }

    /// The links a person pressed in a page, opened as a link of a message is. What is given back
    /// is for the system's browser.
    pub fn open_page_links(&mut self) -> Vec<String> {
        let mut outside = Vec::new();
        for (spot, url, held) in std::mem::take(&mut self.html.live.links) {
            let followed = self.in_pane(spot.pane, |main| main.follow_link(&url, held));
            match followed {
                Some(Followed::Browser(url)) => outside.push(url),
                Some(Followed::Nothing) => {
                    self.notify(Notice::error("Unable to open link").text(url));
                }
                Some(Followed::Done) | None => {}
            }
        }
        outside
    }

    /// The scrolls pages did not take, each with the key of what is to scroll.
    pub fn take_page_scrolls(&mut self) -> Vec<(String, f64)> {
        let scrolls = std::mem::take(&mut self.html.live.scrolls);
        scrolls
            .into_iter()
            .filter_map(|(spot, by)| {
                let key = match spot.place {
                    Place::Conversation => self.with_pane(spot.pane, Self::scroll_key)?,
                    Place::Dialog => crate::live_html_view::LARGE_SCROLL.to_owned(),
                    Place::Side => return None,
                };
                Some((key, by))
            })
            .collect()
    }

    pub fn take_page_copy(&mut self) -> Option<String> {
        self.html.live.copied.take()
    }
}

impl Main {
    /// Looks at whether the pointer has rested on a page. And when to look again.
    pub(super) fn rest_tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        self.page_time(now);
        let ran = self.run_rested(now);
        let resting = self.html.live.resting.as_ref();
        (ran, resting.map(|(_, _, due)| *due))
    }
}
