//! The files of the pictures that were shown, so that a thread that is opened again has them at once,
//! and the order in which those of sent messages are got.
//!
//! A browser keeps the files of a page and gets a picture when it comes near the window
//! (`loading="lazy"` in the web app). Here:
//!
//! - What was got stays, for all panes of a server, up to [`MOST`] bytes; what was not looked at for
//!   the longest time goes first. Only files are kept: their pixels are ten times as large, and are
//!   made again beside the window's thread.
//! - An attachment and a picture of a tool's answer never change. A file of the host can: what is kept
//!   of it is shown, and the server is asked whether it is that one still (`ask_written`).
//! - A picture that is on screen is asked for at once. The others of the thread come after, the
//!   latest first and [`BESIDE`] at a time, and only while no more than that is on its way: a slow
//!   line belongs to what is looked at.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use super::Main;

/// How many bytes of files are kept.
const MOST: usize = 96 * 1024 * 1024;
/// A larger file than this is not kept: it would push out all others.
const LARGEST: usize = MOST / 4;
/// How many pictures that nobody sees are on their way at a time.
const BESIDE: usize = 2;

/// What a file is kept under.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Key {
    Attachment(String),
    /// Of a tool's answer, by its item.
    Output(String, usize),
    /// Of the host, by the thread it is asked through and its path.
    File(String, String),
}

struct Kept {
    file: Arc<[u8]>,
    /// The server's word for the state of a file of the host.
    revision: Option<String>,
    /// Larger for one that was looked at later.
    looked: u64,
}

#[derive(Default)]
pub(super) struct Shelf {
    kept: HashMap<Key, Kept>,
    bytes: usize,
    looks: u64,
    /// Held by everything that is on its way.
    under_way: Rc<()>,
}

/// One picture is on its way for as long as this is there.
pub(super) struct UnderWay {
    _held: Rc<()>,
}

impl Shelf {
    /// The file and its revision.
    pub(super) fn get(&mut self, key: &Key) -> Option<(Arc<[u8]>, Option<String>)> {
        self.looks += 1;
        let kept = self.kept.get_mut(key)?;
        kept.looked = self.looks;
        Some((Arc::clone(&kept.file), kept.revision.clone()))
    }

    pub(super) fn put(&mut self, key: Key, file: &Arc<[u8]>, revision: Option<String>) {
        self.forget(&key);
        if file.len() > LARGEST {
            return;
        }
        self.looks += 1;
        let kept = Kept {
            file: Arc::clone(file),
            revision,
            looked: self.looks,
        };
        self.bytes += file.len();
        self.kept.insert(key, kept);
        while self.bytes > MOST {
            let oldest = self.kept.iter().min_by_key(|(_, kept)| kept.looked);
            let Some(key) = oldest.map(|(key, _)| key.clone()) else {
                return;
            };
            self.forget(&key);
        }
    }

    pub(super) fn forget(&mut self, key: &Key) {
        if let Some(gone) = self.kept.remove(key) {
            self.bytes -= gone.file.len();
        }
    }

    pub(super) fn begin(&self) -> UnderWay {
        UnderWay {
            _held: Rc::clone(&self.under_way),
        }
    }

    fn has_room(&self) -> bool {
        Rc::strong_count(&self.under_way) <= BESIDE
    }
}

impl Main {
    /// The pictures of a sent message are on screen: those that wait their turn have it now.
    pub(crate) fn want_sent_pictures(&mut self, ids: &[String]) {
        for id in ids {
            if self.take_waiting_picture(Some(id.as_str())).is_some() {
                self.load_picture(id.clone());
            }
        }
    }

    /// Gets the next of those that nobody sees, as far as there is room for them.
    pub(super) fn next_pictures(&mut self) {
        while self.shelf.has_room() {
            let Some(id) = self.take_waiting_picture(None) else {
                return;
            };
            self.load_picture(id);
        }
    }

    /// Something that was on its way is here, or will not come: whoever waits in any pane goes on.
    pub(super) fn picture_came(&mut self, under_way: UnderWay) {
        drop(under_way);
        self.every_pane_for_itself(Self::next_pictures);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(name: &str) -> Key {
        Key::Attachment(name.to_owned())
    }

    #[test]
    fn what_was_not_looked_at_for_longest_goes_first() {
        let mut shelf = Shelf::default();
        let quarter: Arc<[u8]> = vec![0; LARGEST].into();
        for name in ["a", "b", "x", "y"] {
            shelf.put(key(name), &quarter, None);
        }
        assert!(shelf.get(&key("a")).is_some());
        shelf.put(key("c"), &quarter, Some("2".to_owned()));
        assert!(shelf.get(&key("b")).is_none());
        assert!(shelf.get(&key("a")).is_some());
        let (_, revision) = shelf.get(&key("c")).expect("the last one");
        assert_eq!(revision.as_deref(), Some("2"));
        assert_eq!(shelf.bytes, MOST);
        // The same again takes no more room, and a very large one takes none from the others.
        shelf.put(key("c"), &quarter, None);
        shelf.put(key("d"), &vec![0; LARGEST + 1].into(), None);
        assert!(shelf.get(&key("d")).is_none());
        assert_eq!((shelf.bytes, shelf.kept.len()), (MOST, 4));
    }

    #[test]
    fn there_is_room_again_once_something_came() {
        let shelf = Shelf::default();
        let on_their_way = [shelf.begin(), shelf.begin()];
        assert!(!shelf.has_room());
        drop(on_their_way);
        assert!(shelf.has_room());
    }
}
