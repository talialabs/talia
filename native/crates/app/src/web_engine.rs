//! The web engine of this computer, for what is a web page and not an answer: an HTML file of the
//! project in its tab, an app of an MCP server ([`mcp`]), and a browser's tab ([`tab`]). It is the
//! system's own: on a Mac `WKWebView`, which stands in the window at the place the layout has for it
//! ([`rune::NativeView`]), and on Linux WebKitGTK (`linux.rs`). Nothing runs on the server and no
//! browser is started.
//!
//! Only the app itself is given a [`machine`]; a picture, a test and a system without one draw such
//! a file as the pages agents show ([`crate::page`]).
//!
//! A file's page and an app are got from this machine's own address (`media_relay.rs`) and may ask
//! the internet, as in a browser. They have no session of talia's, nothing of them is kept, and they
//! are given neither camera nor microphone nor place.

use std::fmt::Debug;
use std::io;
use std::path::Path;
use std::rc::Rc;

use rune::{El, WakeKey, Waker};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod mac_tabs;
pub mod mcp;
pub mod scripted;
pub mod tab;

/// The element that holds the page.
pub(crate) const KEY: &str = "file-page-web";
pub(crate) const WAKE: WakeKey = WakeKey::new(262);

/// Why a page runs no more.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Lost {
    /// This computer cannot run any.
    Engine(String),
    /// This one ended.
    Page(String),
}

/// A page that runs. Dropping it ends it.
pub trait Web: Debug {
    /// Goes to another address.
    fn show(&self, address: &str);
    /// Loads what it is at anew; where the person has scrolled to stays. A page that went to another
    /// site is back at its address.
    fn reload(&self);
    /// Does what had to wait for the window. False while it waits still, and then it is to be asked
    /// again soon.
    ///
    /// # Errors
    /// When it does not run, or not any more.
    fn tend(&self) -> Result<bool, Lost>;
    /// Whether it is to be drawn anew. What changes in the page itself is not meant.
    fn turned(&self) -> bool {
        false
    }
    /// Whether it is hidden: nothing is heard of it then, and what sounded goes on afterwards. It may be told
    /// the same again.
    fn quiet(&self, _is: bool) {}
    /// What an MCP app and its script said since.
    fn said(&self) -> Vec<mcp::Said> {
        Vec::new()
    }
    /// Has an MCP app hear something: [`mcp::tells`] or [`mcp::copied`].
    fn hears(&self, _script: String) {}
    /// The theme changed: what an MCP app stands on.
    fn ground(&self, _colour: [u8; 3]) {}
    /// What the person copied in it, once, where the engine does not reach the clipboard itself.
    fn copied(&self) -> Option<String> {
        None
    }
    /// The addresses it wants opened in the person's browser, once each.
    fn links(&self) -> Vec<String>;
    /// Puts it at `place`.
    fn draw(&self, place: El) -> El;
}

pub trait Engine {
    fn open(&self, address: &str, waker: Option<Waker>) -> Rc<dyn Web>;
    /// Runs an MCP app, which goes nowhere from its document and opens nothing.
    fn run(&self, app: mcp::Opened) -> Rc<dyn Web>;
    /// Whether it can run a browser's tab, as far as that is known.
    fn tabs(&self) -> tab::Tabs {
        tab::Tabs::Run
    }
    /// Finds that out, unless it is known already or being found out. With `again` it is tried again
    /// where it could not. `waker` is called once it is known.
    fn tries_tabs(&self, _again: bool, _waker: Option<Waker>) {}
    /// Opens a browser's tab, once [`Engine::tabs`] says that they run.
    ///
    /// # Errors
    /// When this engine has none.
    fn browse(&self, _opened: tab::Opened) -> Result<Rc<dyn tab::Tab>, Lost> {
        Err(Lost::Engine(
            "This computer's web engine has no tabs.".to_owned(),
        ))
    }
    /// Whether its tabs can be given a door to this address, which is one of `localhost` of another
    /// computer ([`tab::News::Local`]).
    fn takes_door_to(&self, _address: &str) -> bool {
        false
    }
    /// Throws away what a profile keeps, also where none of its tabs runs.
    fn clear(&self, _profile: &tab::Profile, _what: tab::Clear) {}
    /// Whether a profile lasts longer than the app runs.
    fn keeps_profiles(&self) -> bool {
        true
    }
    /// Whether a cookie can have no name.
    fn takes_nameless(&self) -> bool {
        true
    }
    /// Puts cookies into a profile that is kept, also where none of its tabs runs, and answers once
    /// they are on the disk. An answer that is dropped says that the profile could not be opened.
    fn import(&self, _import: tab::Import) {}
    /// Throws away all that is kept of the profiles in this folder, which is one server's
    /// ([`tab::Profile::folder_of`]), and the folder.
    ///
    /// # Errors
    /// When something of it is still there.
    fn forget(&self, server: &Path) -> io::Result<()> {
        tab::remove(server)
    }
    /// At the start of the app: what is left in here of servers that were removed before.
    fn sweep(&self, _profiles: &Path) {}
}

/// The system's, where there is one.
#[must_use]
pub fn machine() -> Option<Rc<dyn Engine>> {
    #[cfg(target_os = "macos")]
    return Some(Rc::new(system::System::default()));
    #[cfg(target_os = "linux")]
    return linux::System::here();
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    None
}

/// A link that leads out of the page's folder is asked for as a window of its own. The engine asks
/// for one only after a press of the person's, and it is their browser that opens it: the preview
/// stays at the file. Frames within the page are not touched.
const LEAVES: &str = include_str!("web_engine/leaves.js");

/// The page's folder: this machine, its port and the secret of `media_relay.rs`.
#[cfg(any(target_os = "macos", target_os = "linux", test))]
fn folder(address: &str) -> &str {
    let end = address.match_indices('/').nth(3);
    end.map_or(address, |(at, _)| &address[..=at])
}

/// Whether the person's browser may be given this address.
pub(crate) fn is_web(address: &str) -> bool {
    ["http://", "https://"]
        .iter()
        .any(|scheme| address.starts_with(scheme))
}

#[cfg(target_os = "macos")]
mod system {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use rune::{El, NativeView, Waker};
    use wry::{NewWindowResponse, PageLoadEvent, PermissionResponse, WebView, WebViewBuilder};

    use super::mcp::{Heard, Opened, Said, script};
    use super::{Engine, LEAVES, Lost, Web, folder, is_web, mac_tabs, tab};

    #[derive(Default)]
    pub(super) struct System {
        browsers: mac_tabs::Browsers,
    }

    /// How often a page's corners are looked at before they are left as they are.
    const LOOKS: u8 = 20;

    /// Whether the round corners of the place are where they belong, or will not come there.
    pub(super) fn has_corners(place: &NativeView, looks: &Cell<u8>) -> bool {
        let is_done = wry::tab::turns_corners(place);
        looks.set(looks.get().saturating_add(1));
        is_done || looks.get() > LOOKS
    }

    struct Page {
        slot: NativeView,
        /// Made once the slot is in a window.
        view: RefCell<Option<WebView>>,
        looks: Cell<u8>,
        is_quiet: Cell<bool>,
        address: RefCell<String>,
        links: Rc<RefCell<Vec<String>>>,
        /// When it is an MCP app.
        app: Option<App>,
        waker: Option<Waker>,
    }

    struct App {
        copies: bool,
        ground: Cell<[u8; 3]>,
        heard: Rc<RefCell<Heard>>,
    }

    impl std::fmt::Debug for Page {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Page")
                .field("slot", &self.slot)
                .field("runs", &self.view.borrow().is_some())
                .finish_non_exhaustive()
        }
    }

    impl Engine for System {
        fn open(&self, address: &str, waker: Option<Waker>) -> Rc<dyn Web> {
            Rc::new(Page {
                slot: NativeView::new(),
                view: RefCell::new(None),
                looks: Cell::new(0),
                is_quiet: Cell::new(false),
                address: RefCell::new(address.to_owned()),
                links: Rc::default(),
                app: None,
                waker,
            })
        }

        fn run(&self, app: Opened) -> Rc<dyn Web> {
            Rc::new(Page {
                slot: NativeView::new(),
                view: RefCell::new(None),
                looks: Cell::new(0),
                is_quiet: Cell::new(false),
                address: RefCell::new(app.address),
                links: Rc::default(),
                app: Some(App {
                    copies: app.copies,
                    ground: Cell::new(app.ground),
                    heard: Rc::default(),
                }),
                waker: app.waker,
            })
        }

        fn browse(&self, opened: tab::Opened) -> Result<Rc<dyn tab::Tab>, Lost> {
            self.browsers.open(&opened)
        }

        fn takes_door_to(&self, address: &str) -> bool {
            mac_tabs::takes_door_to(address)
        }

        fn clear(&self, profile: &tab::Profile, what: tab::Clear) {
            self.browsers.clear(profile, what);
        }

        fn keeps_profiles(&self) -> bool {
            wry::tab::Store::is_kept()
        }

        fn takes_nameless(&self) -> bool {
            false
        }

        fn import(&self, import: tab::Import) {
            self.browsers.import(import);
        }

        fn forget(&self, server: &std::path::Path) -> std::io::Result<()> {
            self.browsers.forget(server)
        }

        fn sweep(&self, profiles: &std::path::Path) {
            mac_tabs::sweep(profiles);
        }
    }

    impl Page {
        fn start(&self) -> Result<WebView, wry::Error> {
            let (links, waker) = (Rc::clone(&self.links), self.waker.clone());
            if let Some(app) = &self.app {
                let (script, secret) = script(app.copies);
                *app.heard.borrow_mut() = Heard::new(secret);
                let heard = Rc::clone(&app.heard);
                let (left, has_page) = (Rc::clone(&app.heard), Cell::new(false));
                let wakes = waker.clone();
                let [red, green, blue] = app.ground.get();
                return WebViewBuilder::new()
                    .with_url(self.address.borrow().as_str())
                    .with_incognito(true)
                    .with_autoplay(false)
                    .with_devtools(false)
                    .with_focused(false)
                    .with_accept_first_mouse(true)
                    .with_background_color((red, green, blue, 255))
                    .with_initialization_script_for_main_only(script, true)
                    .with_permission_handler(|_| PermissionResponse::Deny)
                    .with_new_window_req_handler(|_, _| NewWindowResponse::Deny)
                    .with_download_started_handler(|_, _| false)
                    .with_on_page_load_handler(move |event, _| {
                        if matches!(event, PageLoadEvent::Started) && has_page.replace(true) {
                            left.borrow_mut().left();
                            if let Some(waker) = &wakes {
                                waker();
                            }
                        }
                    })
                    .with_ipc_handler(move |said| {
                        heard.borrow_mut().hear(said.body());
                        if let Some(waker) = &waker {
                            waker();
                        }
                    })
                    .build_as_child(&self.slot);
            }
            WebViewBuilder::new()
                .with_url(self.address.borrow().as_str())
                .with_incognito(true)
                .with_autoplay(false)
                .with_devtools(false)
                .with_focused(false)
                .with_accept_first_mouse(true)
                .with_back_forward_navigation_gestures(true)
                .with_initialization_script_for_main_only(LEAVES, true)
                .with_permission_handler(|_| PermissionResponse::Deny)
                .with_new_window_req_handler(move |address, _| {
                    if is_web(&address) {
                        links.borrow_mut().push(address);
                        if let Some(waker) = &waker {
                            waker();
                        }
                    }
                    NewWindowResponse::Deny
                })
                .build_as_child(&self.slot)
        }
    }

    impl Web for Page {
        fn show(&self, address: &str) {
            address.clone_into(&mut self.address.borrow_mut());
            if let Some(view) = &*self.view.borrow() {
                // It fails only for an address that is none.
                let _ = view.load_url(address);
            }
        }

        fn reload(&self) {
            if let Some(view) = &*self.view.borrow() {
                let address = self.address.borrow();
                let is_here = view.url().is_ok_and(|at| at.starts_with(folder(&address)));
                let _ = if is_here {
                    view.reload()
                } else {
                    view.load_url(&address)
                };
            }
        }

        fn tend(&self) -> Result<bool, Lost> {
            let app = self.app.as_ref();
            if app.is_some_and(|app| app.heard.borrow().is_flooded()) {
                self.view.take();
                return Err(Lost::Page("The app said too much at once.".to_owned()));
            }
            if self.view.borrow().is_some() {
                return Ok(has_corners(&self.slot, &self.looks));
            }
            if !self.slot.in_window() {
                return Ok(false);
            }
            let view = self
                .start()
                .map_err(|error| Lost::Engine(error.to_string()))?;
            if self.is_quiet.get() {
                view.suspend_media(true);
            }
            *self.view.borrow_mut() = Some(view);
            Ok(has_corners(&self.slot, &self.looks))
        }

        fn quiet(&self, is: bool) {
            if self.is_quiet.replace(is) != is
                && let Some(view) = &*self.view.borrow()
            {
                view.suspend_media(is);
            }
        }

        fn said(&self) -> Vec<Said> {
            let app = self.app.as_ref();
            app.map(|app| app.heard.borrow_mut().take())
                .unwrap_or_default()
        }

        fn hears(&self, script: String) {
            if let Some(view) = &*self.view.borrow() {
                let _ = view.evaluate_script(&script);
            }
        }

        fn ground(&self, colour: [u8; 3]) {
            let Some(app) = &self.app else { return };
            if app.ground.replace(colour) != colour
                && let Some(view) = &*self.view.borrow()
            {
                let [red, green, blue] = colour;
                let _ = view.set_background_color((red, green, blue, 255));
            }
        }

        fn links(&self) -> Vec<String> {
            self.links.take()
        }

        fn draw(&self, place: El) -> El {
            place.native_view(&self.slot)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_web_address_goes_to_the_browser() {
        assert!(is_web("https://example.com/") && is_web("http://example.com/"));
        for address in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "talia://open",
            "",
        ] {
            assert!(!is_web(address), "{address}");
        }
        assert!(LEAVES.contains("_blank"));
        let at = "http://127.0.0.1:8/ab12/a/index.html";
        assert_eq!(folder(at), "http://127.0.0.1:8/ab12/");
    }
}
