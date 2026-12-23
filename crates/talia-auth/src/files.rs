//! The files auth keeps: the key that signs tokens, the id of this
//! environment, and how they are written. Upstream: `ServerSecretStore.ts`, `ServerEnvironment.ts`.

use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use talia_prims::{Random, UuidSource};

const KEY_BYTES: usize = 32;

/// A start-up file that could not be read or written. Names the file, never
/// what is in it.
#[derive(Debug, thiserror::Error)]
#[error("{what} at {path}: {source}")]
pub struct FileError {
    what: &'static str,
    path: PathBuf,
    #[source]
    source: io::Error,
}

fn failed<'a>(what: &'static str, path: &'a Path) -> impl Fn(io::Error) -> FileError + 'a {
    move |source| FileError {
        what,
        path: path.to_owned(),
        source,
    }
}

/// `None` when the file is missing or empty.
fn read_filled(path: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes).filter(|bytes| !bytes.is_empty())),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Writes a file only its owner can read and gives it `path` in one step, so
/// that no reader sees half of it. An existing file stays as it is: false then.
pub(crate) fn publish(path: &Path, contents: &[u8], uuids: &dyn UuidSource) -> io::Result<bool> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".{}.tmp", uuids.v4()));
    let temporary = PathBuf::from(temporary);
    let written = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        file.write_all(contents)?;
        file.sync_all()?;
        fs::hard_link(&temporary, path)
    })();
    let _ = fs::remove_file(&temporary);
    match written {
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
        other => other.map(|()| true),
    }
}

/// Reads the file, or fills it with `fresh`. Whoever writes first wins: another
/// process may start in the same directory.
fn get_or_create(
    path: &Path,
    fresh: impl FnOnce() -> Vec<u8>,
    uuids: &dyn UuidSource,
) -> io::Result<Vec<u8>> {
    match fs::read(path) {
        Ok(bytes) if !bytes.is_empty() => return Ok(bytes),
        // Older versions could leave an empty file, which is never usable. Only a file seen
        // empty is removed: one that was missing may be another process's by now.
        Ok(_) => match fs::remove_file(path) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        },
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        Err(_) => {}
    }
    publish(path, &fresh(), uuids)?;
    read_filled(path)?.ok_or_else(|| io::Error::other("empty after it was written"))
}

/// `<state_dir>/secrets/server-signing-key.bin`. The directory is only for its
/// owner, also when it existed with wider permissions.
pub(crate) fn signing_key(
    state_dir: &Path,
    random: &dyn Random,
    uuids: &dyn UuidSource,
) -> Result<Vec<u8>, FileError> {
    let directory = state_dir.join("secrets");
    DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&directory)
        .and_then(|()| fs::set_permissions(&directory, Permissions::from_mode(0o700)))
        .map_err(failed("secrets directory", &directory))?;
    let path = directory.join("server-signing-key.bin");
    let fresh = || {
        let mut key = vec![0; KEY_BYTES];
        random.fill(&mut key);
        key
    };
    get_or_create(&path, fresh, uuids).map_err(failed("signing key", &path))
}

/// The id of this environment, `<state_dir>/environment-id`; made on the first
/// start. Whoever asks first creates it.
pub fn environment_id(state_dir: &Path, uuids: &dyn UuidSource) -> Result<String, FileError> {
    let path = state_dir.join("environment-id");
    let create = || -> io::Result<String> {
        fs::create_dir_all(state_dir)?;
        let fresh = || format!("{}\n", uuids.v4()).into_bytes();
        let mut text = String::from_utf8_lossy(&get_or_create(&path, fresh, uuids)?).into_owned();
        if talia_prims::js::trim(&text).is_empty() {
            fs::remove_file(&path)?;
            text = String::from_utf8_lossy(&get_or_create(&path, fresh, uuids)?).into_owned();
        }
        Ok(talia_prims::js::trim(&text).to_owned())
    };
    create().map_err(failed("environment id", &path))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU8, Ordering};

    use super::*;

    /// Different bytes and ids each time.
    #[derive(Default)]
    struct Counting(AtomicU8);

    impl Random for Counting {
        fn next_f64(&self) -> f64 {
            unreachable!()
        }
        fn fill(&self, bytes: &mut [u8]) {
            bytes.fill(self.0.fetch_add(1, Ordering::Relaxed) + 1);
        }
    }

    impl UuidSource for Counting {
        fn v4(&self) -> String {
            format!("id-{}", self.0.fetch_add(1, Ordering::Relaxed))
        }
        fn v7(&self) -> String {
            unreachable!()
        }
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn only_the_owner_can_read_the_key() {
        let state = tempfile::tempdir().unwrap();
        let chance = Counting::default();
        let key = signing_key(state.path(), &chance, &chance).unwrap();
        assert_eq!(key.len(), KEY_BYTES);
        let secrets = state.path().join("secrets");
        assert_eq!(mode(&secrets), 0o700);
        assert_eq!(mode(&secrets.join("server-signing-key.bin")), 0o600);
        // Nothing else is left beside it.
        assert_eq!(fs::read_dir(&secrets).unwrap().count(), 1);
        assert_eq!(signing_key(state.path(), &chance, &chance).unwrap(), key);
    }

    #[test]
    fn a_directory_open_to_others_is_closed() {
        let state = tempfile::tempdir().unwrap();
        let secrets = state.path().join("secrets");
        fs::create_dir(&secrets).unwrap();
        fs::set_permissions(&secrets, Permissions::from_mode(0o755)).unwrap();
        let chance = Counting::default();
        signing_key(state.path(), &chance, &chance).unwrap();
        assert_eq!(mode(&secrets), 0o700);
    }

    #[test]
    fn an_empty_key_is_never_used() {
        let state = tempfile::tempdir().unwrap();
        let secrets = state.path().join("secrets");
        fs::create_dir(&secrets).unwrap();
        fs::write(secrets.join("server-signing-key.bin"), "").unwrap();
        let chance = Counting::default();
        let key = signing_key(state.path(), &chance, &chance).unwrap();
        assert_eq!(key.len(), KEY_BYTES);
        assert_eq!(mode(&secrets.join("server-signing-key.bin")), 0o600);
    }

    #[test]
    fn servers_that_start_together_agree_on_the_key() {
        let state = tempfile::tempdir().unwrap();
        let chance = Counting::default();
        let keys: Vec<Vec<u8>> = std::thread::scope(|scope| {
            let start = || signing_key(state.path(), &chance, &chance).unwrap();
            let threads: Vec<_> = (0..8).map(|_| scope.spawn(start)).collect();
            threads.into_iter().map(|one| one.join().unwrap()).collect()
        });
        assert!(keys.iter().all(|key| *key == keys[0]));
    }

    #[test]
    fn the_environment_keeps_its_id() {
        let state = tempfile::tempdir().unwrap();
        let chance = Counting::default();
        let id = environment_id(state.path(), &chance).unwrap();
        assert_eq!(environment_id(state.path(), &chance).unwrap(), id);
        fs::write(state.path().join("environment-id"), " \n").unwrap();
        let fresh = environment_id(state.path(), &chance).unwrap();
        assert!(!fresh.is_empty() && fresh != id);
    }

    #[test]
    fn an_error_does_not_say_what_the_key_is() {
        let state = tempfile::tempdir().unwrap();
        fs::write(state.path().join("secrets"), "not a directory").unwrap();
        let chance = Counting::default();
        let error = signing_key(state.path(), &chance, &chance).unwrap_err();
        assert!(error.to_string().starts_with("secrets directory at "));
    }
}
