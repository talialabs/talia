//! A notebook of the File tab: what was read of it, and the whole file of one too large for the
//! read of a text file.

use std::cell::OnceCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use rune::Pixels;
use serde_json::json;
use talia_native_client::Call;
use talia_native_client::attached::{self, Source};
use talia_native_client::file_tools::notebook::{self, Output, Refused, STEP};
use talia_native_client::file_tools::{self, Form};

use super::Key;
use crate::app::Main;
use crate::app::conversation::Opened;

/// Whole files that are kept at once.
const KEPT: usize = 4;
const UNREAD: &str = "Unable to read this notebook.";
const TOO_LARGE: &str = "This notebook is too large to preview. Save it to read it in another app.";

/// A notebook as it is shown.
pub(crate) struct Read {
    pub(crate) book: Result<notebook::Notebook, Refused>,
    /// The pictures of its outputs, by cell and output: decoded when first drawn.
    pub(crate) pictures: Vec<Vec<OnceCell<Option<Pixels>>>>,
}

impl Read {
    fn of(text: &str) -> Self {
        let book = notebook::read(text);
        let pictures = book.as_ref().map_or_else(
            |_| Vec::new(),
            |book| {
                let cells = book.cells.iter();
                cells
                    .map(|cell| cell.outputs.iter().map(|_| OnceCell::new()).collect())
                    .collect()
            },
        );
        Self { book, pictures }
    }

    /// The pixels of a picture among the outputs; none for one that cannot be decoded.
    pub(crate) fn picture(&self, cell: usize, output: usize) -> Option<&Pixels> {
        let found = self
            .book
            .as_ref()
            .ok()?
            .cells
            .get(cell)?
            .outputs
            .get(output)?;
        let Output::Image(bytes) = found else {
            return None;
        };
        let held = self.pictures.get(cell)?.get(output)?;
        let decode = || {
            let decoded = super::whole(bytes)?;
            let (width, height) = decoded.size;
            Some(Pixels::from_rgba(width, height, decoded.rgba))
        };
        held.get_or_init(decode).as_ref()
    }
}

/// The whole of a file that the read of a text file cuts.
pub(crate) enum Whole {
    Loading,
    Got(Arc<str>),
    Failed(&'static str),
}

#[derive(Default)]
pub(super) struct State {
    /// The text last read, and what was found in it.
    read: std::cell::RefCell<Option<(Arc<str>, Rc<Read>)>>,
    whole: HashMap<Key, Whole>,
    /// The cells shown of each, past the first.
    more: HashMap<Key, usize>,
}

impl Main {
    /// Whether a notebook is shown as its cells rather than as its source.
    #[must_use]
    pub fn renders_notebook(&self, path: &str) -> bool {
        file_tools::form(path) == Form::Notebook && self.renders(path)
    }

    /// What `text` holds, read once.
    pub(crate) fn notebook_of(&self, text: &str) -> Rc<Read> {
        let mut held = self.file_tools.notebooks.read.borrow_mut();
        match &*held {
            Some((of, read)) if &**of == text => Rc::clone(read),
            _ => {
                let read = Rc::new(Read::of(text));
                *held = Some((text.into(), Rc::clone(&read)));
                read
            }
        }
    }

    pub(crate) fn whole_notebook(&self, path: &str) -> Option<&Whole> {
        self.file_tools.notebooks.whole.get(&self.key_of(path)?)
    }

    #[must_use]
    pub(crate) fn notebook_cells(&self, path: &str) -> usize {
        let more = { self.key_of(path) }.and_then(|key| self.file_tools.notebooks.more.get(&key));
        STEP + more.copied().unwrap_or(0)
    }

    pub(crate) fn show_more_cells(&mut self, path: &str) {
        if let Some(key) = self.key_of(path) {
            *self.file_tools.notebooks.more.entry(key).or_insert(0) += STEP;
        }
    }

    /// Gets the whole of the shown notebook, when the read of its text was cut.
    pub(super) fn load_whole_notebook(&mut self) {
        let Some(key) = self.file.clone() else {
            return;
        };
        let cut = matches!(
            self.file_tools.files.get(&key),
            Some(Opened::Ready {
                truncated: true,
                ..
            })
        );
        if !cut || !self.renders_notebook(&key.1) {
            return;
        }
        let kept = &mut self.file_tools.notebooks.whole;
        if kept.contains_key(&key) {
            return;
        }
        if kept.len() >= KEPT {
            kept.clear();
        }
        kept.insert(key.clone(), Whole::Loading);
        let resource = json!({"_tag": "draft-workspace-file", "cwd": key.0, "path": key.1,
            "disposition": "attachment"});
        let call = Call::read("assets.createUrl", json!({ "resource": resource }));
        self.call(call, move |main, answer| {
            let address = answer
                .as_ref()
                .ok()
                .and_then(|value| attached::address(value).map(str::to_owned));
            let Some(address) = address else {
                main.keep_notebook(key, Whole::Failed(UNREAD));
                return;
            };
            main.get_file(
                Source::Path(address),
                |_| None,
                move |main, file| {
                    let whole = match file {
                        Ok(file) if file.bytes.len() > notebook::MAX_BYTES => {
                            Whole::Failed(TOO_LARGE)
                        }
                        Ok(file) => match std::str::from_utf8(&file.bytes) {
                            Ok(text) => Whole::Got(text.into()),
                            Err(_) => Whole::Failed(UNREAD),
                        },
                        Err(_) => Whole::Failed(UNREAD),
                    };
                    main.keep_notebook(key, whole);
                },
            );
        });
    }

    fn keep_notebook(&mut self, key: Key, whole: Whole) {
        self.file_tools.notebooks.whole.insert(key, whole);
    }

    /// The file was read again, so it may have changed: the whole of it is asked for anew.
    pub(in crate::app) fn forget_whole_notebook(&mut self, key: &Key) {
        self.file_tools.notebooks.whole.remove(key);
    }
}
