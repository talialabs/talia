//! What is done with a thread's messages and runs: the state, and what changes it.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use rune::Pixels;
use rune::image::ImageLimits;
use talia_native_client::retry::{self, Failed};
use talia_native_client::thread::Kind;
use talia_native_client::{Call, NOT_REACHED, attached, commands};

use super::Main;

/// Twice the points a picture takes in the conversation at most.
const SMALL: (u32, u32) = (1200, 768);
/// Of a picture opened over the window.
const LARGE: u32 = 2400;

/// A picture of a sent message.
#[derive(Clone)]
pub enum Loaded {
    Loading,
    Ready(Picture),
    /// It cannot be got or read.
    Gone,
}

#[derive(Clone)]
pub struct Picture {
    pub pixels: Pixels,
    /// Its own width and height.
    pub natural: (f32, f32),
    file: Arc<[u8]>,
}

impl Picture {
    fn read(file: Vec<u8>) -> Option<Self> {
        let file: Arc<[u8]> = file.into();
        let limits = ImageLimits::default();
        let info = rune::image::probe_raster(&file, limits).ok()?;
        let [width, height] = info.upright_size.unwrap_or(info.encoded_size);
        let pixels = pixels(&file, SMALL.0, SMALL.1)?;
        #[expect(clippy::cast_precision_loss, reason = "sizes of pictures")]
        let natural = (width.max(1) as f32, height.max(1) as f32);
        Some(Self {
            pixels,
            natural,
            file,
        })
    }
}

fn pixels(file: &[u8], width: u32, height: u32) -> Option<Pixels> {
    let limits = ImageLimits::default();
    let (width, height, rgba) =
        rune::image::raster_rgba_contain(file, width, height, limits).ok()?;
    Some(Pixels::from_rgba(width, height, rgba))
}

#[derive(Default)]
pub struct State {
    /// Failures put away, by thread and words.
    dismissed: HashSet<(String, String)>,
    /// The run that was sent again. It stays so until the server says how it goes on, so that a
    /// slow one gives no second press.
    retrying: Option<String>,
    /// By attachment.
    pictures: HashMap<String, Loaded>,
    /// Counts what came, so that rows are drawn again.
    arrived: u64,
    /// The picture that is open over the window, with its name.
    preview: Option<(String, Picture)>,
}

/// The strip over the message field that says why the last run failed.
#[derive(Debug)]
pub struct Failure {
    pub words: String,
    /// What a retry would send, if the failed run can be run again.
    pub retry: Option<Failed>,
    pub retrying: bool,
}

impl Main {
    #[must_use]
    pub fn failure(&self) -> Option<Failure> {
        let row = self.thread_row()?;
        let error = row.error.as_ref()?;
        let put_away = (row.id.clone(), error.clone());
        if self.conversation.dismissed.contains(&put_away) {
            return None;
        }
        // Another thread's rows are on screen for a moment after a switch.
        let thread = self.thread().filter(|thread| thread.id == row.id);
        let retry = thread.and_then(retry::failed);
        let under_way = self.conversation.retrying.as_ref();
        Some(Failure {
            words: retry::readable(error),
            retrying: under_way.is_some_and(|run| retry.as_ref().is_some_and(|it| it.run == *run)),
            retry,
        })
    }

    /// Sends the failed run's message again, with the model and access the field stands at.
    pub fn retry_failed(&mut self) {
        let Some(failure) = self.failure().filter(|failure| !failure.retrying) else {
            return;
        };
        let (Some(failed), Some(row)) = (failure.retry, self.thread_row().cloned()) else {
            return;
        };
        let (model, access) = self.field.changes(Some(&row));
        if let Some(access) = access {
            let id = self.new_id("command");
            let set = commands::access(&id, &row.id, access);
            self.call(Call::command(set), |main, answer| {
                if let Err(refusal) = answer {
                    main.notice = Some(refusal.text);
                }
            });
        }
        let id = self.new_id("command");
        let message = retry::payload(&id, &row.id, &failed, model.as_ref());
        self.notice = None;
        self.conversation.retrying = Some(failed.run);
        self.call(Call::command(message), |main, answer| {
            if let Err(refusal) = answer {
                main.conversation.retrying = None;
                main.notice = Some(format!("Not sent. {}", refusal.text));
            }
        });
    }

    #[must_use]
    pub fn sent_pictures(&self) -> &HashMap<String, Loaded> {
        &self.conversation.pictures
    }

    #[must_use]
    pub fn pictures_arrived(&self) -> u64 {
        self.conversation.arrived
    }

    /// Gets the pictures of the open thread's messages that are not here yet.
    pub(super) fn load_pictures(&mut self) {
        let Some(thread) = self.view.thread.as_deref() else {
            return;
        };
        let wanted: Vec<String> = { thread.items.iter() }
            .filter_map(|item| match &item.kind {
                Kind::User { attachments, .. } => Some(attached::attached(attachments)),
                _ => None,
            })
            .flatten()
            .filter(|one| one.picture && !self.conversation.pictures.contains_key(&one.id))
            .map(|one| one.id)
            .collect();
        for id in wanted {
            self.load_picture(id);
        }
    }

    fn load_picture(&mut self, id: String) {
        self.conversation
            .pictures
            .insert(id.clone(), Loaded::Loading);
        self.call(attached::ask(&id), move |main, answer| match answer {
            Ok(value) => match attached::address(&value) {
                Some(path) => main.get_file(path.to_owned(), move |main, file| {
                    main.keep_picture(id, file.ok());
                }),
                None => main.keep_picture(id, None),
            },
            // Asked again when the connection is back.
            Err(refusal) if refusal.tag == NOT_REACHED => {
                main.conversation.pictures.remove(&id);
            }
            Err(_) => main.keep_picture(id, None),
        });
    }

    /// What came for a picture: its file, or nothing.
    pub fn keep_picture(&mut self, id: String, file: Option<Vec<u8>>) {
        let loaded = file
            .and_then(Picture::read)
            .map_or(Loaded::Gone, Loaded::Ready);
        self.conversation.pictures.insert(id, loaded);
        self.conversation.arrived += 1;
    }

    pub fn preview_picture(&mut self, id: &str) {
        let Some(Loaded::Ready(picture)) = self.conversation.pictures.get(id) else {
            return;
        };
        let Some(full) = pixels(&picture.file, LARGE, LARGE) else {
            return;
        };
        let name = self.thread().and_then(|thread| {
            { thread.items.iter() }.find_map(|item| match &item.kind {
                Kind::User { attachments, .. } => attached::attached(attachments)
                    .into_iter()
                    .find(|one| one.id == id)
                    .map(|one| one.name),
                _ => None,
            })
        });
        let mut picture = picture.clone();
        picture.pixels = full;
        self.conversation.preview = Some((name.unwrap_or_default(), picture));
    }

    #[must_use]
    pub fn previewed(&self) -> Option<(&str, &Picture)> {
        let preview = self.conversation.preview.as_ref();
        preview.map(|(name, picture)| (name.as_str(), picture))
    }

    pub fn close_preview(&mut self) {
        self.conversation.preview = None;
    }

    pub fn dismiss_failure(&mut self) {
        let row = self.thread_row();
        if let Some((thread, Some(error))) = row.map(|row| (row.id.clone(), row.error.clone())) {
            self.conversation.dismissed.insert((thread, error));
        }
    }
}
