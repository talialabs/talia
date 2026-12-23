//! The pictures of the pages an agent showed (`html_render`): which are asked for, which are here
//! and which page is enlarged. The app has no web view: the server draws the page and the app shows
//! the picture, so nothing of the page runs here.
//!
//! A picture is asked for when its row is first laid out, for that width, scale and theme, and kept
//! while the thread is open.

use std::collections::{HashMap, VecDeque};

use rune::Pixels;
use talia_native_client::Refusal;
use talia_native_client::attached::{Decoded, File, Source};
use talia_native_client::html::{self, Page, Why};

use super::Main;
use super::conversation::decode;

/// How many pictures are asked for at once. The server draws two at a time and refuses more than
/// eight.
const AT_ONCE: usize = 2;
/// The longest side of a picture the server makes, at most 4000 points at a scale of two.
const LARGEST: u32 = 8192;

/// What a picture was made for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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

/// One picture of one page, in the conversation or enlarged.
#[derive(Clone, Default)]
pub struct Shot {
    wanted: Option<(Size, Page)>,
    /// The newest that came, which stays while another size is drawn.
    pub drawn: Option<Drawn>,
    pub failed: Option<Why>,
}

type Key = (String, bool);

#[derive(Default)]
pub struct State {
    thread: Option<String>,
    shots: HashMap<Key, Shot>,
    queue: VecDeque<(Key, Size)>,
    asking: usize,
    large: Option<Page>,
    /// Another one whenever what a row shows has changed.
    pub version: u64,
}

impl State {
    #[must_use]
    pub fn shot(&self, attachment: &str, large: bool) -> Option<&Shot> {
        self.shots.get(&(attachment.to_owned(), large))
    }
}

fn picture(file: &[u8]) -> Option<Decoded> {
    decode(file, LARGEST, LARGEST)
}

impl Main {
    /// A page stands on the screen, this wide: its picture is asked for unless it is here or on
    /// its way.
    pub fn page_wanted(&mut self, page: &Page, large: bool, size: Size) {
        self.forget_other_threads_pages();
        let key = (page.attachment.clone(), large);
        let shot = self.html.shots.entry(key.clone()).or_default();
        if shot
            .wanted
            .as_ref()
            .is_some_and(|(wanted, _)| *wanted == size)
        {
            return;
        }
        shot.wanted = Some((size, page.clone()));
        shot.failed = None;
        self.html.version += 1;
        self.html.queue.push_back((key, size));
        self.ask_pages();
    }

    fn forget_other_threads_pages(&mut self) {
        let open = self.view.thread.as_deref().map(|thread| thread.id.clone());
        if self.html.thread != open {
            self.html.thread = open;
            self.html.shots.clear();
            self.html.queue.clear();
            self.html.large = None;
        }
    }

    fn ask_pages(&mut self) {
        while self.html.asking < AT_ONCE {
            let Some((key, size)) = self.html.queue.pop_front() else {
                return;
            };
            let Some((wanted, page)) = self.html.shots.get(&key).and_then(|s| s.wanted.as_ref())
            else {
                continue;
            };
            // Asked for in another size since.
            if *wanted != size {
                continue;
            }
            let path = html::picture_path(page, size.width, size.scale, size.dark, size.background);
            self.html.asking += 1;
            self.get_file(Source::Own(path), picture, move |main, file| {
                main.html.asking -= 1;
                main.page_arrived(&key, size, file);
                main.ask_pages();
            });
        }
    }

    fn page_arrived(&mut self, key: &Key, size: Size, file: Result<File, Refusal>) {
        // Another thread is open now, or another size was asked for.
        let Some(shot) = self.html.shots.get_mut(key) else {
            return;
        };
        if shot
            .wanted
            .as_ref()
            .is_none_or(|(wanted, _)| *wanted != size)
        {
            return;
        }
        match file {
            Ok(File {
                decoded: Some(decoded),
                ..
            }) => {
                let (width, height) = decoded.size;
                shot.drawn = Some(Drawn {
                    pixels: Pixels::from_rgba(width, height, decoded.rgba),
                    size: (width, height),
                });
            }
            // A server without the route can answer with its web app's page.
            Ok(_) => shot.failed = Some(Why::NoSuchRoute),
            Err(refusal) => shot.failed = Some(html::why(&refusal.text)),
        }
        self.html.version += 1;
    }

    /// The press of "Try again".
    pub fn retry_page(&mut self, attachment: &str, large: bool) {
        let key = (attachment.to_owned(), large);
        let Some(shot) = self.html.shots.get_mut(&key) else {
            return;
        };
        if let Some((size, page)) = shot.wanted.take() {
            self.page_wanted(&page, large, size);
        }
    }

    pub fn enlarge_page(&mut self, page: Page) {
        self.forget_other_threads_pages();
        self.html.large = Some(page);
    }

    /// The page that is open over the window, if it is of the open thread.
    #[must_use]
    pub fn enlarged_page(&self) -> Option<&Page> {
        let open = self.view.thread.as_deref().map(|thread| thread.id.as_str());
        (self.html.thread.as_deref() == open)
            .then_some(self.html.large.as_ref())
            .flatten()
    }

    pub fn close_page_dialog(&mut self) {
        if let Some(page) = self.html.large.take() {
            // Large: kept only while it is open.
            self.html.shots.remove(&(page.attachment, true));
        }
    }

    /// [`Main::page_arrived`] for a picture of a scene, which has no server.
    pub fn keep_page_file(&mut self, page: &Page, large: bool, size: Size, decoded: Decoded) {
        self.forget_other_threads_pages();
        let key = (page.attachment.clone(), large);
        let shot = self.html.shots.entry(key.clone()).or_default();
        shot.wanted = Some((size, page.clone()));
        let file = File {
            bytes: Vec::new().into(),
            decoded: Some(decoded),
        };
        self.page_arrived(&key, size, Ok(file));
    }
}
