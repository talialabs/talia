//! A browser's tabs on a Mac: `wry::tab` (`native/vendor/wry`), which stands at the page's place in
//! the window. macOS keeps what a profile has under a number, not in our folder: an empty folder of
//! that name says which there are, for the day their server is removed.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

use rune::{El, Key, KeyEvent, NativeView, Tx};
use talia_native_client::browser::rules;
use talia_native_client::browser::stand_in::{self, StandIn};
use talia_native_client::browser_extras::Scheme;
use wry::tab::{Clears, Downloads, Lead, Names, Rules, Said, Store, Tab as View};

use super::system::has_corners;
use super::tab::{
    Cannot, Clear, Does, Downloaded, Failed, Found, News, Opened, Place, Profile, Question, Tab,
    all_gone, failure, is_gone, mark_gone, remove_profile,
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
            Profile::Kept(folder, number) => {
                // Its server was removed and is there again.
                let was_gone = is_gone(folder);
                if was_gone {
                    remove_profile(folder).map_err(failed)?;
                }
                std::fs::create_dir_all(folder).map_err(failed)?;
                // Before macOS 14 a profile is kept only as long as the app runs.
                let store = Store::kept(number.to_be_bytes()).or_else(Store::passing);
                store.inspect(|store| {
                    if was_gone {
                        store.clear(Clears::All);
                    }
                })
            }
            Profile::Incognito(_) => Store::passing(),
        };
        let names = match &opened.profile {
            Profile::Kept(_, number) => StandIn::new(*number),
            Profile::Incognito(_) => StandIn::passing(),
        };
        let store = store.ok_or_else(not_started)?;
        let there = There(names.clone());
        let rules = Rules {
            localhost: rules::localhost(),
            local_network: rules::local_network(),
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
        let view = View::open(&opened.address, &store, &downloads, &wakes);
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
    /// What the find bar has: WebKit wants the words with every step.
    words: RefCell<String>,
}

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
        if !self.is_placed.get() && self.slot.in_window() {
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
            Does::Seen(is) => view.seen(is),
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
        let news = self.view.news().into_iter();
        news.map(|said| self.said(said)).collect()
    }

    fn names(&self) -> Option<StandIn> {
        Some(self.names.clone())
    }
}

impl Page {
    fn said(&self, said: Said) -> News {
        match said {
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
            Said::Popup(view) => News::Popup(Page::with(view, &self.store, &self.names)),
            Said::Opens(address) => News::Opens(address),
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
            Said::Downloaded { name, size, file } => News::Downloaded {
                name,
                size,
                file: Downloaded::new(file.path().to_owned(), file),
            },
            Said::Broken(name) => News::Broken(name),
            Said::Found(true) => News::Found(Found::Somewhere),
            Said::Found(false) => News::Found(Found::Nowhere),
            Said::Local { wish, is_guarded } => News::Local {
                wish,
                cannot: (!is_guarded).then_some(Cannot::Guard),
            },
            Said::Free(wish) => News::Free(wish),
        }
    }
}
