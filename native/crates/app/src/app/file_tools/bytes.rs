//! The bytes of a file that a viewer of the File tab reads itself: an archive, a book, a database,
//! a font, a workbook, a presentation. It is one of the thread's folder, or one that came with a message.

use std::sync::Arc;

use serde_json::json;
use talia_native_client::attached::{self, Source};
use talia_native_client::file_tools::{Viewer, viewer};
use talia_native_client::{Call, NOT_REACHED};

use super::Key;
use crate::app::Main;

/// Why there are no bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::app) enum Unread {
    /// Longer than was asked for.
    TooLarge,
    /// The server was not reached: asked again once it is.
    Lost,
    Failed,
}

impl Unread {
    /// Whether it is asked for again: when the server is back, or, with `opened`, when a person
    /// opens the file again.
    pub(super) fn again(self, opened: bool) -> bool {
        self == Self::Lost || opened && self == Self::Failed
    }
}

/// The key of a file of a message, which has no folder.
pub(crate) fn attachment_key(id: &str) -> Key {
    (String::new(), id.to_owned())
}

impl Main {
    /// Gets the file of `key`, of no more than `largest` bytes where that is said.
    pub(in crate::app) fn get_bytes(
        &mut self,
        key: &Key,
        largest: Option<usize>,
        then: impl FnOnce(&mut Self, Result<Arc<[u8]>, Unread>) + 'static,
    ) {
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
                Err(refusal) if refusal.tag == NOT_REACHED => {
                    return then(main, Err(Unread::Lost));
                }
                Err(_) => None,
            };
            let Some(path) = path else {
                return then(main, Err(Unread::Failed));
            };
            let source = match largest {
                Some(largest) => Source::Sized { path, largest },
                None => Source::Path(path),
            };
            main.get_file(
                source,
                |_| None,
                move |main, file| {
                    let bytes = file.map(|file| file.bytes).map_err(|refusal| {
                        // An answer longer than the app reads is told as one that did not arrive.
                        if refusal.text.contains("length limit") {
                            Unread::TooLarge
                        } else if refusal.tag == NOT_REACHED {
                            Unread::Lost
                        } else {
                            Unread::Failed
                        }
                    });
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
