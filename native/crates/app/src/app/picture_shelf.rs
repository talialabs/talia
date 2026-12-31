//! The files of the pictures that were shown, so that a thread that is opened again has them at once.
//!
//! A browser keeps the files of a page and gets a picture when it comes into the window
//! (`loading="lazy"` in the web app). Here:
//!
//! - What was got stays, for all panes of a server, up to [`MOST`] bytes; what was not looked at for
//!   the longest time goes first. Only files are kept: their pixels are ten times as large, and are
//!   made again beside the window's thread.
//! - An attachment and a picture of a tool's answer never change. A file of the host can: what is kept
//!   of it is shown, and the server is asked whether it is that one still (`ask_written`).
//! - Of a picture from another computer it may be a copy with fewer pixels (`viewer::sized`). It has a
//!   key of its own, so that nobody who wants the file gets it.
//! - A picture is asked for when its row is on the screen (`media::in_sight`). The next ones
//!   above and below follow once those are here (`viewer::ahead`), and one that nobody comes near
//!   never: a slow line belongs to what is looked at.

use std::collections::HashMap;
use std::sync::Arc;

/// How many bytes of files are kept.
const MOST: usize = 96 * 1024 * 1024;
/// A larger file than this is not kept: it would push out all others.
const LARGEST: usize = MOST / 4;

/// What a file is kept under.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Key {
    Attachment(String),
    /// A copy of one with fewer pixels ([`super::viewer`]'s `sized`).
    Small(String),
    /// Of a tool's answer, by its item.
    Output(String, usize),
    /// Of the host as an answer shows it, by the thread it is asked through, its path and the longest
    /// side it was asked for with, 0 for the file as it is.
    File(String, String, u32),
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
}
