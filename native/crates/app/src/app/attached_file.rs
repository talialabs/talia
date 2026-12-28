//! A file of a sent message, opened in a tab or saved (`AttachmentFilePreview.tsx`).

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;
use talia_native_client::attached::{self, Source};
use talia_native_client::file_tools::sqlite::is_sqlite;
use talia_native_client::{NOT_REACHED, Refusal, approval_text};

use crate::app::Main;
use crate::app::conversation::{Picture, large};
use crate::app::notices::Notice;
use crate::app::right::Surface;

/// How much of a text is shown (`FILE_TEXT_PREVIEW_MAX_BYTES`).
const SHOWN: usize = 1024 * 1024;

/// What the tab holds of an attachment.
pub enum Opened {
    Loading,
    Failed(String),
    Ready {
        /// The file itself, for "Save file".
        bytes: Arc<[u8]>,
        shown: Shape,
    },
}

/// How it is shown.
pub enum Shape {
    Text {
        lines: Arc<[String]>,
        /// The beginning of it that is shown, for "Copy contents".
        whole: Arc<str>,
        truncated: bool,
        /// Markdown, which is drawn as such until its source is asked for.
        markdown: bool,
        source: bool,
    },
    Picture(Picture),
    /// Nothing here can show it.
    None,
}

/// `guests`: a guest's file, about which the owner still has to decide. Its words show each character
/// that a screen would not draw, and Markdown begins as its source.
fn shape(name: &str, bytes: &Arc<[u8]>, picture: Option<Picture>, guests: bool) -> Shape {
    if let Some(picture) = picture {
        return Shape::Picture(picture);
    }
    let truncated = bytes.len() > SHOWN;
    let start = &bytes[..bytes.len().min(SHOWN)];
    let words = match std::str::from_utf8(start) {
        Ok(words) => words,
        // A letter cut in two by the limit.
        Err(error) if truncated && error.error_len().is_none() => {
            std::str::from_utf8(&start[..error.valid_up_to()]).unwrap_or_default()
        }
        Err(_) => return Shape::None,
    };
    if words.contains('\0') {
        return Shape::None;
    }
    let named = guests.then(|| approval_text::named(words));
    let words = named.as_deref().unwrap_or(words);
    let ending = name.rsplit_once('.').map(|(_, ending)| ending);
    let markdown = ending.is_some_and(|ending| {
        ending.eq_ignore_ascii_case("md") || ending.eq_ignore_ascii_case("markdown")
    });
    Shape::Text {
        lines: words.lines().map(str::to_owned).collect(),
        whole: Arc::from(words),
        truncated,
        markdown,
        source: guests,
    }
}

impl Main {
    /// Shows a file of a message in a tab.
    pub fn open_attachment(&mut self, id: &str, name: &str) {
        // A failure is not for good: opened again, it is asked again.
        if let Some(Opened::Failed(_)) = self.file_tools.attachments.get(id) {
            self.file_tools.attachments.remove(id);
        }
        self.retry_failed_sqlite(id);
        let surface = Surface::Attachment {
            id: id.to_owned(),
            name: name.to_owned(),
        };
        self.forget_lost_player(&surface);
        self.open_surface(surface);
    }

    #[must_use]
    pub fn opened_attachment(&self, id: &str) -> Option<&Opened> {
        self.file_tools.attachments.get(id)
    }

    /// Between the drawn markdown and its source.
    pub fn toggle_attachment_source(&mut self, id: &str) {
        if let Some(Opened::Ready {
            shown: Shape::Text { source, .. },
            ..
        }) = self.file_tools.attachments.get_mut(id)
        {
            *source = !*source;
        }
    }

    pub(super) fn forget_attachment(&mut self, id: &str) {
        self.file_tools.attachments.remove(id);
        self.forget_sqlite(id);
    }

    pub fn retry_attachment(&mut self, id: &str) {
        self.forget_attachment(id);
        self.load_shown_file();
    }

    /// Gets the file of the tab that is shown, if it is not here.
    pub(super) fn load_attachment(&mut self, id: String, name: String) {
        if is_sqlite(&name) {
            return self.follow_sqlite(&(String::new(), id), false);
        }
        if self.follow_attached_player(&id, &name) || self.file_tools.attachments.contains_key(&id)
        {
            return;
        }
        self.file_tools
            .attachments
            .insert(id.clone(), Opened::Loading);
        self.call(attached::ask(&id), move |main, answer| {
            let Some(path) = main.attachment_address(&id, answer) else {
                return;
            };
            main.get_file(Source::Path(path), large, move |main, file| match file {
                Ok(file) => {
                    let picture = file
                        .decoded
                        .map(|decoded| Picture::of(Arc::clone(&file.bytes), decoded))
                        .map(|picture| picture.with_large_frames(main));
                    let shown = shape(&name, &file.bytes, picture, main.is_guests_file(&id));
                    let bytes = file.bytes;
                    main.keep_attachment(&id, Opened::Ready { bytes, shown });
                }
                Err(refusal) => main.without_attachment(&id, &refusal),
            });
        });
    }

    fn attachment_address(&mut self, id: &str, answer: Result<Value, Refusal>) -> Option<String> {
        match answer {
            Ok(value) => {
                let path = attached::address(&value).map(str::to_owned);
                if path.is_none() {
                    let why = "The attachment is unavailable.".to_owned();
                    self.keep_attachment(id, Opened::Failed(why));
                }
                path
            }
            Err(refusal) => {
                self.without_attachment(id, &refusal);
                None
            }
        }
    }

    fn without_attachment(&mut self, id: &str, refusal: &Refusal) {
        if refusal.tag == NOT_REACHED {
            // Asked again when the connection is back.
            self.forget_attachment(id);
        } else {
            self.keep_attachment(id, Opened::Failed(refusal.text.clone()));
        }
    }

    /// Only while its tab is there: a closed one keeps nothing.
    fn keep_attachment(&mut self, id: &str, opened: Opened) {
        if let Some(kept) = self.file_tools.attachments.get_mut(id) {
            *kept = opened;
        }
    }

    /// Writes what is here already.
    pub fn save_attachment(&mut self, folder: PathBuf, name: String, bytes: Arc<[u8]>) {
        let said = format!("Could not download {name}");
        self.save_file(folder, name, bytes, move |main, saved| {
            let notice = match saved {
                Ok(path) => {
                    Notice::success("File downloaded").text(path.as_str().unwrap_or_default())
                }
                Err(refusal) => Notice::error(said).text(refusal.text),
            };
            main.notify(notice);
        });
    }
}
