//! An app of an MCP server that runs: its page, in the place it has.

use rune::{El, col, el};
use talia_native_client::html::Page;

use crate::app::live_html::Live;
use crate::look::Look;

/// The key of the card of the enlarged page, which a page's scroll moves.
pub const LARGE_SCROLL: &str = "page-card";

/// How the key of a running app's page begins. What is typed there is the page's.
pub(crate) const KEYS: &str = "live-page-";

/// The key of a running app's page, which also takes the keyboard.
pub(crate) fn key_of(number: u64) -> String {
    format!("{KEYS}{number}")
}

/// The page of an app, as large as what holds it.
pub(crate) fn running(look: &Look, page: &Page, live: &Live) -> El {
    let place = el().key(key_of(live.number)).w_full().h_full();
    let place = match &live.web {
        Some(web) => web
            .draw(place)
            .role("document")
            .label(format!("{}, running", page.title)),
        None => place,
    };
    col()
        .key("running")
        .w_full()
        .h_full()
        .fill(look.panel)
        .child(place)
}
