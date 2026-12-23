//! The files of what a person chose on this device. The disk is the one copy of them: whoever
//! changes one reads it, changes it and writes it under one lock, so that a second window or a
//! second running app loses nothing, and every write is counted, so that what was read before is
//! read again.

use std::fs::File;
use std::io;
use std::sync::atomic::Ordering;

use serde::de::IgnoredAny;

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

    /// Writes a file in one step, so that no reader sees half of it, and leaves the old one as
    /// it was when that does not work. One that is there and cannot be read, as another user's,
    /// is left alone and is an error, and a `.json` one that is not whole is set aside as
    /// `<name>.bad`: whoever read it took it for none. To be called with [`Store::hold_choices`].
    pub(crate) fn put_file(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let file = self.folder().join(name);
        let half = match std::fs::read(&file) {
            Ok(old) => {
                name.ends_with(".json") && serde_json::from_slice::<IgnoredAny>(&old).is_err()
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        let new = self.folder().join(format!("{name}.new"));
        std::fs::write(&new, bytes)
            .and_then(|()| {
                if half {
                    std::fs::rename(&file, self.folder().join(format!("{name}.bad")))
                } else {
                    Ok(())
                }
            })
            .and_then(|()| std::fs::rename(&new, &file))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&new);
            })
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

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    /// A `<name>.new` that leads to `/dev/full` stands for a full disk.
    fn full(write: impl Fn(&Store, i64) -> io::Result<()>, name: &str, old: Option<&str>) {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        match old {
            Some(old) => std::fs::write(folder.path().join(name), old).expect("written"),
            None => write(&store, 1).expect("kept"),
        }
        let kept = std::fs::read(folder.path().join(name)).expect("the file");
        let new = folder.path().join(format!("{name}.new"));
        std::os::unix::fs::symlink("/dev/full", &new).expect("a link");
        let refused = write(&store, 2).expect_err("a full disk");
        assert_eq!(refused.kind(), io::ErrorKind::StorageFull, "{name}");
        assert_eq!(std::fs::read(folder.path().join(name)).ok(), Some(kept));
        assert!(std::fs::symlink_metadata(new).is_err(), "{name}.new stays");
    }

    #[test]
    fn a_half_written_file_is_set_aside_before_it_is_replaced() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        let half = r#"{"themes":[{"id":"t3-code-1","name":"Lamp room"}],"diffWo"#;
        std::fs::write(folder.path().join("preferences.json"), half).expect("written");
        store
            .change_device("diffWordWrap", |_| true.into())
            .expect("kept");
        let bad = std::fs::read_to_string(folder.path().join("preferences.json.bad"));
        assert_eq!(bad.expect("what stood there"), half);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_replaced() {
        use std::os::unix::fs::PermissionsExt as _;
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        let file = folder.path().join("preferences.json");
        let old = r#"{"themes":[{"id":"t3-code-1","name":"Lamp room"}]}"#;
        std::fs::write(&file, old).expect("written");
        let mode = |mode| {
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).expect("set");
        };
        mode(0o000);
        // Root reads it all the same, and then there is nothing to see here.
        if std::fs::read(&file).is_ok() {
            return;
        }
        let changed = store.change_device("diffWordWrap", |_| true.into());
        mode(0o600);
        assert_eq!(std::fs::read_to_string(&file).expect("the file"), old);
        assert_eq!(
            changed.map(drop).expect_err("refused").kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn a_full_disk_keeps_the_read_aloud_choice() {
        let write = |store: &Store, n: i64| {
            let speed = if n == 1 { 1.0 } else { 1.5 };
            store.keep_read_aloud(&crate::read_aloud::Settings {
                speed,
                ..Default::default()
            })
        };
        full(write, "read-aloud.json", None);
    }

    #[test]
    fn a_full_disk_keeps_the_balancing() {
        let write = |store: &Store, n: i64| {
            store.keep_balancing(&crate::spread::Balancing {
                enabled: n == 1,
                ..Default::default()
            })
        };
        full(write, "balancing.json", None);
    }

    #[test]
    fn a_full_disk_keeps_when_timelines_were_seen() {
        let write = |store: &Store, at| store.keep_timeline_seen("a", at);
        full(write, "pull-timeline-seen.json", None);
    }

    #[test]
    fn a_full_disk_keeps_the_devices_name() {
        let write = |store: &Store, _| store.activity_client(|| "client:1".into()).map(drop);
        full(write, "activity-client-id", Some(""));
    }
}
