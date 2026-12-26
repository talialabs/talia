//! A browser's tabs on a Mac: `wry::tab` (`native/vendor/wry`), which stands at the page's place in
//! the window. macOS keeps what a profile has under a number, not in our folder: an empty folder of
//! that name says which there are, for the day their server is removed.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::Path;
use std::rc::{Rc, Weak};

use rune::{El, Key, KeyEvent, NativeView, Tx};
use talia_native_client::browser_extras::Scheme;
use wry::tab::{Clears, Downloads, Said, Store, Tab as View};

use super::tab::{
    Clear, Does, Downloaded, Failed, Found, News, Opened, Place, Profile, Question, Tab, failure,
    remove,
};
use super::{Lost, Web};
use crate::app::App;

/// What the profiles have.
#[derive(Default)]
pub(super) struct Browsers {
    stores: RefCell<HashMap<Profile, Keeps>>,
    downloads: RefCell<Option<Rc<Downloads>>>,
}

enum Keeps {
    On(Rc<Store>),
    /// Incognito, which ends with its last tab.
    WithTabs(Weak<Store>),
}

impl Keeps {
    fn store(&self) -> Option<Rc<Store>> {
        match self {
            Self::On(store) => Some(Rc::clone(store)),
            Self::WithTabs(store) => store.upgrade(),
        }
    }
}

fn not_started() -> Lost {
    Lost::Engine("macOS did not start its web engine.".to_owned())
}

impl Browsers {
    fn store(&self, profile: &Profile) -> Result<Rc<Store>, Lost> {
        let mut stores = self.stores.borrow_mut();
        if let Some(there) = stores.get(profile).and_then(Keeps::store) {
            return Ok(there);
        }
        let store = match profile {
            // Before macOS 14 a profile is kept only as long as the app runs.
            Profile::Kept(folder, number) => {
                std::fs::create_dir_all(folder).map_err(|error| Lost::Engine(error.to_string()))?;
                Store::kept(number.to_be_bytes()).or_else(Store::passing)
            }
            Profile::Incognito(_) => Store::passing(),
        };
        let store = Rc::new(store.ok_or_else(not_started)?);
        let keeps = match profile {
            Profile::Kept(..) => Keeps::On(Rc::clone(&store)),
            Profile::Incognito(_) => Keeps::WithTabs(Rc::downgrade(&store)),
        };
        stores.insert(profile.clone(), keeps);
        Ok(store)
    }

    pub(super) fn open(&self, opened: &Opened) -> Result<Rc<dyn Tab>, Lost> {
        let store = self.store(&opened.profile)?;
        let mut downloads = self.downloads.borrow_mut();
        let downloads = downloads.get_or_insert_with(|| Downloads::new(&opened.downloads));
        let waker = opened.waker.clone();
        let wakes: Rc<dyn Fn()> = Rc::new(move || {
            if let Some(waker) = &waker {
                waker();
            }
        });
        let view = View::open(&opened.address, &store, downloads, &wakes);
        Ok(Page::with(view.ok_or_else(not_started)?))
    }

    pub(super) fn clear(&self, profile: &Profile, what: Clear) {
        let what = match what {
            Clear::Cookies => Clears::Cookies,
            Clear::Cache => Clears::Cache,
            Clear::All => Clears::All,
        };
        let stores = self.stores.borrow();
        let there = stores.get(profile).and_then(Keeps::store);
        let there = there.or_else(|| match profile {
            Profile::Kept(_, number) => Store::kept(number.to_be_bytes()).map(Rc::new),
            Profile::Incognito(_) => None,
        });
        if let Some(store) = there {
            store.clear(what);
        }
    }

    pub(super) fn forget(&self, server: &Path) -> io::Result<()> {
        let of = |profile: &Profile| match profile {
            Profile::Kept(folder, _) => folder.starts_with(server),
            Profile::Incognito(_) => false,
        };
        // What a tab has open still is at least emptied.
        for (_, keeps) in self
            .stores
            .borrow_mut()
            .extract_if(|profile, _| of(profile))
        {
            if let Some(store) = keeps.store() {
                store.clear(Clears::All);
            }
        }
        let all = match std::fs::read_dir(server) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            all => all?,
        };
        for profile in all {
            let name = profile?.file_name();
            if let Some(number) =
                { name.to_str() }.and_then(|name| u128::from_str_radix(name, 16).ok())
            {
                Store::forget(number.to_be_bytes());
            }
        }
        remove(server)
    }
}

struct Page {
    slot: NativeView,
    is_placed: Cell<bool>,
    view: Rc<View>,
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
    fn with(view: View) -> Rc<dyn Tab> {
        Rc::new(Self {
            slot: NativeView::new(),
            is_placed: Cell::new(false),
            view: Rc::new(view),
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
        Ok(self.is_placed.get())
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
        }
    }

    fn news(&self) -> Vec<News> {
        self.view.news().into_iter().map(news).collect()
    }
}

fn news(said: Said) -> News {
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
        Said::Popup(view) => News::Popup(Page::with(view)),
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
    }
}
