//! The bytes of a file that a viewer of the File tab reads itself: an archive, a book, a database,
//! a font, a workbook, a presentation. It is one of the thread's folder, or one that came with a message.

use std::sync::Arc;

use serde_json::json;
use talia_native_client::attached::{self, Source};
use talia_native_client::file_tools::{Viewer, viewer};
use talia_native_client::unloaded::Unloaded;
use talia_native_client::{Call, Refusal};

use super::Key;
use crate::app::Main;
use crate::late::{self, Lost, Told, What};

/// Why there are no bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unread {
    /// Longer than was asked for.
    TooLarge,
    /// It did not come.
    Lost(Lost),
}

impl Unread {
    /// Whether it is asked for again: when the server is back, or, with `opened`, when a person
    /// opens the file again.
    pub(super) fn again(&self, opened: bool) -> bool {
        matches!(self, Self::Lost(lost) if opened || lost.why.again)
    }

    /// `over`: [`Main::connection_number`] as it was asked for.
    pub(in crate::app) fn of(refusal: &Refusal, over: u64) -> Self {
        // An answer longer than the app reads is told as one that did not arrive.
        if refusal.text.contains("length limit") {
            return Self::TooLarge;
        }
        let why = Unloaded::of(refusal);
        Self::Lost(Lost::new(why, refusal.is_unreached(), over))
    }

    /// The server's answer has no address to get the file from.
    pub(in crate::app) fn nowhere(over: u64) -> Self {
        let why = Unloaded::again("The server's answer could not be read.");
        Self::Lost(Lost::new(why, false, over))
    }

    pub(in crate::app) fn lost(&self) -> Option<&Lost> {
        match self {
            Self::TooLarge => None,
            Self::Lost(lost) => Some(lost),
        }
    }
}

/// The key of a file of a message, which has no folder.
pub(crate) fn attachment_key(id: &str) -> Key {
    (String::new(), id.to_owned())
}

impl Main {
    /// What is said in the place of a file that did not come, which is a `kind`: "database". `None`
    /// while it only waits for the connection, or where it is too large, which has words of its own.
    pub(crate) fn unread_told(&self, kind: &'static str, why: &Unread) -> Option<Told> {
        late::told(What::File(kind), &self.stand_of(Some(why.lost()?)))
    }

    /// Gets the file of `key`, of no more than `largest` bytes where that is said. One that was on
    /// its way as the connection broke is refused only after the next one is there, so it is asked
    /// for once more then, if it is `wanted` still: its tab can be closed by now.
    pub(in crate::app) fn get_bytes(
        &mut self,
        key: &Key,
        largest: Option<usize>,
        wanted: impl Fn(&Self) -> bool + 'static,
        then: impl FnOnce(&mut Self, Result<Arc<[u8]>, Unread>) + 'static,
    ) {
        let of = key.clone();
        self.get_bytes_once(key, largest, move |main, got| match got {
            Err(why) if why.lost().is_some_and(|lost| main.asks_anew(lost)) => {
                if wanted(main) {
                    main.get_bytes_once(&of, largest, then);
                }
            }
            got => then(main, got),
        });
    }

    fn get_bytes_once(
        &mut self,
        key: &Key,
        largest: Option<usize>,
        then: impl FnOnce(&mut Self, Result<Arc<[u8]>, Unread>) + 'static,
    ) {
        let over = self.connection_number();
        let call = if key.0.is_empty() {
            attached::ask(&key.1)
        } else {
            let resource = json!({"_tag": "draft-workspace-file", "cwd": key.0, "path": key.1,
                "disposition": "attachment"});
            Call::read("assets.createUrl", json!({ "resource": resource }))
        };
        self.call(call, move |main, answer| {
            let path = match &answer {
                Ok(value) => attached::address(value).map(str::to_owned),
                Err(refusal) => return then(main, Err(Unread::of(refusal, over))),
            };
            let Some(path) = path else {
                return then(main, Err(Unread::nowhere(over)));
            };
            let source = match largest {
                Some(largest) => Source::Sized { path, largest },
                None => Source::Path(path),
            };
            main.get_file(
                source,
                |_| None,
                move |main, file| {
                    let bytes = file.map(|file| file.bytes);
                    let bytes = bytes.map_err(|refusal| Unread::of(&refusal, over));
                    then(main, bytes);
                },
            );
        });
    }

    /// Reads the file `name` of `key` for the viewer that shows it, as far as it is not here.
    /// False when it has none.
    pub(in crate::app) fn follow_viewer(&mut self, key: &Key, name: &str, changed: bool) -> bool {
        match viewer(name) {
            Some(Viewer::Archive) => self.follow_archive(key, name, changed),
            Some(Viewer::Book) => self.follow_book(key, changed),
            Some(Viewer::Database) => self.follow_sqlite(key, changed),
            Some(Viewer::Font) => self.follow_font(key, changed),
            Some(Viewer::Workbook) => self.follow_sheets(key, changed),
            // The pane follows it, as it does a PDF.
            Some(Viewer::Document | Viewer::Slides) => {}
            None => return false,
        }
        true
    }

    /// The bytes of the file of `key`, once a viewer has read it.
    pub(crate) fn viewed_size(&self, key: &Key) -> Option<u64> {
        let tools = &self.file_tools;
        { tools.databases.size(key) }
            .or_else(|| tools.archives.size(key))
            .or_else(|| tools.fonts.size(key))
            .or_else(|| tools.books.size(key))
            .or_else(|| tools.sheets.size(key))
            .or_else(|| self.office_size(key))
    }

    /// The server is back: what did not reach it is asked for again.
    pub(in crate::app) fn viewers_reconnected(&mut self) {
        self.file_tools.databases.ask_again(None);
        self.file_tools.archives.ask_again(None);
        self.file_tools.fonts.ask_again(None);
        self.file_tools.books.ask_again(None);
        self.file_tools.sheets.ask_again(None);
        self.office_reconnected();
    }

    /// A file of a message that is opened again is asked for again, if it failed.
    pub(in crate::app) fn viewer_opened_again(&mut self, id: &str) {
        let key = attachment_key(id);
        self.file_tools.databases.ask_again(Some(&key));
        self.file_tools.archives.ask_again(Some(&key));
        self.file_tools.fonts.ask_again(Some(&key));
        self.file_tools.books.ask_again(Some(&key));
        self.file_tools.sheets.ask_again(Some(&key));
        self.office_opened_again(&key);
    }

    /// Lets go of a file of a message, as its tab is closed.
    pub(in crate::app) fn forget_viewer(&mut self, id: &str) {
        let key = attachment_key(id);
        self.file_tools.databases.keep(|one| *one != key);
        self.file_tools.archives.keep(|one| *one != key);
        self.file_tools.fonts.keep(|one| *one != key);
        self.keep_books(|one| *one != key);
        self.file_tools.sheets.keep(|one| *one != key);
    }
}
