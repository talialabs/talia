//! The dictation models on this machine (`SpeechModelStore.ts`), under
//! `<state>/speech/models`. A linked model is a link to a file elsewhere, which
//! is never removed.

use std::io;
use std::path::{Path, PathBuf};

use crate::catalog::Model;

#[derive(Clone, Debug)]
pub(crate) struct Store {
    directory: PathBuf,
}

impl Store {
    pub(crate) fn new(state_dir: &Path) -> Self {
        Self {
            directory: state_dir.join("speech").join("models"),
        }
    }

    fn path(&self, model: &Model) -> PathBuf {
        let name = Path::new(&model.filename).file_name();
        self.directory.join(name.unwrap_or_default())
    }

    fn beside(&self, model: &Model, suffix: &str) -> PathBuf {
        let mut path = self.path(model).into_os_string();
        path.push(suffix);
        PathBuf::from(path)
    }

    /// A file of the right size is there. Its digest is not checked.
    pub(crate) fn is_ready(&self, model: &Model) -> bool {
        std::fs::metadata(self.path(model)).is_ok_and(|file| {
            let size = file.len();
            file.is_file()
                && (size == model.size || model.superseded.iter().any(|old| old.size == size))
        })
    }

    /// Where an installed model comes from, when it is a file elsewhere.
    pub(crate) fn linked_from(&self, model: &Model) -> Option<String> {
        if let Ok(target) = std::fs::read_link(self.path(model)) {
            return Some(target.to_string_lossy().into_owned());
        }
        std::fs::read_to_string(self.beside(model, ".source")).ok()
    }

    /// Removes this server's file or link, and what was kept beside it.
    pub(crate) fn remove(&self, model: &Model) -> io::Result<()> {
        for path in [
            self.path(model),
            self.beside(model, ".verified"),
            self.beside(model, ".source"),
            self.beside(model, ".part"),
        ] {
            match std::fs::remove_file(path) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
        Ok(())
    }
}
