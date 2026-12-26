//! The pages an agent showed (`html_render`): where they stand, and which is open large over the
//! window. This computer draws them ([`super::own_page`]).

use talia_native_client::html::{self, Page};

use super::{Main, PaneId};
use super::{live_html, own_page};

/// The least and the most the large view draws a page at, in percent, and the step between.
pub const ZOOM: (u32, u32, u32) = (50, 200, 25);

/// How wide a page is laid out to fill `card` points when drawn at `zoom` percent.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "a window's width"
)]
pub fn zoomed_width(card: f32, zoom: u32) -> u32 {
    #[expect(clippy::cast_precision_loss, reason = "a small percentage")]
    let width = card * 100.0 / zoom.max(1) as f32;
    (width.round().max(0.0) as u32).clamp(html::WIDTHS.0, html::WIDTHS.1)
}

/// What an app of an MCP server is drawn for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Size {
    pub width: u32,
    pub scale: u32,
    pub dark: bool,
    /// The colour it stands on, as `0xrrggbb`.
    pub background: u32,
}

impl Size {
    /// The colour it stands on.
    #[must_use]
    pub fn ground(&self) -> [u8; 3] {
        let [_, red, green, blue] = self.background.to_be_bytes();
        [red, green, blue]
    }
}

/// Where in a pane a page is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    Conversation,
    Side,
    Dialog,
    /// A file of the project in its tab.
    File,
}

/// One place on the screen that shows pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Spot {
    pub pane: PaneId,
    pub place: Place,
}

pub struct State {
    zoom: u32,
    large: Option<(Page, PaneId, Option<String>)>,
    /// The apps of MCP servers that run.
    pub live: live_html::State,
    pub own: own_page::State,
    /// Another one whenever what a row shows has changed.
    pub version: u64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            zoom: 100,
            large: None,
            live: live_html::State::default(),
            own: own_page::State::default(),
            version: 0,
        }
    }
}

impl Main {
    fn thread_in(&self, pane: PaneId) -> Option<String> {
        self.pane_ref(pane)?.thread().map(str::to_owned)
    }

    /// The press of "Try again".
    pub fn retry_page(&mut self, attachment: &str) {
        self.html.own.try_again(attachment);
        self.html.version += 1;
    }

    /// How large the enlarged page is drawn, in percent.
    #[must_use]
    pub fn page_zoom(&self) -> u32 {
        self.html.zoom
    }

    /// One of the zoom buttons of the large view (`HtmlRenderDialog`): the page is laid out
    /// narrower or wider and drawn larger or smaller. `to` is a percentage.
    pub fn zoom_page(&mut self, to: u32) {
        let to = to.clamp(ZOOM.0, ZOOM.1);
        if to != self.html.zoom && self.enlarged_page().is_some() {
            self.html.zoom = to;
            self.html.version += 1;
        }
    }

    pub fn enlarge_page(&mut self, pane: PaneId, page: Page) {
        self.html.zoom = 100;
        let thread = self.thread_in(pane);
        self.html.large = Some((page, pane, thread));
    }

    /// The page that is open over the window, while its pane shows the same thread.
    #[must_use]
    pub fn enlarged_page(&self) -> Option<(&Page, PaneId)> {
        let (page, pane, thread) = self.html.large.as_ref()?;
        (self.thread_in(*pane) == *thread).then_some((page, *pane))
    }

    pub fn close_page_dialog(&mut self) {
        let Some((page, pane, _)) = self.html.large.take() else {
            return;
        };
        let place = Place::Dialog;
        self.drop_own_page(Spot { pane, place }, &page.attachment);
    }
}
