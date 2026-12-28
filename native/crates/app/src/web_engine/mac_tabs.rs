//! A browser's tabs on a Mac: `wry::tab` (`native/vendor/wry`), which stands at the page's place in
//! the window. macOS keeps what a profile has under a number, not in our folder: an empty folder of
//! that name says which there are, for the day their server is removed.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use rune::{Color, El, Key, KeyEvent, NativeView, Tx};
use talia_native_client::browser::driver::{self, MacEdit, Order};
use talia_native_client::browser::rules;
use talia_native_client::browser::stand_in::{self, StandIn};
use talia_native_client::browser_extras::Scheme;
use talia_native_client::browser_import::SameSite;
use wry::tab::{
    Button, Clears, Cookie, Downloads, Lead, MenuEdit, Names, Point, Press, Rules, Said, Scripts,
    Store, Stroke, Tab as View,
};

use super::system::has_corners;
use super::tab::{
    Cannot, Clear, Does, Downloaded, Failed, Fetched, Found, Frame, Hands, Import, MOST_PIXELS,
    Mark, News, Opened, Place, Profile, Question, Tab, all_gone, failure, is_gone, mark_gone,
    remove_profile,
};
use super::{Lost, Web};
use crate::app::App;

/// The seconds after which macOS is asked to take a profile away, one after the other. The tabs that
/// had it are gone from the window by the first.
const TRIES: [f64; 4] = [1.0, 5.0, 20.0, 60.0];

/// What the profiles have.
#[derive(Default)]
pub(super) struct Browsers {
    stores: RefCell<HashMap<Profile, Named>>,
    /// Counts the folders for downloads: every profile has its own.
    count: Cell<u32>,
}

fn fetched(what: wry::tab::Fetched) -> Fetched {
    let wry::tab::Fetched { name, url, took } = what;
    Fetched { name, url, took }
}

type Has = (Rc<Store>, Rc<Downloads>);
/// The name of its `localhost` when that is another computer's.
type Named = (Keeps, StandIn);

enum Keeps {
    On(Has),
    /// Incognito, which ends with its last tab.
    WithTabs(Weak<Store>, Weak<Downloads>),
}

impl Keeps {
    fn has(&self) -> Option<Has> {
        match self {
            Self::On((store, downloads)) => Some((Rc::clone(store), Rc::clone(downloads))),
            Self::WithTabs(store, downloads) => store.upgrade().zip(downloads.upgrade()),
        }
    }
}

/// Whether a tab can go to this address of the server's computer. Not before macOS 14, which lets no
/// proxy into its engine, and not with TLS: no certificate has the name that it goes by here.
pub(super) fn takes_door_to(address: &str) -> bool {
    Store::takes_door() && StandIn::new(0).address(address).is_some()
}

/// What WebKit has to know of the addresses of the server's computer.
struct There(StandIn);

impl Names for There {
    fn leads(&self, address: &str) -> Lead {
        match self.0.leads(address) {
            stand_in::Lead::Elsewhere => Lead::Elsewhere,
            stand_in::Lead::There => Lead::There,
            stand_in::Lead::Under(there) if Store::takes_door() => Lead::Under(there),
            stand_in::Lead::Under(_) | stand_in::Lead::Nowhere => Lead::Nowhere,
        }
    }

    fn follows(&self, first: &str, from: &str, to: &str) -> bool {
        self.0.follows(first, from, to)
    }

    fn shown(&self, address: &str) -> Option<String> {
        self.0.shown(address)
    }
}

/// The store of a profile, and its folder. None before macOS 14.
fn kept(folder: &Path, number: u128) -> io::Result<Option<Store>> {
    // Its server was removed and is there again.
    let was_gone = is_gone(folder);
    if was_gone {
        remove_profile(folder)?;
    }
    std::fs::create_dir_all(folder)?;
    let store = Store::kept(number.to_be_bytes());
    Ok(store.inspect(|store| {
        if was_gone {
            store.clear(Clears::All);
        }
    }))
}

fn not_started() -> Lost {
    Lost::Engine("macOS did not start its web engine.".to_owned())
}

impl Browsers {
    fn has(&self, opened: &Opened) -> Result<(Has, StandIn), Lost> {
        let failed = |error: io::Error| Lost::Engine(error.to_string());
        let mut stores = self.stores.borrow_mut();
        if let Some((keeps, names)) = stores.get(&opened.profile)
            && let Some(there) = keeps.has()
        {
            there.0.is_here(opened.with_server);
            return Ok((there, names.clone()));
        }
        let store = match &opened.profile {
            // Before macOS 14 a profile is kept only as long as the app runs.
            Profile::Kept(folder, number) => kept(folder, *number)
                .map_err(failed)?
                .or_else(Store::passing),
            Profile::Incognito(_) => Store::passing(),
        };
        let names = match &opened.profile {
            Profile::Kept(_, number) => StandIn::new(*number),
            Profile::Incognito(_) => StandIn::passing(),
        };
        let store = store.ok_or_else(not_started)?;
        let there = There(names.clone());
        let rules = Rules {
            here: rules::server_here(),
            elsewhere: rules::server_elsewhere(),
        };
        let store = Rc::new(store.of_another(there, rules, opened.with_server));
        let number = self.count.replace(self.count.get() + 1);
        let downloads = opened.downloads.join(number.to_string());
        std::fs::create_dir_all(&downloads).map_err(failed)?;
        let has = (store, Downloads::new(&downloads));
        let keeps = match &opened.profile {
            Profile::Kept(..) => Keeps::On(has.clone()),
            Profile::Incognito(_) => Keeps::WithTabs(Rc::downgrade(&has.0), Rc::downgrade(&has.1)),
        };
        stores.insert(opened.profile.clone(), (keeps, names.clone()));
        Ok((has, names))
    }

    pub(super) fn open(&self, opened: &Opened) -> Result<Rc<dyn Tab>, Lost> {
        let ((store, downloads), names) = self.has(opened)?;
        let waker = opened.waker.clone();
        let wakes: Rc<dyn Fn()> = Rc::new(move || {
            if let Some(waker) = &waker {
                waker();
            }
        });
        let scripts = opened.drives.then_some(Scripts {
            page: driver::PAGE,
            world: driver::WORLD,
            port: driver::PORT,
            console: driver::CONSOLE,
        });
        let view = View::open(&opened.address, &store, &downloads, &wakes, scripts);
        Ok(Page::with(view.ok_or_else(not_started)?, &store, &names))
    }

    pub(super) fn clear(&self, profile: &Profile, what: Clear) {
        let what = match what {
            Clear::Cookies => Clears::Cookies,
            Clear::Cache => Clears::Cache,
            Clear::All => Clears::All,
        };
        let there = self
            .stores
            .borrow()
            .get(profile)
            .and_then(|(keeps, _)| keeps.has());
        let there = there.map(|(store, _)| store).or_else(|| match profile {
            // One that was never used here has nothing.
            Profile::Kept(folder, number) if folder.exists() => {
                Store::kept(number.to_be_bytes()).map(Rc::new)
            }
            _ => None,
        });
        if let Some(store) = there {
            store.clear(what);
        }
    }

    pub(super) fn import(&self, import: Import) {
        let Profile::Kept(folder, number) = &import.profile else {
            return;
        };
        let there = { self.stores.borrow().get(&import.profile) }
            .and_then(|(keeps, _)| keeps.has())
            .map(|(store, _)| store);
        let store = there.or_else(|| {
            let kept = kept(folder, *number).ok().flatten();
            kept.map(Rc::new)
        });
        let Some(store) = store else {
            return;
        };
        let cookies = import.cookies.iter().map(|one| Cookie {
            name: &one.name,
            value: &one.value,
            host: &one.host,
            is_for_domain: one.is_for_domain,
            path: &one.path,
            is_secure: one.secure,
            is_http_only: one.http_only,
            expires: one.expires,
            same_site: match one.same_site {
                SameSite::Strict => Some("strict"),
                SameSite::Lax => Some("lax"),
                // WebKit has no word for it: without one it is that.
                SameSite::None | SameSite::Unspecified => None,
            },
        });
        let (done, waker) = (import.done, import.waker);
        // It lasts until they are in it, whether or not a tab has it.
        let held = Rc::clone(&store);
        store.import(cookies, move |refused| {
            let _ = &held;
            if done.send(refused).is_ok()
                && let Some(waker) = &waker
            {
                waker();
            }
        });
    }

    pub(super) fn forget(&self, server: &Path) -> io::Result<()> {
        let mut stores = self.stores.borrow_mut();
        let (folders, marked) = mark_gone(server);
        for folder in folders {
            let of = |profile: &Profile| matches!(profile, Profile::Kept(of, _) if *of == folder);
            // A tab has it still, or had: it is emptied now, and goes when macOS lets it.
            let had = stores.extract_if(|profile, _| of(profile)).next();
            if let Some((store, _)) = had.and_then(|(_, (keeps, _))| keeps.has()) {
                store.clear(Clears::All);
            }
            goes(folder);
        }
        marked
    }
}

pub(super) fn sweep(profiles: &Path) {
    all_gone(profiles).into_iter().for_each(goes);
}

/// Has macOS take away what it keeps for a profile that is marked as gone, and then the folder: that
/// says what is still to be done at the next start of the app.
fn goes(folder: PathBuf) {
    let name = folder.file_name().and_then(|name| name.to_str());
    let Some(number) = name.and_then(|name| u128::from_str_radix(name, 16).ok()) else {
        return;
    };
    let wanted = folder.clone();
    let removed = move || {
        if is_gone(&folder)
            && let Err(error) = remove_profile(&folder)
        {
            eprintln!("talia: the folder of a browser's profile is not removed: {error}");
        }
    };
    if Store::is_kept() {
        Store::forget(
            number.to_be_bytes(),
            &TRIES,
            move || is_gone(&wanted),
            removed,
        );
    } else {
        removed();
    }
}

struct Page {
    slot: NativeView,
    is_placed: Cell<bool>,
    looks: Cell<u8>,
    view: Rc<View>,
    store: Rc<Store>,
    names: StandIn,
    hands: RefCell<Hands>,
    handled: RefCell<Vec<News>>,
    /// What the find bar has: WebKit wants the words with every step.
    words: RefCell<String>,
    is_seen: Cell<bool>,
    is_kept: Cell<bool>,
    /// It stands in a window of its own, where it is worked in and nobody sees it.
    is_away: Cell<bool>,
    /// What it was told of its size since it was seen last.
    size: Cell<Option<(u16, u16)>>,
}

/// As large as a page is before anything says how large.
const FIRST: (f64, f64) = (1280.0, 800.0);

impl fmt::Debug for Page {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Page")
            .field("slot", &self.slot)
            .field("is_placed", &self.is_placed)
            .finish_non_exhaustive()
    }
}

impl Page {
    fn with(view: View, store: &Rc<Store>, names: &StandIn) -> Rc<dyn Tab> {
        Rc::new(Self {
            slot: NativeView::new(),
            is_placed: Cell::new(false),
            looks: Cell::new(0),
            view: Rc::new(view),
            store: Rc::clone(store),
            names: names.clone(),
            words: RefCell::default(),
            is_seen: Cell::new(false),
            is_kept: Cell::new(false),
            is_away: Cell::new(false),
            size: Cell::new(None),
            hands: RefCell::default(),
            handled: RefCell::default(),
        })
    }
}

impl Web for Page {
    fn show(&self, address: &str) {
        self.view.go(address);
    }

    fn reload(&self) {
        self.view.reload(false);
    }

    fn tend(&self) -> Result<bool, Lost> {
        if !self.is_placed.get() && !self.is_away.get() && self.slot.in_window() {
            if !self.view.put_into(&self.slot) {
                return Err(not_started());
            }
            self.is_placed.set(true);
        }
        Ok(self.is_placed.get() && has_corners(&self.slot, &self.looks))
    }

    fn links(&self) -> Vec<String> {
        Vec::new()
    }

    fn draw(&self, place: El) -> El {
        let (keys, focus) = (Rc::clone(&self.view), Rc::clone(&self.view));
        place
            .focusable(true)
            .native_view(&self.slot)
            .on_key(move |_: &mut App, event: &KeyEvent, tx: &mut Tx| key(&keys, event, tx))
            .on_focus_change(move |_: &mut App, focused: bool, _: &mut Tx| focus.has_keys(focused))
    }
}

/// A key that no shortcut of the app took. It comes before the page has it, with ⌘ or Ctrl, or once
/// the page has left it. True when it goes no further here.
fn key(view: &View, event: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = event.mods;
    match &event.key {
        // Out of the page, which keeps Tab and Escape.
        Key::Escape if mods.shift => {
            tx.blur();
            true
        }
        // No page has these: they are the tab's and the window's.
        Key::Command('w' | 'n' | 'j') if !mods.shift => false,
        Key::Command('b') if mods.alt => false,
        _ => view.leaves() || !(mods.cmd || mods.ctrl),
    }
}

impl Tab for Page {
    fn does(&self, does: Does) {
        let view = &self.view;
        match does {
            Does::Go(address) => view.go(&address),
            Does::Back => view.back(),
            Does::Forward => view.forward(),
            Does::Stop => view.stop(),
            Does::Reload => view.reload(false),
            Does::HardReload => view.reload(true),
            Does::Zoom(factor) => view.zoom(factor),
            Does::Scheme(scheme, _) => view.dark(match scheme {
                Scheme::Dark => Some(true),
                Scheme::Light => Some(false),
                Scheme::System => None,
            }),
            Does::Seen(is) => {
                self.is_seen.set(is);
                if is {
                    self.size.set(None);
                }
                self.stands();
            }
            Does::Kept(is) => {
                self.is_kept.set(is);
                view.is_kept(is);
                self.stands();
            }
            Does::Size(width, height) => {
                self.size.set(Some((width, height)));
                if self.is_away.get() {
                    view.goes_away(width.into(), height.into());
                }
            }
            // Whether it is another one it does not say.
            Does::Frame(begins) => {
                self.looks_for_hand();
                let hands = self.hands.borrow_mut().takes(begins);
                self.handled.borrow_mut().extend(hands);
                view.frame(MOST_PIXELS);
            }
            Does::Shot => view.shot(),
            Does::Look(script) => view.looks(script.number, script.is_apart, &script.body),
            Does::Driven(order) => self.drive(order),
            Does::Answer(accepts, words) => view.answers(accepts, &words),
            Does::SignIn(with) => {
                let with = with.as_ref();
                view.signs_in(with.map(|(name, password)| (name.as_str(), password.as_str())));
            }
            Does::Give(files) => view.gives(&files),
            Does::Find(words) => {
                view.find(&words);
                self.words.replace(words);
            }
            Does::FindOn(on) => view.find_on(&self.words.borrow(), on),
            Does::WithServer(is) => self.store.is_here(is),
            Does::Door(way) => self.store.door(way.wish, way.proxy.as_deref()),
        }
    }

    fn news(&self) -> Vec<News> {
        let mut news = self.handled.take();
        news.extend({ self.view.news().into_iter() }.map(|said| self.said(said)));
        news
    }

    fn names(&self) -> Option<StandIn> {
        Some(self.names.clone())
    }

    fn below(&self, place: El) -> El {
        place.native_view_under(&self.slot).inert()
    }

    fn marks(&self, mark: Option<Mark>) -> bool {
        // As sRGB has it.
        let colour = |colour: Color| {
            let [red, green, blue, _] = Color { a: 1.0, ..colour }.premul_srgb(1.0);
            [red, green, blue].map(f64::from)
        };
        self.view.marks(mark.map(|mark| wry::tab::Mark {
            at: mark.at,
            opacity: mark.opacity.into(),
            presses: mark.presses,
            fill: colour(mark.fill),
            line: colour(mark.line),
        }));
        true
    }
}

impl Page {
    /// A page that is worked in and not looked at goes to a window of its own: a hidden one draws
    /// nothing and takes no press.
    fn stands(&self) {
        let is_away = self.is_kept.get() && !self.is_seen.get();
        if is_away && !self.is_away.replace(true) {
            // One that was seen stays as large as it was.
            let (width, height) = self.size.get().map_or_else(
                || self.view.size().unwrap_or(FIRST),
                |(width, height)| (width.into(), height.into()),
            );
            self.is_placed.set(false);
            self.view.goes_away(width, height);
        } else if !is_away && self.is_away.replace(false) {
            self.view.comes_back();
        }
        self.view.seen(self.is_seen.get() || is_away);
    }

    /// AppKit tells the page itself of the pointer: a recording asks with each picture where it is.
    fn looks_for_hand(&self) {
        let mut hands = self.hands.borrow_mut();
        let Some(((x, y), presses)) = self.view.pointer() else {
            return hands.leaves();
        };
        hands.moves(x, y);
        if presses != (hands.held > 0) {
            hands.button(presses);
        }
    }

    fn drive(&self, order: Order) {
        let view = &self.view;
        match order {
            Order::Reply(question, words) => view.replies(question, &words),
            Order::Run(number, body) => view.runs(number, &body),
            Order::Picture(number) => view.pictures(number),
            Order::Kill => view.kills(),
            Order::Pointer(at) => view.points(&point(&at)),
            Order::Key(key) => view.strikes(&stroke(&key)),
            // Those have words of their own.
            Order::Go(_)
            | Order::Back
            | Order::Forward
            | Order::Stop
            | Order::Reload { .. }
            | Order::Answer(..)
            | Order::NoFiles => {}
            // The app's own.
            Order::Film(..) => {}
        }
    }

    fn said(&self, said: Said) -> News {
        match said {
            Said::Words(question, words) => News::Driven(driver::Heard::Said(question, words)),
            Said::Ran(number, ran) => News::Driven(driver::Heard::Ran(number, ran)),
            Said::Pictured(number, png) => News::Driven(driver::Heard::Pictured(number, png)),
            Said::Begun { begun, url } => News::Driven(driver::Heard::Begun { begun, url }),
            Said::Fetches(begun) => News::Driven(driver::Heard::Fetches(begun)),
            Said::Came {
                begun,
                url,
                status,
                back,
                forward,
            } => News::Driven(driver::Heard::Came {
                begun,
                url,
                status,
                back,
                forward,
            }),
            Said::At {
                begun,
                url,
                title,
                loading,
                back,
                forward,
            } => News::At(Place {
                begun,
                url,
                title,
                loading,
                back,
                forward,
            }),
            Said::Failed {
                begun,
                url,
                kind,
                code,
                words,
            } => {
                let (code, description) = failure(&kind, code, &words);
                News::Failed(Failed {
                    begun,
                    url,
                    code,
                    description,
                })
            }
            Said::Crashed(begun) => News::Crashed(begun),
            Said::Popup {
                tab,
                is_window,
                by_agent,
            } => News::Popup {
                tab: Page::with(tab, &self.store, &self.names),
                is_window,
                by_agent,
            },
            Said::Opens(url, by_agent) => News::Opens { url, by_agent },
            Said::Closed => News::Closed,
            Said::Asks {
                kind,
                message,
                default,
            } => News::Asks(Question {
                kind,
                message,
                default,
            }),
            Said::Asked => News::Asked,
            Said::SignIn { host, realm, again } => News::SignIn { host, realm, again },
            Said::SignedIn => News::SignedIn,
            // WebKit does not say which kinds.
            Said::Files(several) => News::Files(several, String::new()),
            Said::Filed => News::Filed,
            Said::Downloaded { what, size, file } => News::Downloaded {
                what: fetched(what),
                size,
                file: Downloaded::new(file.path().to_owned(), file),
            },
            Said::Broken(what) => News::Broken(fetched(what)),
            Said::Found(true) => News::Found(Found::Somewhere),
            Said::Found(false) => News::Found(Found::Nowhere),
            Said::Local { wish, is_guarded } => News::Local {
                wish,
                cannot: (!is_guarded).then_some(Cannot::Guard),
            },
            Said::Free(wish) => News::Free(wish),
            Said::Frame(frame) => News::Frame(frame.map(framed)),
            Said::Shot(frame) => News::Shot(frame.map(framed)),
            Said::Looked(number, came) => News::Looked(number, came),
        }
    }
}

fn framed(frame: wry::tab::Frame) -> Frame {
    Frame {
        rgba: Arc::new(frame.rgba),
        size: frame.size,
        points: frame.points,
    }
}

fn point(at: &driver::Pointer) -> Point {
    let button = |number| match number {
        1 => Button::Middle,
        2 => Button::Right,
        _ => Button::Left,
    };
    let holds = |bit: u8| at.modifiers & bit != 0;
    Point {
        press: match at.press {
            driver::Press::Move => Press::Move,
            driver::Press::Down => Press::Down,
            driver::Press::Up => Press::Up,
        },
        x: at.x,
        y: at.y,
        button: button(at.button),
        held: match at.buttons {
            0 => None,
            held if held & 1 != 0 => Some(Button::Left),
            held if held & 2 != 0 => Some(Button::Right),
            _ => Some(Button::Middle),
        },
        clicks: at.clicks,
        holds: [1, 2, 4, 8].map(holds),
    }
}

/// AppKit has signs of its own for the keys that type nothing.
fn stroke(key: &driver::Key) -> Stroke {
    let sign = match key.key.as_str() {
        "Enter" => "\r",
        "Tab" if key.holds()[3] => "\u{19}",
        "Tab" => "\t",
        "Escape" => "\u{1b}",
        "Backspace" => "\u{7f}",
        "Delete" => "\u{f728}",
        "ArrowUp" => "\u{f700}",
        "ArrowDown" => "\u{f701}",
        "ArrowLeft" => "\u{f702}",
        "ArrowRight" => "\u{f703}",
        "Insert" => "\u{f727}",
        "Home" => "\u{f729}",
        "End" => "\u{f72b}",
        "PageUp" => "\u{f72c}",
        "PageDown" => "\u{f72d}",
        "ContextMenu" => "\u{f735}",
        "F1" => "\u{f704}",
        "F2" => "\u{f705}",
        "F3" => "\u{f706}",
        "F4" => "\u{f707}",
        "F5" => "\u{f708}",
        "F6" => "\u{f709}",
        "F7" => "\u{f70a}",
        "F8" => "\u{f70b}",
        "F9" => "\u{f70c}",
        "F10" => "\u{f70d}",
        "F11" => "\u{f70e}",
        "F12" => "\u{f70f}",
        sign if sign.chars().count() == 1 => sign,
        _ => "",
    };
    Stroke {
        is_down: key.is_down,
        sign: sign.to_owned(),
        code: key.mac,
        holds: key.holds(),
        edit: key.mac_edit().map(|edit| match edit {
            MacEdit::SelectAll => MenuEdit::SelectAll,
            MacEdit::Undo => MenuEdit::Undo,
            MacEdit::Redo => MenuEdit::Redo,
        }),
    }
}
