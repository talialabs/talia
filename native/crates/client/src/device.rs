//! The files of what a person chose on this device. The disk is the one copy of them: whoever
//! changes one reads it, changes it and writes it under one lock, so that a second window or a
//! second running app loses nothing, and every write is counted, so that what was read before is
//! read again.

use std::fs::File;
use std::io;
use std::sync::atomic::Ordering;

use crate::store::Store;

impl Store {
    /// Held from the reading of a file to its writing, against another running app. Freed when
    /// dropped. Its own lock: the one of the sessions may wait for the Keychain.
    pub(crate) fn hold_choices(&self) -> io::Result<File> {
        self.make_folder()?;
        let mut options = File::options();
        options.create(true).truncate(false).write(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(self.folder().join("choices.lock"))?;
        // Where there are no locks the change is made without one.
        let _ = file.lock();
        Ok(file)
    }

    /// Writes a file in one step, so that no reader sees half of it. To be called with
    /// [`Store::hold_choices`].
    pub(crate) fn put_file(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let new = self.folder().join(format!("{name}.new"));
        std::fs::write(&new, bytes)?;
        std::fs::rename(new, self.folder().join(name))
    }

    /// [`Store::put_file`] of a choice that holds on every server.
    pub(crate) fn put_choice(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        self.put_file(name, bytes)?;
        self.kept_count().fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    /// How often this process has written a choice that holds on every server.
    #[must_use]
    pub fn choices_kept(&self) -> u64 {
        self.kept_count().load(Ordering::Relaxed)
    }
}
