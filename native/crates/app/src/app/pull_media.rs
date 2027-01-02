//! The pictures of a pull request's page: those its texts name and the changed ones of its diff.
//! What the host gives out only to a signed-in request comes through the server
//! (`ChatMarkdownAssetImage`); the rest is got where it is. What is got, how many at once and what
//! is let go is kept by [`Shelf`].

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::{Image, ImageCache, ImageLimits};
use talia_native_client::Refusal;
use talia_native_client::attached::{self, MOVED, Source};
use talia_native_client::pictures::{self, Named};
use talia_native_client::pull_media;
use talia_native_client::pull_shelf::{Miss, OnPage, Shelf};
use talia_native_client::unloaded::{FILE_GONE, FILE_REFUSED, Unloaded};

use super::viewer::{self, Entry, Origin, UNREADABLE};
use super::{App, Main};
use crate::late::{Lost, Stand};

/// The longest side of a picture as it is kept: the page is narrower.
const LONGEST: f32 = 1600.0;

/// What a picture may be: a source of many pixels is refused, and what is kept is scaled down.
fn limits() -> ImageLimits {
    ImageLimits::new()
        .with_max_side(1600)
        .with_max_pixels(1600 * 1600)
        .with_max_alloc(16 * 1024 * 1024)
        .with_max_source_side(16 * 1024)
        .with_max_source_pixels(32_000_000)
        .with_max_source_alloc(160 * 1024 * 1024)
        .with_stream_animations_over(2 * 1024 * 1024)
}

/// One picture: the page it is shown on, where it is named and for which repository it is asked.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    /// The pull request whose page shows it.
    pub page: String,
    /// The folder of the repository on the server.
    pub cwd: String,
    pub repository: String,
    /// As the text or the diff names it.
    pub source: String,
}

impl OnPage for Key {
    fn page(&self) -> &str {
        &self.page
    }
}

#[derive(Clone)]
struct Shot {
    image: Image,
    bytes: Arc<[u8]>,
}

#[derive(Default)]
pub struct State {
    shelf: Shelf<Key, Shot>,
    /// Addresses that may be a video: their type is asked before their bytes.
    unknown: HashSet<String>,
    decoding: Vec<(Key, Shot)>,
    cache: Option<ImageCache>,
    /// The pull requests whose pages were open when last looked.
    open: Vec<String>,
    /// How wide each block with pictures was laid out, also while it is out of sight: it would
    /// change its height there.
    rooms: HashMap<String, f32>,
    /// Why those did not come that could not be got, also while they are got again.
    lost: HashMap<Key, Lost>,
    /// The connection each was asked for over.
    over: HashMap<Key, u64>,
}

/// Said of one that nobody gets without a sign-in to its host, as it looks the same when it is gone.
const PRIVATE: &str = "Its host gives it only to who is signed in there, or it is gone.";

impl State {
    #[must_use]
    pub fn ready(&self, key: &Key) -> Option<(&Image, &Arc<[u8]>)> {
        self.shelf.here(key).map(|shot| (&shot.image, &shot.bytes))
    }

    #[must_use]
    pub fn missing(&self, key: &Key) -> Option<Miss> {
        self.shelf.missing(key)
    }

    pub(crate) fn lost(&self, key: &Key) -> Option<&Lost> {
        self.lost.get(key)
    }

    /// Whether the block `name` is on the screen.
    #[must_use]
    pub fn sees(&self, name: &str) -> bool {
        self.shelf.sees(name)
    }

    /// How wide the block `name` is, once it was laid out.
    #[must_use]
    pub fn room(&self, name: &str) -> Option<f32> {
        self.rooms.get(name).copied()
    }

    pub(crate) fn set_room(&mut self, name: &str, wide: f32) {
        if wide > 0.0 && self.room(name) != Some(wide) {
            self.rooms.insert(name.to_owned(), wide);
        }
    }

    /// How many blocks with pictures are on the screen.
    #[must_use]
    pub fn watched(&self) -> usize {
        self.shelf.watched()
    }

    /// What the pictures that are here take.
    #[must_use]
    pub fn held(&self) -> usize {
        self.shelf.held()
    }

    fn free(&self, gone: Vec<Shot>) {
        if let Some(cache) = &self.cache {
            for shot in gone {
                cache.evict(shot.image.id());
            }
        }
    }

    fn done(&mut self, key: &Key, outcome: Result<(Shot, usize), Miss>) {
        if !matches!(outcome, Err(Miss::Failed)) {
            self.lost.remove(key);
        }
        self.over.remove(key);
        let gone = self.shelf.done(key, outcome);
        self.free(gone);
    }
}

impl Main {
    /// The block `name` of a page is on the screen or close to it, and shows these.
    pub fn see_pull_pictures(&mut self, name: &str, keys: &[Key], unknown: &[String]) {
        self.pull_media.unknown.extend(unknown.iter().cloned());
        self.pull_media.shelf.see(name, keys);
        self.get_pull_pictures();
    }

    pub fn unsee_pull_pictures(&mut self, name: &str) {
        self.pull_media.shelf.unsee(name);
        // What found no room may fit now.
        self.get_pull_pictures();
    }

    /// Gets one that is not of a block that is watched.
    pub fn want_pull_picture(&mut self, key: &Key) {
        self.pull_media.shelf.want(key);
        self.get_pull_pictures();
    }

    /// A press on one that could not be got.
    pub fn retry_pull_picture(&mut self, key: &Key) {
        if let Some(lost) = self.pull_media.lost.get_mut(key) {
            lost.asked = true;
        }
        self.pull_media.shelf.retry(key);
        self.get_pull_pictures();
    }

    /// How it stands with one that is not here. What is no file of the server's, nor got with its
    /// sign-in, waits for no connection to it.
    pub(crate) fn pull_picture_stand(&self, key: &Key) -> Stand {
        let mut stand = self.stand_of(self.pull_media.lost(key));
        let hosted = matches!(pictures::named(&key.source, None), Named::Web(address)
            if pull_media::hosted(&address).is_some());
        stand.away &= hosted;
        stand
    }

    /// Whether a press can get it now.
    pub(crate) fn offers_pull_picture(&self, key: &Key) -> bool {
        let stand = self.pull_picture_stand(key);
        !stand.away && stand.why.is_some_and(|why| why.again)
    }

    /// The server is there again: what could not be got is got as it comes on the screen.
    pub(super) fn pull_pictures_reconnected(&mut self) {
        let again = { self.pull_media.lost.iter() }
            .filter(|(_, lost)| self.asks_anew(lost))
            .map(|(key, _)| key.clone());
        for key in again.collect::<Vec<_>>() {
            if let Some(lost) = self.pull_media.lost.get_mut(&key) {
                lost.asked = true;
            }
            self.pull_media.shelf.forget_failed(&key);
        }
        self.get_pull_pictures();
    }

    fn get_pull_pictures(&mut self) {
        while let Some(key) = self.pull_media.shelf.next_key() {
            let over = self.connection_number();
            self.pull_media.over.insert(key.clone(), over);
            self.get_pull_picture(key);
        }
    }

    fn keep_pull_pictures(&mut self, open: Vec<String>) {
        if self.pull_media.open == open {
            return;
        }
        let gone = self.pull_media.shelf.keep_pages(&open);
        // A block's name has its page's in it.
        let open_still = |name: &String| open.iter().any(|page| name.contains(page.as_str()));
        self.pull_media.rooms.retain(|name, _| open_still(name));
        self.pull_media
            .lost
            .retain(|key, _| open.contains(&key.page));
        self.pull_media
            .over
            .retain(|key, _| open.contains(&key.page));
        self.pull_media.free(gone);
        self.pull_media.open = open;
        self.get_pull_pictures();
    }

    fn miss_pull_picture(&mut self, key: &Key, miss: Miss) {
        self.pull_media.done(key, Err(miss));
        self.get_pull_pictures();
    }

    /// It could not be got, and why. One of before the connection there is now is got once more.
    fn lose_pull_picture(&mut self, key: &Key, why: Unloaded, unreached: bool) {
        // Its page was left meanwhile.
        if !self.pull_media.shelf.on_its_way(key) {
            self.get_pull_pictures();
            return;
        }
        let over =
            { self.pull_media.over.get(key).copied() }.unwrap_or_else(|| self.connection_number());
        let lost = Lost::new(why, unreached, over);
        let anew = unreached && self.asks_anew(&lost);
        self.pull_media.lost.insert(key.clone(), lost);
        self.miss_pull_picture(key, Miss::Failed);
        if anew {
            self.pull_pictures_reconnected();
        }
    }

    /// Why one did not come that `elsewhere` or its own address did not give.
    fn pull_picture_refused(key: &Key, refusal: &Refusal, served: bool) -> Unloaded {
        let private = !served
            && matches!(refusal.tag.as_str(), FILE_GONE | FILE_REFUSED)
            && matches!(pictures::named(&key.source, None), Named::Web(address)
                if pull_media::hosted(&address).is_some());
        match private {
            // Another sign-in on the server can change that.
            true => Unloaded::again(PRIVATE),
            false => Unloaded::of(refusal),
        }
    }

    fn get_pull_picture(&mut self, key: Key) {
        match pictures::named(&key.source, None) {
            Named::Web(address) => {
                let kind = self.pull_media.unknown.contains(&key.source);
                match pull_media::hosted(&address) {
                    Some(fetch) => {
                        let call = pull_media::address(&key.cwd, &key.repository, &fetch);
                        self.call(call, move |main, answer| {
                            // The page was left: nothing more is got for it.
                            if !main.pull_media.shelf.on_its_way(&key) {
                                return;
                            }
                            if let Err(refusal) = &answer
                                && refusal.is_unreached()
                            {
                                main.lose_pull_picture(&key, Unloaded::of(refusal), true);
                                return;
                            }
                            match answer.as_ref().ok().and_then(attached::address) {
                                Some(path) => {
                                    main.fetch_pull_picture(key, path.to_owned(), Some(fetch), kind)
                                }
                                // A host whose pictures the server cannot get may give them
                                // to anybody.
                                None => main.fetch_pull_picture(key, fetch, None, kind),
                            }
                        });
                    }
                    None => self.fetch_pull_picture(key, address, None, kind),
                }
            }
            Named::Data(bytes) => self.decode_pull_picture(key, bytes.into()),
            // A pull request names no file of the server's machine.
            Named::File { .. } | Named::Blocked => self.miss_pull_picture(&key, Miss::Other),
        }
    }

    /// Gets `address`: a path of the server's where `elsewhere` says where the host has it, else
    /// an address of the web. With `kind` only its type is asked first.
    fn fetch_pull_picture(
        &mut self,
        key: Key,
        address: String,
        elsewhere: Option<String>,
        kind: bool,
    ) {
        let source = Source::Media {
            address: address.clone(),
            served: elsewhere.is_some(),
            kind,
        };
        self.get_file(
            source,
            |_| None,
            move |main, file| match file {
                _ if !main.pull_media.shelf.on_its_way(&key) => main.get_pull_pictures(),
                Ok(file) if !kind => main.decode_pull_picture(key, file.bytes),
                Ok(file) if file.bytes.starts_with(b"image/") => {
                    main.fetch_pull_picture(key, address, elsewhere, false);
                }
                Ok(_) => main.miss_pull_picture(&key, Miss::Other),
                Err(refusal) => match elsewhere {
                    // No login for that host on the server: it is got as anybody gets it.
                    Some(there) if refusal.tag == MOVED => {
                        main.fetch_pull_picture(key, there, None, kind);
                    }
                    there => {
                        let served = there.is_some();
                        let why = Self::pull_picture_refused(&key, &refusal, served);
                        main.lose_pull_picture(&key, why, refusal.is_unreached());
                    }
                },
            },
        );
    }

    fn decode_pull_picture(&mut self, key: Key, bytes: Arc<[u8]>) {
        let cache = self
            .pull_media
            .cache
            .get_or_insert_with(|| ImageCache::new(Arc::new(|| {})));
        let limits = limits().with_first_frame_only(super::moving::stands_still(&bytes));
        let image = cache.load_scaled_with_limits(Arc::clone(&bytes), LONGEST, 1.0, limits);
        self.pull_media.decoding.push((key, Shot { image, bytes }));
    }

    /// What wakes the window when one of these is decoded.
    pub(crate) fn set_pull_media_waker(&mut self, waker: Option<rune::Waker>) {
        self.pull_media.cache = waker.map(ImageCache::new);
    }

    /// True when a picture was decoded since this was last asked.
    pub(crate) fn pull_media_arrived(&mut self) -> bool {
        let decoded: Vec<(Key, Shot)> = {
            let all = std::mem::take(&mut self.pull_media.decoding);
            let (ready, waiting) = all.into_iter().partition(|(_, shot)| shot.image.is_ready());
            self.pull_media.decoding = waiting;
            ready
        };
        let arrived = !decoded.is_empty();
        for (key, shot) in decoded {
            let outcome = match shot.image.size() {
                Some([width, height]) if shot.image.error().is_none() => {
                    // With its smaller copies (a third more), and the two frames beside the
                    // shown one that an animation keeps.
                    let frames = if shot.image.is_animated() { 3 } else { 1 };
                    let pixels = width as usize * height as usize * 4 * 4 / 3 * frames;
                    let weight = shot.bytes.len() + pixels;
                    Ok((shot, weight))
                }
                _ => {
                    let why = Unloaded::for_good(UNREADABLE);
                    let lost = Lost::new(why, false, self.connection_number());
                    self.pull_media.lost.insert(key.clone(), lost);
                    Err(Miss::Failed)
                }
            };
            self.pull_media.done(&key, outcome);
        }
        if arrived {
            self.get_pull_pictures();
        }
        arrived
    }

    /// Opens a picture of the page over the window.
    pub fn open_pull_picture(&mut self, key: &Key, alt: &str) {
        let Some((_, bytes)) = self.pull_media.ready(key) else {
            return;
        };
        let address = match pictures::named(&key.source, None) {
            Named::Web(address) => Some(address),
            _ => None,
        };
        let entry = Entry {
            origin: Origin::Hosted {
                address,
                bytes: Arc::clone(bytes),
            },
            name: viewer::name_of(&key.source, alt),
        };
        self.open_among(None, vec![entry], 0);
    }
}

impl App {
    /// Lets go of the pictures of pull requests that are on no screen any more, of this server
    /// and of those that are not drawn. One that is on the window beside it is asked in its turn
    /// ([`App::each_on_window`]).
    pub(crate) fn follow_pull_media(&mut self) {
        for main in self.machines.every_parked().filter(|main| main.aside) {
            main.keep_pull_pictures(Vec::new());
        }
        let Some(main) = self.main_mut() else { return };
        let open = main.of_all_panes(|main| main.shown_pull().map(|shown| shown.key));
        main.keep_pull_pictures(open.into_iter().flatten().collect());
    }
}
