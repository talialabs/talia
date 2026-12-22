//! What the message field holds besides its text, per thread: pictures, and the messages that wait.

use std::collections::HashMap;
use std::path::PathBuf;

use talia_native_client::client::Action;
use talia_native_client::send::{LARGEST_PICTURE, MOST_PICTURES, Picture};

use crate::app::Main;

pub const NOT_A_PICTURE: &str =
    "Only PNG, JPEG, GIF and WebP pictures up to 10 MB can be attached.";

#[derive(Default)]
pub struct Field {
    pictures: HashMap<String, Vec<Picture>>,
}

impl Field {
    pub(crate) fn take(&mut self, thread: &str) -> Vec<Picture> {
        self.pictures.remove(thread).unwrap_or_default()
    }

    /// Puts back what did not arrive, before what was added since.
    pub(crate) fn give_back(&mut self, thread: &str, mut pictures: Vec<Picture>) {
        if pictures.is_empty() {
            return;
        }
        let kept = self.pictures.entry(thread.to_owned()).or_default();
        pictures.append(kept);
        *kept = pictures;
    }
}

impl Main {
    #[must_use]
    pub fn pictures(&self) -> &[Picture] {
        let kept = self.thread_id().and_then(|id| self.field.pictures.get(id));
        kept.map_or(&[], Vec::as_slice)
    }

    pub fn attach(&mut self, picture: Picture) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        let kept = self.field.pictures.entry(thread).or_default();
        if kept.len() < MOST_PICTURES {
            kept.push(picture);
        }
    }

    /// Takes the pictures among dropped or chosen files.
    pub fn attach_files(&mut self, paths: &[PathBuf]) {
        for path in paths {
            let size = std::fs::metadata(path).map(|metadata| metadata.len());
            // Its size first: what is too large is not read.
            let fits = size
                .is_ok_and(|size| usize::try_from(size).is_ok_and(|size| size <= LARGEST_PICTURE));
            let bytes = fits.then(|| std::fs::read(path).ok()).flatten();
            let name = path.file_name().and_then(|name| name.to_str());
            match bytes.and_then(|bytes| Picture::new(name.unwrap_or("picture"), bytes)) {
                Some(picture) => self.attach(picture),
                None => self.notice = Some(NOT_A_PICTURE.to_owned()),
            }
        }
    }

    pub fn detach(&mut self, index: usize) {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return;
        };
        if let Some(kept) = self.field.pictures.get_mut(&thread)
            && index < kept.len()
        {
            kept.remove(index);
        }
    }

    /// Takes a queued message away, or with `steer` puts it into the turn that runs.
    pub fn queued(&mut self, run: &str, steer: bool) {
        let Some(thread) = self.thread() else {
            return;
        };
        let running = thread
            .runs
            .iter()
            .rfind(|run| run.status == talia_native_client::thread::RunStatus::Running);
        let into = running.map(|run| run.id.clone());
        if steer && into.is_none() {
            return;
        }
        let action = Action::Queued {
            thread: thread.id.clone(),
            run: run.to_owned(),
            into: into.filter(|_| steer),
        };
        self.act(action);
    }
}
