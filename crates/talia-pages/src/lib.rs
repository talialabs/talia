//! Draws the pages agents show, for `html_preview` (a picture) and `html_render` (how tall the
//! page is at each width). Upstream starts a headless Chromium for it; talia never does: the
//! page is laid out, run and painted by `talia-native-page`, which the native app shows it with.
//!
//! An agent wrote the page and it runs scripts, so each is drawn in a process of its own
//! ([`child`]): this program again, with limited memory and time and nothing of the server's
//! environment. The page is given to it on its standard input. Nothing is fetched for a page: no
//! file of this machine, no address on it, on its networks or outside.

pub mod child;
mod fonts;
mod look;
mod service;

pub use service::{Drawer, PagesFeature, Program};
