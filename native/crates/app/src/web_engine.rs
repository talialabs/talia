//! The web engine of this computer, for what is a web page and not an answer: an HTML file of the
//! project in its tab. It is the system's own: on a Mac `WKWebView`, which stands in the window at the
//! place the layout has for it ([`rune::NativeView`]), and on Linux WebKitGTK (`linux.rs`). Nothing
//! runs on the server and no browser is started.
//!
//! Only the app itself is given a [`machine`]; a picture, a test and a system without one draw such
//! a file as the pages agents show ([`crate::page`]).
//!
//! A page is got from this machine's own address (`media_relay.rs`) and may ask the internet, as in
//! a browser. It has no session of talia's, nothing of it is kept, and it is given neither camera nor
//! microphone nor place.

use std::fmt::Debug;
use std::rc::Rc;

use rune::{El, WakeKey, Waker};

#[cfg(target_os = "linux")]
mod linux;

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
}

/// The system's, where there is one.
#[must_use]
pub fn machine() -> Option<Rc<dyn Engine>> {
    #[cfg(target_os = "macos")]
    return Some(Rc::new(system::System));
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
fn is_web(address: &str) -> bool {
    ["http://", "https://"]
        .iter()
        .any(|scheme| address.starts_with(scheme))
}

#[cfg(target_os = "macos")]
mod system {
    use std::cell::RefCell;
    use std::rc::Rc;

    use rune::{El, NativeView, Waker};
    use wry::{NewWindowResponse, PermissionResponse, WebView, WebViewBuilder};

    use super::{Engine, LEAVES, Lost, Web, folder, is_web};

    pub(super) struct System;

    struct Page {
        slot: NativeView,
        /// Made once the slot is in a window.
        view: RefCell<Option<WebView>>,
        address: RefCell<String>,
        links: Rc<RefCell<Vec<String>>>,
        waker: Option<Waker>,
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
                address: RefCell::new(address.to_owned()),
                links: Rc::default(),
                waker,
            })
        }
    }

    impl Page {
        fn start(&self) -> Result<WebView, wry::Error> {
            let (links, waker) = (Rc::clone(&self.links), self.waker.clone());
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
            if self.view.borrow().is_some() {
                return Ok(true);
            }
            if !self.slot.in_window() {
                return Ok(false);
            }
            let view = self
                .start()
                .map_err(|error| Lost::Engine(error.to_string()))?;
            *self.view.borrow_mut() = Some(view);
            Ok(true)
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
