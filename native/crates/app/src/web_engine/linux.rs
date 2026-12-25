//! The web engine of a Linux system: WebKitGTK, in a program of its own that the app carries
//! (`native/web-linux`). The app is that program's display ([`talia_native_display`]): it gets the
//! page as pictures, as large as the place for it, and passes on the pointer and the keys. So it is
//! the same on X11 and on Wayland, a dialog lies over it, and nothing of GTK is in the app.
//!
//! The library is the system's (`libwebkit2gtk-4.1`). Where it is missing the program does not
//! start, and the app draws the file itself.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::io::{BufRead as _, BufReader, Write as _};
use std::process::Child;
use std::rc::Rc;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use rune::{
    Cursor, Drag, El, Key, KeyEvent, Mods, Phase, Pixels, PointerButton, PointerEvent, SurfaceFit,
    Tx, Waker, WheelEvent, el,
};
use talia_native_display::{Button, Heard, Held, Press, Screen, Size, Tell, program};

use super::mcp::{Heard as Words, Opened, Said, script};
use super::{Engine, KEY, LEAVES, Lost, Web, folder, is_web};
use crate::app::App;

pub(super) struct System;

impl System {
    pub(super) fn here() -> Option<Rc<dyn Engine>> {
        program::is_there().then(|| Rc::new(Self) as Rc<dyn Engine>)
    }
}

impl Engine for System {
    fn open(&self, address: &str, waker: Option<Waker>) -> Rc<dyn Web> {
        Rc::new(Page(Rc::new(Inner {
            address: RefCell::new(address.to_owned()),
            size: Cell::new(None),
            runs: RefCell::new(None),
            picture: Pixels::new(),
            told: Arc::default(),
            app: None,
            waker,
        })))
    }

    fn run(&self, app: Opened) -> Rc<dyn Web> {
        Rc::new(Page(Rc::new(Inner {
            address: RefCell::new(app.address),
            size: Cell::new(None),
            runs: RefCell::new(None),
            picture: Pixels::new(),
            told: Arc::default(),
            app: Some(McpApp {
                copies: app.copies,
                ground: Cell::new(app.ground),
                key: app.key,
                early: RefCell::default(),
            }),
            waker: app.waker,
        })))
    }
}

/// What came from the program since it was looked at.
#[derive(Debug, Default)]
struct Told {
    links: Vec<String>,
    copied: Option<String>,
    /// Of an MCP app.
    words: Words,
    cursor: Cursor,
    turned: bool,
    /// There was a picture.
    is_seen: bool,
    is_gone: bool,
}

#[derive(Debug)]
struct Runs {
    screen: Screen,
    /// To the thread that writes: a program that is stuck does not hold up the window.
    lines: Sender<String>,
    child: Option<Child>,
}

impl Runs {
    fn say(&self, line: String) {
        // One that is gone is told of by its display.
        let _ = self.lines.send(line);
    }
}

impl Drop for Runs {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = thread::Builder::new().spawn(move || child.wait());
        }
    }
}

struct McpApp {
    copies: bool,
    ground: Cell<[u8; 3]>,
    /// The element that holds it.
    key: String,
    /// What it is to hear once it is there.
    early: RefCell<Vec<String>>,
}

fn ground([red, green, blue]: [u8; 3]) -> String {
    format!("ground #{red:02x}{green:02x}{blue:02x}")
}

struct Inner {
    address: RefCell<String>,
    /// Of the place for it, once that is laid out.
    size: Cell<Option<Size>>,
    runs: RefCell<Option<Runs>>,
    picture: Pixels,
    told: Arc<Mutex<Told>>,
    app: Option<McpApp>,
    waker: Option<Waker>,
}

struct Page(Rc<Inner>);

impl fmt::Debug for Page {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Page")
            .field("runs", &self.0.runs)
            .field("told", &self.0.told)
            .finish_non_exhaustive()
    }
}

fn lock(told: &Mutex<Told>) -> MutexGuard<'_, Told> {
    told.lock().unwrap_or_else(PoisonError::into_inner)
}

fn wake(waker: Option<&Waker>) {
    if let Some(waker) = waker {
        waker();
    }
}

impl Inner {
    fn start(&self, size: Size) -> std::io::Result<Runs> {
        let (picture, told) = (self.picture.clone(), Arc::clone(&self.told));
        let waker = self.waker.clone();
        let (screen, theirs) = Screen::open(size, move |heard| {
            let mut told = lock(&told);
            match heard {
                // It draws itself anew; only the first is news to the app.
                Heard::Shown(shown) => {
                    let (width, height) = (shown.width, shown.height);
                    let first = !std::mem::replace(&mut told.is_seen, true);
                    drop(told);
                    picture.set(width, height, shown.into_rgba());
                    if first {
                        wake(waker.as_ref());
                    }
                    return;
                }
                Heard::Copied(text) => told.copied = Some(text),
                Heard::Gone => told.is_gone = true,
            }
            drop(told);
            wake(waker.as_ref());
        })?;
        let app = self.app.as_ref().map(|app| {
            let (script, secret) = script(app.copies);
            lock(&self.told).words = Words::new(secret);
            script
        });
        let script = app.as_deref().unwrap_or(LEAVES);
        let (child, line) = program::start(theirs, script, app.is_some())?;
        let (lines, told) = channel::<String>();
        let mut writes = line.try_clone()?;
        let runs = Runs {
            screen,
            lines,
            child: Some(child),
        };
        thread::Builder::new()
            .name("web-tells".to_owned())
            .spawn(move || {
                for line in told {
                    if writeln!(writes, "{line}").is_err() {
                        break;
                    }
                }
            })?;
        let lines = BufReader::new(line);
        let (told, waker) = (Arc::clone(&self.told), self.waker.clone());
        thread::Builder::new()
            .name("web-lines".to_owned())
            .spawn(move || {
                for line in lines.lines().map_while(Result::ok) {
                    lock(&told).hear(&line);
                    wake(waker.as_ref());
                }
            })?;
        if let Some(app) = &self.app {
            runs.say(ground(app.ground.get()));
        }
        runs.say(format!("show {}", self.address.borrow()));
        for script in { self.app.iter() }.flat_map(|app| app.early.take()) {
            runs.say(format!("run {script}"));
        }
        Ok(runs)
    }

    fn tell(&self, tell: Tell) {
        if let Some(runs) = &*self.runs.borrow() {
            runs.screen.tell(tell);
        }
    }

    /// The place for the page is this large, with so many pixels to a point.
    fn laid_out(&self, [_, _, width, height]: [f32; 4], scale: f32) {
        let size = Size {
            width: whole(width),
            height: whole(height),
            // GTK has whole ones only: what is too large is drawn smaller.
            scale: whole((scale - 0.01).ceil()),
        };
        if size.width > 0 && size.height > 0 && self.size.replace(Some(size)) != Some(size) {
            self.tell(Tell::Size(size));
        }
    }
}

#[expect(clippy::cast_possible_truncation, reason = "sizes of a window")]
fn whole(side: f32) -> i32 {
    side.round().clamp(0.0, 16_384.0) as i32
}

impl Told {
    fn hear(&mut self, line: &str) {
        match line.split_once(' ') {
            Some(("link", address)) if is_web(address) => self.links.push(address.to_owned()),
            Some(("said", words)) => self.words.hear(words),
            Some(("cursor", name)) => {
                self.cursor = cursor(name);
                self.turned = true;
            }
            _ => {}
        }
    }
}

impl Web for Page {
    fn show(&self, address: &str) {
        address.clone_into(&mut self.0.address.borrow_mut());
        if let Some(runs) = &*self.0.runs.borrow() {
            runs.say(format!("show {address}"));
        }
    }

    fn reload(&self) {
        if let Some(runs) = &*self.0.runs.borrow() {
            let address = self.0.address.borrow();
            runs.say(format!("reload {} {address}", folder(&address)));
        }
    }

    fn tend(&self) -> Result<bool, Lost> {
        if self.0.runs.borrow().is_none() {
            let Some(size) = self.0.size.get() else {
                return Ok(false);
            };
            let runs = self.0.start(size);
            let runs = runs.map_err(|error| Lost::Engine(error.to_string()))?;
            *self.0.runs.borrow_mut() = Some(runs);
        }
        let told = lock(&self.0.told);
        if told.words.is_flooded() {
            return Err(Lost::Page("The app said too much at once.".to_owned()));
        }
        match (told.is_gone, told.is_seen) {
            (false, _) => Ok(true),
            (true, true) => Err(Lost::Page("The page ended unexpectedly.".to_owned())),
            (true, false) => Err(Lost::Engine(
                "WebKitGTK does not start; the package libwebkit2gtk-4.1 (webkit2gtk4.1) may be \
                 missing"
                    .to_owned(),
            )),
        }
    }

    fn turned(&self) -> bool {
        std::mem::take(&mut lock(&self.0.told).turned)
    }

    fn said(&self) -> Vec<Said> {
        lock(&self.0.told).words.take()
    }

    fn hears(&self, script: String) {
        if let Some(runs) = &*self.0.runs.borrow() {
            runs.say(format!("run {script}"));
        } else if let Some(app) = &self.0.app {
            app.early.borrow_mut().push(script);
        }
    }

    fn ground(&self, colour: [u8; 3]) {
        let Some(app) = &self.0.app else { return };
        if app.ground.replace(colour) != colour
            && let Some(runs) = &*self.0.runs.borrow()
        {
            runs.say(ground(colour));
        }
    }

    fn copied(&self) -> Option<String> {
        lock(&self.0.told).copied.take()
    }

    fn links(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.0.told).links)
    }

    fn draw(&self, place: El) -> El {
        let page = Rc::clone(&self.0);
        let place = place
            .role("document")
            .label("Preview")
            .clip_rounded(0.0)
            .on_layout_tx(move |_: &mut App, rect: [f32; 4], tx: &mut Tx| {
                page.laid_out(rect, tx.scale());
            })
            .child(
                el().absolute(0.0, 0.0)
                    .w_full()
                    .h_full()
                    .pixels_fit(&self.0.picture, SurfaceFit::Fit),
            );
        let cursor = lock(&self.0.told).cursor;
        takes_input(place, &self.0).cursor(cursor)
    }
}

/// The pointer, the wheel and the keys go to the page.
fn takes_input(place: El, page: &Rc<Inner>) -> El {
    let page = || Rc::clone(page);
    let (drag, moves, leaves, wheel) = (page(), page(), page(), page());
    let (down, up, focus) = (page(), page(), page());
    place
        .focusable(true)
        .pointer_buttons([
            PointerButton::Primary,
            PointerButton::Secondary,
            PointerButton::Middle,
            PointerButton::Back,
            PointerButton::Forward,
        ])
        .on_drag(move |app: &mut App, event: &mut Drag, tx: &mut Tx| {
            let mods = held(tx.mods());
            drag.tell(Tell::Pointer(event.x.into(), event.y.into(), mods));
            let button = match tx.button() {
                PointerButton::Secondary => Button::Right,
                PointerButton::Middle => Button::Middle,
                PointerButton::Back => Button::Back,
                PointerButton::Forward => Button::Forward,
                _ => Button::Left,
            };
            match event.phase {
                Phase::Down => {
                    if let Some(shown) = &drag.app {
                        tx.focus(shown.key.clone(), false);
                    } else if let Some(main) = app.main_mut() {
                        tx.focus_in(main.pane_key(), KEY, false);
                    }
                    if button == Button::Right {
                        // For "Paste" in its menu.
                        let page = Rc::clone(&drag);
                        tx.read_clipboard(move |_: &mut App, content, _| {
                            page.tell(Tell::Clipboard(content.text().to_owned()));
                        });
                    }
                    drag.tell(Tell::Button(button, true, mods));
                }
                Phase::Move => {}
                Phase::Up => drag.tell(Tell::Button(button, false, mods)),
            }
        })
        .on_pointer_move_local(move |_: &mut App, event: PointerEvent, tx: &mut Tx| {
            if !event.pressing {
                let held = held(tx.mods());
                moves.tell(Tell::Pointer(event.x.into(), event.y.into(), held));
            }
        })
        .on_hover_change(move |_: &mut App, inside, _: &mut Tx| {
            if !inside {
                leaves.tell(Tell::PointerLeft);
            }
        })
        .on_wheel(move |_: &mut App, event: WheelEvent, _: &mut Tx| {
            // The wheel says where the content goes; the page hears where the view goes.
            // Shift turns it sideways: Rune has done so with a mouse's, not with a touchpad's.
            let held = Held {
                shift: false,
                ..held(event.mods)
            };
            let turns = event.precise && event.mods.shift && !event.mods.ctrl && event.dx == 0.0;
            let (dx, dy) = if turns {
                (event.dy, 0.0)
            } else {
                (event.dx, event.dy)
            };
            wheel.tell(Tell::Wheel((-dx).into(), (-dy).into(), held));
            true
        })
        .on_key(move |_: &mut App, event: &KeyEvent, tx: &mut Tx| key(&down, true, event, tx))
        .on_key_up(move |_: &mut App, event: &KeyEvent, tx: &mut Tx| key(&up, false, event, tx))
        .on_focus_change(move |_: &mut App, focused: bool, _: &mut Tx| {
            focus.tell(Tell::Focus(focused));
        })
}

/// Whether the page gets it.
fn key(page: &Rc<Inner>, down: bool, event: &KeyEvent, tx: &mut Tx) -> bool {
    match stroke(event) {
        Stroke::App => false,
        Stroke::Leave => {
            if down {
                tx.blur();
            }
            true
        }
        Stroke::Page(press, held) => {
            page.tell(Tell::Key { press, down, held });
            true
        }
        Stroke::Paste(press, held) => {
            if down {
                let page = Rc::clone(page);
                tx.read_clipboard(move |_: &mut App, content, _| {
                    page.tell(Tell::Clipboard(content.text().to_owned()));
                    for down in [true, false] {
                        let press = press.clone();
                        page.tell(Tell::Key { press, down, held });
                    }
                });
            }
            true
        }
    }
}

/// Whose a key is.
#[derive(Debug, PartialEq, Eq)]
enum Stroke {
    App,
    /// Out of the page, which keeps Tab and Escape: as in the browser tab.
    Leave,
    Page(Press, Held),
    /// The page's, once it has the clipboard.
    Paste(Press, Held),
}

fn held(mods: Mods) -> Held {
    Held {
        shift: mods.shift,
        ctrl: mods.ctrl || mods.cmd,
        alt: mods.alt,
        logo: mods.logo,
    }
}

fn stroke(event: &KeyEvent) -> Stroke {
    let Mods { shift, alt, .. } = event.mods;
    let held = held(event.mods);
    let name = match &event.key {
        Key::Command('w' | 'n' | 'j') if !shift => return Stroke::App,
        Key::Command('b') if alt => return Stroke::App,
        Key::Command(sign) => {
            let press = Press::Text(sign.to_string());
            return match sign {
                'v' if !alt => Stroke::Paste(press, held),
                _ => Stroke::Page(press, held),
            };
        }
        Key::Text(text) => return Stroke::Page(Press::Text(text.clone()), held),
        Key::Escape if shift => return Stroke::Leave,
        Key::Enter => "Enter",
        Key::Backspace => "Backspace",
        Key::Delete => "Delete",
        Key::Tab => "Tab",
        Key::Escape => "Escape",
        Key::Left => "ArrowLeft",
        Key::Up => "ArrowUp",
        Key::Right => "ArrowRight",
        Key::Down => "ArrowDown",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PageUp",
        Key::PageDown => "PageDown",
        Key::Insert => "Insert",
        _ => return Stroke::App,
    };
    Stroke::Page(Press::Name(name.to_owned()), held)
}

/// By its name in CSS.
fn cursor(name: &str) -> Cursor {
    match name {
        "pointer" => Cursor::Pointer,
        "text" => Cursor::Text,
        "grab" => Cursor::Grab,
        "grabbing" => Cursor::Grabbing,
        "crosshair" => Cursor::Crosshair,
        "move" => Cursor::Move,
        "all-scroll" => Cursor::AllScroll,
        "wait" => Cursor::Wait,
        "progress" => Cursor::Progress,
        "help" => Cursor::Help,
        "copy" => Cursor::Copy,
        "alias" => Cursor::Alias,
        "no-drop" | "not-allowed" => Cursor::NotAllowed,
        "col-resize" => Cursor::ResizeColumn,
        "row-resize" => Cursor::ResizeRow,
        "ew-resize" => Cursor::ResizeEw,
        "ns-resize" => Cursor::ResizeNs,
        "e-resize" => Cursor::ResizeE,
        "w-resize" => Cursor::ResizeW,
        "n-resize" => Cursor::ResizeN,
        "s-resize" => Cursor::ResizeS,
        "nesw-resize" | "ne-resize" | "sw-resize" => Cursor::ResizeNesw,
        "nwse-resize" | "nw-resize" | "se-resize" => Cursor::ResizeNwse,
        "zoom-in" => Cursor::ZoomIn,
        "zoom-out" => Cursor::ZoomOut,
        "cell" => Cursor::Cell,
        "none" => Cursor::Hidden,
        _ => Cursor::Default,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_gets_the_keys_but_for_those_of_the_app() {
        let event = |key, shift, ctrl| KeyEvent {
            key,
            mods: Mods {
                shift,
                ctrl,
                cmd: ctrl,
                ..Mods::default()
            },
        };
        let held = |shift, ctrl| Held {
            shift,
            ctrl,
            ..Held::default()
        };
        let text = |text: &str| Press::Text(text.to_owned());
        let typed = stroke(&event(Key::Text("ж".to_owned()), false, false));
        assert_eq!(typed, Stroke::Page(text("ж"), held(false, false)));
        let copy = stroke(&event(Key::Command('c'), false, true));
        assert_eq!(copy, Stroke::Page(text("c"), held(false, true)));
        let paste = stroke(&event(Key::Command('v'), true, true));
        assert_eq!(paste, Stroke::Paste(text("v"), held(true, true)));
        let tab = stroke(&event(Key::Tab, true, false));
        let name = Press::Name("Tab".to_owned());
        assert_eq!(tab, Stroke::Page(name, held(true, false)));
        assert_eq!(stroke(&event(Key::Escape, true, false)), Stroke::Leave);
        assert_eq!(stroke(&event(Key::Command('w'), false, true)), Stroke::App);
    }

    #[test]
    fn what_the_program_says_is_heard_line_by_line() {
        let mut told = Told::default();
        for line in [
            "link https://example.com/a b",
            "link file:///etc/passwd",
            "cursor pointer",
            "nonsense",
        ] {
            told.hear(line);
        }
        assert_eq!(told.links, ["https://example.com/a b"]);
        assert!(told.turned && matches!(told.cursor, Cursor::Pointer));
    }
}
