//! The web engine of this computer, for what is a web page and not an answer: an HTML file of the
//! project in its tab. On a Mac it is the system's own (`WKWebView`), which stands in the window at
//! the place the layout has for it ([`NativeView`]). Nothing runs on the server and no browser is
//! started.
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

pub(crate) const WAKE: WakeKey = WakeKey::new(262);

/// A page that runs. Dropping it ends it.
pub trait Web: Debug {
    /// Goes to another address.
    fn show(&self, address: &str);
    /// Loads what it is at anew; where the person has scrolled to stays.
    fn reload(&self);
    /// Does what had to wait for the window. False while it waits still, and then it is to be asked
    /// again soon.
    ///
    /// # Errors
    /// In words, when this computer cannot run the page.
    fn tend(&self) -> Result<bool, String>;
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
    #[cfg(not(target_os = "macos"))]
    None
}

/// A link that leads out of the page's folder is asked for as a window of its own. The engine asks
/// for one only after a press of the person's, and it is their browser that opens it: the preview
/// stays at the file. Frames within the page are not touched.
#[cfg(any(target_os = "macos", test))]
const LEAVES: &str = r"addEventListener('click', event => {
  const link = event.composedPath().find(one => one instanceof Element && one.matches('a[href], area[href]'));
  if (!link) return;
  const to = new URL(link.getAttribute('href'), document.baseURI);
  if (!/^https?:$/.test(to.protocol)) return;
  const base = location.origin + location.pathname.split('/').slice(0, 2).join('/') + '/';
  if (!to.href.startsWith(base)) link.setAttribute('target', '_blank');
}, true);";

/// Whether the person's browser may be given this address.
#[cfg(any(target_os = "macos", test))]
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

    use super::{Engine, LEAVES, Web, is_web};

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
                let _ = view.reload();
            }
        }

        fn tend(&self) -> Result<bool, String> {
            if self.view.borrow().is_some() {
                return Ok(true);
            }
            if !self.slot.in_window() {
                return Ok(false);
            }
            let view = self.start().map_err(|error| error.to_string())?;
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
    }
}
