//! The web engine of a Linux system: WebKitGTK, in a program of its own that the app carries
//! (`native/web-linux`). The app is that program's display ([`talia_native_display`]): it gets the
//! page as pictures, as large as the place for it, and passes on the pointer and the keys. So it is
//! the same on X11 and on Wayland, a dialog lies over it, and nothing of GTK is in the app.
//!
//! The library is the system's (`libwebkit2gtk-4.1`). Where it is missing the program does not
//! start, and the app draws the file itself.

use std::cell::{Cell, RefCell};
use std::fmt;
use std::io::{self, BufRead as _, BufReader, Write as _};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Child;
use std::rc::Rc;
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use rune::{
    Cursor, Drag, El, Key, KeyEvent, Mods, Phase, Pixels, PointerButton, PointerEvent, SurfaceFit,
    Tx, Waker, WheelEvent, el,
};
use talia_native_display::boxed::{self, Boxless};
use talia_native_display::program::Does;
use talia_native_display::{Button, Heard, Held, Press, Screen, Size, Tell, program};

use super::mcp::{Heard as Words, Opened, Said, script};
use super::tab::{Clear, Import, Opened as OpenedTab, Profile, Tab, Tabs, Unfit};
use super::{Engine, KEY, LEAVES, Lost, Web, folder, is_web};
use crate::app::App;

mod tabs;

#[derive(Default)]
pub(super) struct System {
    browsers: tabs::Browsers,
    /// Whether a page has a sandbox here. No website runs without one.
    boxed: Arc<Mutex<Tabs>>,
}

impl System {
    pub(super) fn here() -> Option<Rc<dyn Engine>> {
        program::is_there().then(|| Rc::new(Self::default()) as Rc<dyn Engine>)
    }
}

impl Engine for System {
    fn open(&self, address: &str, waker: Option<Waker>) -> Rc<dyn Web> {
        Rc::new(Page(Rc::new(Inner {
            address: RefCell::new(address.to_owned()),
            size: Cell::new(None),
            is_quiet: Cell::new(false),
            runs: RefCell::new(None),
            picture: Pixels::new(),
            told: Arc::default(),
            boxed: Arc::clone(&self.boxed),
            app: None,
            waker,
        })))
    }

    fn run(&self, app: Opened) -> Rc<dyn Web> {
        Rc::new(Page(Rc::new(Inner {
            address: RefCell::new(app.address),
            size: Cell::new(None),
            is_quiet: Cell::new(false),
            runs: RefCell::new(None),
            picture: Pixels::new(),
            told: Arc::default(),
            boxed: Arc::clone(&self.boxed),
            app: Some(McpApp {
                copies: app.copies,
                is_boxed: app.is_boxed,
                ground: Cell::new(app.ground),
                key: app.key,
            }),
            waker: app.waker,
        })))
    }

    fn tabs(&self) -> Tabs {
        lock(&self.boxed).clone()
    }

    fn tries_tabs(&self, again: bool, waker: Option<Waker>) {
        let mut boxed = lock(&self.boxed);
        if !(*boxed == Tabs::Untried || again && matches!(*boxed, Tabs::Not(_))) {
            return;
        }
        *boxed = Tabs::Trying;
        let found = Arc::clone(&self.boxed);
        let tries = thread::Builder::new()
            .name("web-box".to_owned())
            .spawn(move || {
                let is = boxed::tried().map_or_else(|why| Tabs::Not(unfit(&why)), |()| Tabs::Run);
                *lock(&found) = is;
                wake(waker.as_ref());
            });
        if let Err(error) = tries {
            *boxed = Tabs::Not(Unfit {
                why: error.to_string(),
                command: None,
                is_boxless: false,
            });
        }
    }

    fn browse(&self, opened: OpenedTab) -> Result<Rc<dyn Tab>, Lost> {
        match self.tabs() {
            Tabs::Run => self.browsers.open(opened, &self.boxed),
            Tabs::Not(unfit) => Err(Lost::Page(unfit.of_websites())),
            // Nobody opens one before that is known.
            Tabs::Untried | Tabs::Trying => Err(Lost::Page("It is not ready yet.".to_owned())),
        }
    }

    fn takes_door_to(&self, _address: &str) -> bool {
        true
    }

    fn clear(&self, profile: &Profile, what: Clear) {
        self.browsers.clear(profile, what);
    }

    fn import(&self, import: Import) {
        if self.tabs() == Tabs::Run {
            self.browsers.import(import, &self.boxed);
        }
    }

    fn forget(&self, server: &Path) -> io::Result<()> {
        self.browsers.forget(server)
    }

    fn sweep(&self, profiles: &Path) {
        tabs::sweep(profiles);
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
    is_boxed: bool,
    ground: Cell<[u8; 3]>,
    /// The element that holds it.
    key: String,
}

fn ground([red, green, blue]: [u8; 3]) -> String {
    format!("ground #{red:02x}{green:02x}{blue:02x}")
}

fn quiet(is: bool) -> String {
    format!("quiet {}", u8::from(is))
}

struct Inner {
    address: RefCell<String>,
    /// Of the place for it, once that is laid out.
    size: Cell<Option<Size>>,
    is_quiet: Cell<bool>,
    runs: RefCell<Option<Runs>>,
    picture: Pixels,
    told: Arc<Mutex<Told>>,
    boxed: Arc<Mutex<Tabs>>,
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

const NOT_STARTED: &str =
    "WebKitGTK does not start; the package libwebkit2gtk-4.1 (webkit2gtk4.1) may be missing";

/// The program ended before anything was seen of it. Where the trial had found a sandbox there is none any more: it is
/// tried anew when something wants to run next.
fn not_started(boxed: &Mutex<Tabs>) -> Lost {
    let mut boxed = lock(boxed);
    match &*boxed {
        Tabs::Not(unfit) if !unfit.is_boxless => Lost::Engine(NOT_STARTED.to_owned()),
        Tabs::Not(_) => Lost::Page("The page ended unexpectedly.".to_owned()),
        Tabs::Run => {
            *boxed = Tabs::Untried;
            Lost::Page(NO_BOX.to_owned())
        }
        Tabs::Untried | Tabs::Trying => Lost::Page(NO_BOX.to_owned()),
    }
}

const NO_BOX: &str = "The sandbox for it did not start.";

/// Ubuntu has this profile and does not use it by itself.
const LETS_BWRAP: &str = "sudo apt install apparmor-profiles && sudo cp /usr/share/apparmor/extra-profiles/bwrap-userns-restrict /etc/apparmor.d/ && sudo systemctl reload apparmor";

/// What the person is told where a page would have no sandbox.
fn unfit(why: &Boxless) -> Unfit {
    let is_boxless = *why != Boxless::NoEngine;
    let (why, command) = match why {
        Boxless::NoEngine => (format!("{NOT_STARTED}."), None),
        Boxless::Missing(packages) => {
            let them = if packages.len() == 1 { "it" } else { "them" };
            let packages = packages.join(" and ");
            (
                format!("The sandbox needs {packages}. Install {them}, then check again."),
                None,
            )
        }
        Boxless::AppArmor => (
            "This system does not let the sandbox start.".to_owned(),
            Some(LETS_BWRAP.to_owned()),
        ),
        Boxless::Refused => (
            "This system does not let the sandbox start: programs may not use user namespaces here."
                .to_owned(),
            None,
        ),
        Boxless::Unknown => (
            "The sandbox did not start, and talia could not find out why. Check again.".to_owned(),
            None,
        ),
    };
    Unfit {
        why,
        command,
        is_boxless,
    }
}

fn lock<T>(told: &Mutex<T>) -> MutexGuard<'_, T> {
    told.lock().unwrap_or_else(PoisonError::into_inner)
}

fn wake(waker: Option<&Waker>) {
    if let Some(waker) = waker {
        waker();
    }
}

/// A thread that writes lines to the program until nobody has any more for it.
fn writer(mut to: UnixStream) -> std::io::Result<Sender<String>> {
    let (lines, told) = channel::<String>();
    thread::Builder::new()
        .name("web-tells".to_owned())
        .spawn(move || {
            for line in told {
                if writeln!(to, "{line}").is_err() {
                    break;
                }
            }
            // The program ends with this, and has written down what it keeps by then.
            let _ = to.shutdown(std::net::Shutdown::Write);
        })?;
    Ok(lines)
}

impl Inner {
    fn start(&self, size: Size) -> std::io::Result<Runs> {
        let (picture, told) = (self.picture.clone(), Arc::clone(&self.told));
        let waker = self.waker.clone();
        let (screen, theirs) = Screen::open(move |heard| {
            let mut told = lock(&told);
            match heard {
                // It draws itself anew; only the first is news to the app.
                Heard::Shown(_, shown) => {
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
        screen.tell(0, Tell::Size(size));
        let app = self.app.as_ref().map(|app| {
            let (script, secret) = script(app.copies);
            lock(&self.told).words = Words::new(secret);
            (script, app.is_boxed)
        });
        let does = match &app {
            Some((script, is_boxed)) => Does::App(script, *is_boxed),
            None => Does::Page(LEAVES),
        };
        let (child, line) = program::start(theirs, does)?;
        let runs = Runs {
            screen,
            lines: writer(line.try_clone()?)?,
            child: Some(child),
        };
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
        Ok(runs)
    }

    fn tell(&self, tell: Tell) {
        if let Some(runs) = &*self.runs.borrow() {
            runs.screen.tell(0, tell);
        }
    }

    /// The place for the page is this large, with so many pixels to a point.
    fn laid_out(&self, [_, _, width, height]: [f32; 4], scale: f32) {
        if let Some(size) = sized(width, height, scale)
            && self.size.replace(Some(size)) != Some(size)
        {
            self.tell(Tell::Size(size));
        }
    }
}

/// What a place of the layout is for the program; none where there is no room.
fn sized(width: f32, height: f32, scale: f32) -> Option<Size> {
    let size = Size {
        width: whole(width),
        height: whole(height),
        // GTK has whole ones only: what is too large is drawn smaller.
        scale: whole((scale - 0.01).ceil()),
    };
    (size.width > 0 && size.height > 0).then_some(size)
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
            Some(("left", _)) => self.words.left(),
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
            if self.0.is_quiet.get() {
                runs.say(quiet(true));
            }
            *self.0.runs.borrow_mut() = Some(runs);
        }
        let told = lock(&self.0.told);
        if told.words.is_flooded() {
            return Err(Lost::Page("The app said too much at once.".to_owned()));
        }
        match (told.is_gone, told.is_seen) {
            (false, _) => Ok(true),
            (true, true) => Err(Lost::Page("The page ended unexpectedly.".to_owned())),
            (true, false) => Err(not_started(&self.0.boxed)),
        }
    }

    fn turned(&self) -> bool {
        std::mem::take(&mut lock(&self.0.told).turned)
    }

    fn quiet(&self, is: bool) {
        if self.0.is_quiet.replace(is) != is
            && let Some(runs) = &*self.0.runs.borrow()
        {
            runs.say(quiet(is));
        }
    }

    fn said(&self) -> Vec<Said> {
        lock(&self.0.told).words.take()
    }

    fn hears(&self, script: String) {
        if let Some(runs) = &*self.0.runs.borrow() {
            runs.say(format!("run {script}"));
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
        let page = Rc::clone(&self.0);
        let focus = match &self.0.app {
            Some(shown) => Focus::At(shown.key.clone()),
            None => Focus::InPane(KEY),
        };
        takes_input(place, Rc::new(move |tell| page.tell(tell)), focus).cursor(cursor)
    }
}

/// The element that has the keys once the page is pressed.
#[derive(Clone, Debug)]
enum Focus {
    At(String),
    /// In the pane that has the page.
    InPane(&'static str),
}

/// Says something to the page.
type Says = Rc<dyn Fn(Tell)>;

/// The pointer, the wheel and the keys go to the page.
fn takes_input(place: El, says: Says, element: Focus) -> El {
    let says = || Rc::clone(&says);
    let (drag, moves, leaves, wheel) = (says(), says(), says(), says());
    let (down, up, focus) = (says(), says(), says());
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
            drag(Tell::Pointer(event.x.into(), event.y.into(), mods));
            let button = match tx.button() {
                PointerButton::Secondary => Button::Right,
                PointerButton::Middle => Button::Middle,
                PointerButton::Back => Button::Back,
                PointerButton::Forward => Button::Forward,
                _ => Button::Left,
            };
            match event.phase {
                Phase::Down => {
                    match &element {
                        Focus::At(key) => tx.focus(key.clone(), false),
                        Focus::InPane(key) => {
                            if let Some(main) = app.main_mut() {
                                tx.focus_in(main.pane_key(), *key, false);
                            }
                        }
                    }
                    if button == Button::Right {
                        // For "Paste" in its menu.
                        let says = Rc::clone(&drag);
                        tx.read_clipboard(move |_: &mut App, content, _| {
                            says(Tell::Clipboard(content.text().to_owned()));
                        });
                    }
                    drag(Tell::Button(button, true, mods));
                }
                Phase::Move => {}
                Phase::Up => {
                    // Escape, or the app is left: what is dragged is not dropped where the pointer is.
                    if event.cancelled() {
                        drag(Tell::DragOff);
                    }
                    drag(Tell::Button(button, false, mods));
                }
            }
        })
        .on_pointer_move_local(move |_: &mut App, event: PointerEvent, tx: &mut Tx| {
            if !event.pressing {
                let held = held(tx.mods());
                moves(Tell::Pointer(event.x.into(), event.y.into(), held));
            }
        })
        .on_hover_change(move |_: &mut App, inside, _: &mut Tx| {
            if !inside {
                leaves(Tell::PointerLeft);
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
            wheel(Tell::Wheel((-dx).into(), (-dy).into(), held));
            true
        })
        .on_key(move |_: &mut App, event: &KeyEvent, tx: &mut Tx| key(&down, true, event, tx))
        .on_key_up(move |_: &mut App, event: &KeyEvent, tx: &mut Tx| key(&up, false, event, tx))
        .on_focus_change(move |_: &mut App, focused: bool, _: &mut Tx| {
            focus(Tell::Focus(focused));
        })
}

/// Whether the page gets it.
fn key(says: &Says, down: bool, event: &KeyEvent, tx: &mut Tx) -> bool {
    match stroke(event) {
        Stroke::App => false,
        Stroke::Leave => {
            if down {
                tx.blur();
            }
            true
        }
        Stroke::Page(press, held) => {
            says(Tell::Key { press, down, held });
            true
        }
        Stroke::Paste(press, held) => {
            if down {
                let says = Rc::clone(says);
                tx.read_clipboard(move |_: &mut App, content, _| {
                    says(Tell::Clipboard(content.text().to_owned()));
                    for down in [true, false] {
                        let press = press.clone();
                        says(Tell::Key { press, down, held });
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
