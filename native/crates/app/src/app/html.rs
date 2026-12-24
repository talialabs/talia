//! The pictures the server makes of the pages an agent showed (`html_render`): which are asked for,
//! which are here and which page is enlarged. They stand for the pages this computer does not draw
//! itself (`super::own_page`).
//!
//! A long page is several pictures, one under another ([`html::STRIP`]). A picture is kept by what
//! it shows (page, width, scale, theme, strip), so two places that show a page the same way share
//! it and two that show it differently each have their own. Only what is on the screen, and the
//! picture above and below it, is asked for, and what is off the screen is dropped beyond
//! [`BUDGET`].

use std::collections::{HashMap, HashSet, VecDeque};

use rune::Pixels;
use talia_native_client::Refusal;
use talia_native_client::attached::{Decoded, File, Source};
use talia_native_client::connection::State as Connection;
use talia_native_client::html::{self, Page, Why};

use super::conversation::decode;
use super::{Main, PaneId};
use super::{live_html, own_page};

/// How many pictures are asked for at once. The server draws one at a time for readers and refuses
/// more than eight calls.
const AT_ONCE: usize = 2;
/// The longest side of a picture the server makes, a strip at a scale of two.
const LARGEST: u32 = 8192;
/// How many bytes of pictures are kept. What is on the screen, and next to it, is kept whatever it
/// takes: it would be asked for again at once.
const BUDGET: usize = 384 * 1024 * 1024;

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

/// What a picture was made for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Size {
    pub width: u32,
    pub scale: u32,
    pub dark: bool,
    /// The colour it stands on, as `0xrrggbb`.
    pub background: u32,
}

#[derive(Clone)]
pub struct Drawn {
    pub pixels: Pixels,
    /// In pixels.
    pub size: (u32, u32),
}

/// Where in a pane a page is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Place {
    Conversation,
    Side,
    Dialog,
}

/// One place on the screen that shows pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Spot {
    pub pane: PaneId,
    pub place: Place,
}

/// One page as one spot shows it.
struct View {
    /// What the pane showed then.
    thread: Option<String>,
    page: Page,
    /// How wide it is here; none before it was laid out.
    size: Option<Size>,
    /// The last size whose first picture came, shown while another one is drawn.
    shown: Option<Size>,
    /// The strips that are on the screen.
    visible: HashSet<u32>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    attachment: String,
    size: Size,
    strip: u32,
}

enum Picture {
    Waiting,
    Asking,
    Here(Drawn),
    Failed(Why),
}

struct Kept {
    picture: Picture,
    /// When it came or was last looked at.
    used: u64,
}

/// One picture of a page, as it stands in a spot.
pub struct Strip<'a> {
    pub drawn: Option<&'a Drawn>,
    pub failed: Option<&'a Why>,
    /// Its height in CSS pixels, once the page's is known.
    pub height: Option<u32>,
}

/// A page as a spot shows it.
pub struct Stack<'a> {
    /// The width the pictures are wanted in.
    pub width: u32,
    pub strips: Vec<Strip<'a>>,
    /// The page goes on below the last strip.
    pub cut: bool,
}

pub struct State {
    zoom: u32,
    pictures: HashMap<Key, Kept>,
    /// The whole page's height in CSS pixels.
    heights: HashMap<(String, Size), u32>,
    views: HashMap<(Spot, String), View>,
    queue: VecDeque<Key>,
    asking: usize,
    clock: u64,
    large: Option<(Page, PaneId, Option<String>)>,
    /// The pages that run.
    pub live: live_html::State,
    /// The pages drawn on this computer.
    pub own: own_page::State,
    /// [`BUDGET`], which a test makes small.
    pub budget: usize,
    /// Another one whenever what a row shows has changed.
    pub version: u64,
}

impl Default for State {
    fn default() -> Self {
        Self {
            pictures: HashMap::new(),
            heights: HashMap::new(),
            views: HashMap::new(),
            queue: VecDeque::new(),
            asking: 0,
            clock: 0,
            large: None,
            live: live_html::State::default(),
            own: own_page::State::default(),
            zoom: 100,
            budget: BUDGET,
            version: 0,
        }
    }
}

impl View {
    /// The strips to have now: those on the screen and their neighbours, and the first one alone
    /// until it has told how long the page is.
    fn wanted(&self, height: Option<u32>) -> Vec<u32> {
        if self.visible.is_empty() {
            return Vec::new();
        }
        let Some(count) = height.map(html::strips) else {
            return vec![0];
        };
        let near = |strip: &u32| {
            let around = strip.saturating_sub(1)..=strip.saturating_add(1);
            self.visible.iter().any(|seen| around.contains(seen))
        };
        (0..count).filter(near).collect()
    }
}

impl State {
    fn height(&self, attachment: &str, size: Size) -> Option<u32> {
        self.heights.get(&(attachment.to_owned(), size)).copied()
    }

    fn picture(&self, attachment: &str, size: Size, strip: u32) -> Option<&Picture> {
        let key = Key {
            attachment: attachment.to_owned(),
            size,
            strip,
        };
        self.pictures.get(&key).map(|kept| &kept.picture)
    }

    /// What it takes to run the page of a spot: its still picture is there, in the size wanted,
    /// some of it is on the screen, and it is not too tall.
    #[must_use]
    pub(crate) fn runnable(&self, spot: Spot, attachment: &str) -> Option<(Page, Size, u32)> {
        let view = self.views.get(&(spot, attachment.to_owned()))?;
        let size = view.size?;
        let height = self.height(attachment, size)?;
        let drawn = matches!(self.picture(attachment, size, 0), Some(Picture::Here(_)));
        (drawn && !view.visible.is_empty() && height <= html::LIVE_HEIGHT)
            .then(|| (view.page.clone(), size, height))
    }

    /// Whether a spot still shows a page, on the screen and in this size.
    pub(super) fn still_shows(&self, spot: Spot, attachment: &str, size: Size) -> bool {
        let view = self.views.get(&(spot, attachment.to_owned()));
        view.is_some_and(|view| view.size == Some(size) && !view.visible.is_empty())
    }

    /// How many strips of a page in a spot count as on the screen.
    #[must_use]
    pub fn seen_strips(&self, spot: Spot, attachment: &str) -> usize {
        let view = self.views.get(&(spot, attachment.to_owned()));
        view.map_or(0, |view| view.visible.len())
    }

    /// None before the spot has said anything of the page.
    #[must_use]
    pub fn stack(&self, spot: Spot, attachment: &str) -> Option<Stack<'_>> {
        let view = self.views.get(&(spot, attachment.to_owned()))?;
        let size = view.size?;
        let height = self
            .height(attachment, size)
            .or_else(|| self.height(attachment, view.shown?));
        let count = height.map_or(1, html::strips);
        let strips = (0..count)
            .map(|strip| {
                let drawn = |size| match self.picture(attachment, size, strip) {
                    Some(Picture::Here(drawn)) => Some(drawn),
                    _ => None,
                };
                let failed = match self.picture(attachment, size, strip) {
                    Some(Picture::Failed(why)) => Some(why),
                    _ => None,
                };
                Strip {
                    drawn: drawn(size).or_else(|| drawn(view.shown?)),
                    failed,
                    height: height.map(|height| {
                        height
                            .saturating_sub(strip * html::STRIP)
                            .clamp(1, html::STRIP)
                    }),
                }
            })
            .collect();
        Some(Stack {
            width: size.width,
            strips,
            cut: height.is_some_and(|height| height > count * html::STRIP),
        })
    }

    fn wants(&self, key: &Key) -> Option<&Page> {
        let height = self.height(&key.attachment, key.size);
        let mut views = self.views.values();
        views
            .find(|view| {
                view.page.attachment == key.attachment
                    && view.size == Some(key.size)
                    && view.wanted(height).contains(&key.strip)
            })
            .map(|view| &view.page)
    }

    /// Drops the pictures of a page in one size, unless some spot still shows it so. One that is
    /// on its way stays, so that it is not asked for twice. With `kept`, pictures that are here
    /// stay too.
    fn forget(&mut self, attachment: &str, size: Size, kept: bool) {
        let used = self.views.values().any(|view| {
            view.page.attachment == attachment
                && (view.size == Some(size) || view.shown == Some(size))
        });
        if used {
            return;
        }
        self.pictures.retain(|key, one| {
            key.attachment != attachment
                || key.size != size
                || match one.picture {
                    Picture::Asking => true,
                    Picture::Here(_) => kept,
                    Picture::Waiting | Picture::Failed(_) => false,
                }
        });
    }

    fn evict(&mut self, newest: &Key) {
        let bytes = |one: &Kept| match &one.picture {
            Picture::Here(drawn) => drawn.size.0 as usize * drawn.size.1 as usize * 4,
            _ => 0,
        };
        let mut total: usize = self.pictures.values().map(bytes).sum();
        while total > self.budget {
            let oldest = self
                .pictures
                .iter()
                .filter(|(key, one)| *key != newest && bytes(one) > 0 && self.wants(key).is_none())
                .min_by_key(|(_, one)| one.used)
                .map(|(key, _)| key.clone());
            let Some(gone) = oldest.and_then(|key| self.pictures.remove(&key)) else {
                return;
            };
            total -= bytes(&gone);
        }
    }
}

fn picture(file: &[u8]) -> Option<Decoded> {
    decode(file, LARGEST, LARGEST)
}

impl Main {
    /// A page stands in a spot, this wide.
    pub fn page_sized(&mut self, spot: Spot, page: &Page, size: Size) {
        let view = self.page_view(spot, page);
        let before = view.size.replace(size);
        if before == Some(size) {
            return;
        }
        let here = matches!(
            self.html.picture(&page.attachment, size, 0),
            Some(Picture::Here(_))
        );
        let view = self.page_view(spot, page);
        let replaced = if here { view.shown.replace(size) } else { None };
        // The size it was wanted in and never came in, and the one it no longer shows.
        for old in [before, replaced].into_iter().flatten() {
            self.html.forget(&page.attachment, old, false);
        }
        self.html.version += 1;
        self.sync_live_pages();
        self.want_pages(&page.attachment);
        self.run_page(spot, &page.attachment, false);
    }

    /// A strip of a page in a spot came onto the screen or left it.
    pub fn page_seen(&mut self, spot: Spot, page: &Page, strip: u32, on: bool) {
        let view = self.page_view(spot, page);
        if !on {
            view.visible.remove(&strip);
            self.sync_live_pages();
            return;
        }
        view.visible.insert(strip);
        if let Some(size) = view.size.or(view.shown) {
            let key = Key {
                attachment: page.attachment.clone(),
                size,
                strip,
            };
            self.html.clock += 1;
            if let Some(kept) = self.html.pictures.get_mut(&key) {
                kept.used = self.html.clock;
            }
        }
        self.want_pages(&page.attachment);
        self.run_page(spot, &page.attachment, false);
    }

    fn page_view(&mut self, spot: Spot, page: &Page) -> &mut View {
        self.prune_pages();
        let thread = self.thread_in(spot.pane);
        self.html
            .views
            .entry((spot, page.attachment.clone()))
            .or_insert_with(|| View {
                thread,
                page: page.clone(),
                size: None,
                shown: None,
                visible: HashSet::new(),
            })
    }

    fn thread_in(&self, pane: PaneId) -> Option<String> {
        self.pane_ref(pane)?.thread().map(str::to_owned)
    }

    /// Spots whose pane is gone or shows another thread by now show nothing any more.
    fn prune_pages(&mut self) {
        let gone: Vec<(Spot, String)> = self
            .html
            .views
            .iter()
            .filter(|((spot, _), view)| {
                self.pane_ref(spot.pane).is_none() || self.thread_in(spot.pane) != view.thread
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in gone {
            let Some(view) = self.html.views.remove(&key) else {
                continue;
            };
            for size in [view.size, view.shown].into_iter().flatten() {
                // Kept within the budget, for when the thread is opened again.
                self.html.forget(&key.1, size, true);
            }
        }
        self.sync_live_pages();
    }

    /// Queues what the spots of a page want and nobody has.
    fn want_pages(&mut self, attachment: &str) {
        let mut wanted = Vec::new();
        for view in self.html.views.values() {
            let Some(size) = view.size else { continue };
            if view.page.attachment != attachment {
                continue;
            }
            let strips = view.wanted(self.html.height(attachment, size));
            wanted.extend(strips.into_iter().map(|strip| Key {
                attachment: attachment.to_owned(),
                size,
                strip,
            }));
        }
        wanted.sort_unstable_by_key(|key| (key.size.width, key.strip));
        for key in wanted {
            if self.html.pictures.contains_key(&key) {
                continue;
            }
            let waiting = Kept {
                picture: Picture::Waiting,
                used: 0,
            };
            self.html.pictures.insert(key.clone(), waiting);
            self.html.queue.push_back(key);
        }
        self.ask_pages();
    }

    pub(super) fn ask_pages(&mut self) {
        // They wait: a page is asked for with the session.
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            return;
        }
        while self.html.asking < AT_ONCE {
            let Some(key) = self.html.queue.pop_front() else {
                return;
            };
            if !matches!(
                self.html.picture(&key.attachment, key.size, key.strip),
                Some(Picture::Waiting)
            ) {
                continue;
            }
            // Scrolled past or resized while it waited.
            let Some(page) = self.html.wants(&key) else {
                self.html.pictures.remove(&key);
                continue;
            };
            let size = key.size;
            let path = html::picture_path(
                page,
                size.width,
                size.scale,
                size.dark,
                size.background,
                key.strip,
            );
            if let Some(kept) = self.html.pictures.get_mut(&key) {
                kept.picture = Picture::Asking;
            }
            self.html.asking += 1;
            self.get_file(Source::Own(path), picture, move |main, file| {
                main.html.asking -= 1;
                main.page_arrived(&key, file);
                main.ask_pages();
            });
        }
    }

    fn page_arrived(&mut self, key: &Key, file: Result<File, Refusal>) {
        let mut moves = false;
        let (picture, height) = match file {
            Ok(File {
                bytes,
                decoded: Some(decoded),
            }) => {
                let (width, height) = decoded.size;
                let drawn = Drawn {
                    pixels: Pixels::from_rgba(width, height, decoded.rgba),
                    size: (width, height),
                };
                moves = html::moves(&bytes);
                let whole = html::page_height(&bytes)
                    .unwrap_or(key.strip * html::STRIP + height / key.size.scale.max(1));
                (Picture::Here(drawn), Some(whole))
            }
            // An answer that is no picture, such as a half one.
            Ok(_) => (Picture::Failed(Why::Failed), None),
            Err(refusal) => match html::why(&refusal.text) {
                // Not an error: the strips before this one are the whole page.
                Why::Ended => {
                    self.page_ended(key);
                    return;
                }
                why => (Picture::Failed(why), None),
            },
        };
        let Some(kept) = self.html.pictures.get_mut(key) else {
            return;
        };
        self.html.clock += 1;
        *kept = Kept {
            picture,
            used: self.html.clock,
        };
        self.html.version += 1;
        if let Some(height) = height {
            let of = (key.attachment.clone(), key.size);
            self.html.heights.insert(of, height);
        }
        if height.is_some() && key.strip == 0 {
            let mut replaced = Vec::new();
            for view in self.html.views.values_mut() {
                if view.page.attachment == key.attachment && view.size == Some(key.size) {
                    let strips = html::strips(height.unwrap_or(0));
                    view.visible.retain(|strip| *strip < strips);
                    replaced.extend(view.shown.replace(key.size));
                }
            }
            for old in replaced {
                if old != key.size {
                    self.html.forget(&key.attachment, old, false);
                }
            }
        }
        if key.strip == 0 && height.is_some() {
            self.html.live.moves(&key.attachment, key.size, moves);
            let spots: Vec<Spot> = self
                .html
                .views
                .iter()
                .filter(|(_, view)| view.page.attachment == key.attachment)
                .map(|((spot, _), _)| *spot)
                .collect();
            for spot in spots {
                self.run_page(spot, &key.attachment, false);
            }
        }
        // Another size was asked for while this one was on its way.
        self.html.forget(&key.attachment, key.size, false);
        self.want_pages(&key.attachment);
        self.html.evict(key);
    }

    /// The page came back shorter than it was, and ends where `key`'s strip would begin.
    fn page_ended(&mut self, key: &Key) {
        let end = key.strip * html::STRIP;
        self.html.pictures.remove(key);
        let of = (key.attachment.clone(), key.size);
        let height = self.html.heights.entry(of).or_insert(end);
        *height = (*height).min(end);
        for view in self.html.views.values_mut() {
            if view.page.attachment == key.attachment && view.size == Some(key.size) {
                view.visible.retain(|strip| *strip < key.strip);
            }
        }
        self.html.version += 1;
        self.want_pages(&key.attachment);
    }

    /// The element of a strip is not there any more. Rune says nothing of visibility then.
    pub fn page_gone(&mut self, spot: Spot, attachment: &str, strip: u32) {
        if let Some(view) = self.html.views.get_mut(&(spot, attachment.to_owned())) {
            view.visible.remove(&strip);
        }
        self.sync_live_pages();
    }

    /// The press of "Try again".
    pub fn retry_page(&mut self, spot: Spot, attachment: &str, strip: u32) {
        self.html.own.try_again(attachment);
        let view = self.html.views.get(&(spot, attachment.to_owned()));
        let Some(size) = view.and_then(|view| view.size) else {
            return;
        };
        self.html.pictures.remove(&Key {
            attachment: attachment.to_owned(),
            size,
            strip,
        });
        self.html.version += 1;
        self.want_pages(attachment);
    }

    /// How large the enlarged page is drawn, in percent.
    #[must_use]
    pub fn page_zoom(&self) -> u32 {
        self.html.zoom
    }

    /// One of the zoom buttons of the large view (`HtmlRenderDialog`): the page is laid out
    /// narrower or wider and drawn larger or smaller. `card` is how wide the view is, and `to`
    /// a percentage.
    pub fn zoom_page(&mut self, to: u32, card: f32) {
        let to = to.clamp(ZOOM.0, ZOOM.1);
        if to == self.html.zoom {
            return;
        }
        let Some((page, pane)) = self.enlarged_page() else {
            return;
        };
        let (page, spot) = (
            page.clone(),
            Spot {
                pane,
                place: Place::Dialog,
            },
        );
        self.html.zoom = to;
        self.html.version += 1;
        let view = self.html.views.get(&(spot, page.attachment.clone()));
        if let Some(mut size) = view.and_then(|view| view.size) {
            size.width = zoomed_width(card, to);
            if to > 100 {
                size.scale = 2;
            }
            self.page_sized(spot, &page, size);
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
        let spot = Spot {
            pane,
            place: Place::Dialog,
        };
        self.drop_own_page(spot, &page.attachment);
        let Some(view) = self.html.views.remove(&(spot, page.attachment.clone())) else {
            return;
        };
        // Large: kept only while it is open.
        for size in [view.size, view.shown].into_iter().flatten() {
            self.html.forget(&page.attachment, size, false);
        }
        self.sync_live_pages();
    }
}
