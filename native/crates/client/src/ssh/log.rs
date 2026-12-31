//! `connections.log` in the app's folder: each connection over SSH that ended, each try and what came
//! of it, to look up afterwards why a machine was away. A machine is there by the first letters of
//! its server's id, never by its name, and nothing of what `ssh` or a person said.

use std::fs::OpenOptions;
use std::io::{self, Write as _};

use crate::store::Store;
use crate::time::Millis;
use crate::usage::iso;

const FILE: &str = "connections.log";
/// What was written before the file got this long is kept beside it, once.
const LONGEST: u64 = 512 * 1024;

/// One line. A second running app may write at the same time, so it goes there in one piece.
///
/// # Errors
/// When it cannot be written.
pub fn note(store: &Store, now: Millis, environment_id: &str, what: &str) -> io::Result<()> {
    store.make_folder()?;
    let file = store.folder().join(FILE);
    if std::fs::metadata(&file).is_ok_and(|data| data.len() > LONGEST) {
        std::fs::rename(&file, store.folder().join(format!("{FILE}.old")))?;
    }
    let letters = environment_id.chars();
    let machine: String = { letters.filter(char::is_ascii_alphanumeric) }
        .take(8)
        .collect();
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let line = format!("{} ssh {machine} {what}\n", iso(now));
    options.open(file)?.write_all(line.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_stays_short_and_names_no_machine_whole() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path().join("app"));
        note(&store, 0, "0a1b2c3d-4e5f-6071", "connected").unwrap();
        let file = folder.path().join("app").join(FILE);
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text, "1970-01-01T00:00:00.000Z ssh 0a1b2c3d connected\n");

        let long = usize::try_from(LONGEST).unwrap() + 1;
        std::fs::write(&file, "x".repeat(long)).unwrap();
        note(&store, 0, "0a1b2c3d", "ended").unwrap();
        assert!(
            std::fs::read_to_string(&file)
                .unwrap()
                .ends_with("0a1b2c3d ended\n")
        );
        assert!(std::fs::metadata(&file).unwrap().len() < 100);
        assert!(folder.path().join("app/connections.log.old").exists());
    }
}
