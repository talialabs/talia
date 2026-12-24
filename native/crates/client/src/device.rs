//! The files of what a person chose on this device. The disk is the one copy of them: whoever
//! changes one reads it, changes it and writes it under one lock, so that a second window or a
//! second running app loses nothing, and every write is counted, so that what was read before is
//! read again.

use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::atomic::Ordering;

use serde::de::IgnoredAny;

use crate::store::Store;
use crate::unsent::{aside, write_private};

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
    /// it was when that does not work. What stands there goes through [`before_replacing`]. To be
    /// called with [`Store::hold_choices`].
    pub(crate) fn put_file(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        let file = self.folder().join(name);
        before_replacing(&file)?;
        let new = self.folder().join(format!("{name}.new"));
        std::fs::write(&new, bytes)
            .and_then(|()| std::fs::rename(&new, &file))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&new);
            })
    }

    /// [`Store::put_file`] of a file that only its owner may read. To be called with
    /// [`Store::hold_choices`].
    pub(crate) fn put_private(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
        before_replacing(&self.folder().join(name))?;
        write_private(self.folder(), name, bytes)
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

/// To be called before a file is written anew from what was read of it: whoever read one that
/// cannot be read, or is not whole, took it for none. One that is there and cannot be read, as
/// another user's, is an error, so that it is left alone. A `.json` one that is not whole is
/// copied aside first.
pub(crate) fn before_replacing(file: &Path) -> io::Result<()> {
    let json = file.extension().is_some_and(|end| end == "json");
    set_aside_unless(file, |old| {
        !json || serde_json::from_slice::<IgnoredAny>(old).is_ok()
    })
}

/// [`before_replacing`] of a file of which more may be asked than to be JSON: what is not `whole`
/// is copied to [`aside`].
pub(crate) fn set_aside_unless(file: &Path, whole: impl FnOnce(&[u8]) -> bool) -> io::Result<()> {
    let old = match std::fs::read(file) {
        Ok(old) => old,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if !whole(&old) {
        std::fs::copy(file, aside(file))?;
    }
    Ok(())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::window_frame::{Confirm, Frame, Zoom};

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
    fn comments_half_written_are_set_aside_before_the_next_one() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        let half = r#"{"here":{"github.com/keeper/lamp#7":{"text":"The wick needs trimm"#;
        std::fs::write(folder.path().join("pull-drafts.json"), half).expect("written");
        let draft = crate::pull_talk::Draft {
            text: "Another word".to_owned(),
            ..Default::default()
        };
        let drafts = [("github.com/keeper/lamp#8".to_owned(), draft)].into();
        store.keep_pull_drafts("here", &drafts).expect("kept");
        let bad = std::fs::read_to_string(folder.path().join("pull-drafts.json.bad"));
        assert_eq!(bad.expect("what stood there"), half);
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

    /// The four files as rehearsal.10 (ec3d76c53) wrote them, their bytes taken from a run of its
    /// writers: a plain write, with the mode that the umask leaves.
    #[test]
    fn the_files_of_the_version_before_are_read_and_are_private_after_the_next_write() {
        use std::os::unix::fs::PermissionsExt as _;
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        let old = [
            (
                "project-folders.json",
                r#"{"expanded":{"github.com/keeper/lamp":false,"legacy-project-cwd:/home/keeper/lamp":false,"project:one":true},"order":["here:project:two","here:project:one"]}"#,
            ),
            (
                "window.json",
                r#"{"frame":{"x":-12,"y":40,"width":1280,"height":800,"scale":2,"maximized":false,"fullScreen":true},"zoom":-2,"confirmQuit":"double-click"}"#,
            ),
            (
                "thread-groups.json",
                r#"["lamp room","settled:oil \"store\""]"#,
            ),
            (
                "list.json",
                r#"{"width":312.5,"hidden":["env-tower","env-shed"]}"#,
            ),
        ];
        for (name, bytes) in old {
            let file = folder.path().join(name);
            std::fs::write(&file, bytes).expect("written");
            let open = std::fs::Permissions::from_mode(0o644);
            std::fs::set_permissions(&file, open).expect("set");
        }
        let folders = store.project_folders();
        assert_eq!(talia_json::stringify(&serde_json::json!(folders)), old[0].1);
        let window = store.window();
        let frame = Frame {
            position: (-12, 40),
            size: (1280, 800),
            scale: 2.0,
            maximized: false,
            full_screen: true,
        };
        assert_eq!(window.frame, Some(frame));
        assert_eq!(window.zoom, Zoom::new(-2));
        assert_eq!(window.confirm, Confirm::Twice);
        let groups = store.toggled_groups();
        assert_eq!(groups, ["lamp room", "settled:oil \"store\""]);
        assert_eq!(store.list_width(), Some(312.5));
        assert_eq!(store.hidden_servers(), ["env-tower", "env-shed"]);

        store.keep_project_folders(&folders).expect("folders");
        store.keep_window(window).expect("window");
        store.keep_toggled_groups(&groups).expect("groups");
        store.keep_list_width(Some(312.5)).expect("width");
        for (name, bytes) in old {
            let file = folder.path().join(name);
            let now = std::fs::read_to_string(&file).expect("the file");
            assert_eq!(now, bytes, "{name}");
            let mode = std::fs::metadata(&file)
                .expect("the file")
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600, "{name}");
            let bad = folder.path().join(format!("{name}.bad"));
            assert!(!bad.exists(), "{name} was set aside");
        }
    }
}
