//! The two files auth reads at start: the key that signs tokens and the id of
//! this environment. Upstream: `ServerSecretStore.ts`, `ServerEnvironment.ts`.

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
/// that no reader sees half of it. An existing file stays as it is.
fn publish(path: &Path, contents: &[u8], uuids: &dyn UuidSource) -> io::Result<()> {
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
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
        other => other,
    }
}

/// Reads the file, or fills it with `fresh`. Whoever writes first wins: another
/// process may start in the same directory.
fn get_or_create(
    path: &Path,
    fresh: impl FnOnce() -> Vec<u8>,
    uuids: &dyn UuidSource,
) -> io::Result<Vec<u8>> {
    if let Some(bytes) = read_filled(path)? {
        return Ok(bytes);
    }
    // Older versions could leave an empty file, which is never usable.
    match fs::remove_file(path) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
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
