//! How often a version was fetched unasked: once, and once more a day later. After that only a
//! press fetches it (`updateDownloadAttempts` of upstream's `DesktopUpdates.ts`). It is written
//! down before the first byte, so that an app that ends meanwhile does not begin again each time.

use std::io;

use serde::{Deserialize, Serialize};

use crate::store::Store;
use crate::time::Millis;

const FILE: &str = "update-downloads.json";
const AGAIN: Millis = 24 * 60 * 60 * 1_000;
const MOST: usize = 8;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Attempt {
    version: String,
    /// None when both were used.
    retry_at: Option<Millis>,
}

/// Whether `version` may be fetched now, and if so, that it is. `asked`: a person pressed.
#[must_use]
pub fn begin(store: &Store, version: &str, asked: bool, now: Millis) -> bool {
    let begun = change(store, version, |before| {
        let too_early = |before: &Attempt| before.retry_at.is_none_or(|at| now < at);
        if !asked && before.is_some_and(too_early) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        Ok(Some(Attempt {
            version: version.to_owned(),
            retry_at: before.is_none().then(|| now.saturating_add(AGAIN)),
        }))
    });
    // What cannot be written down is only done when asked for.
    asked || begun.is_ok()
}

/// It lies ready: a later loss of it does not count against it.
pub fn done(store: &Store, version: &str) {
    let _ = change(store, version, |_| Ok(None));
}

fn change(
    store: &Store,
    version: &str,
    then: impl FnOnce(Option<&Attempt>) -> io::Result<Option<Attempt>>,
) -> io::Result<()> {
    let path = store.folder().join(FILE);
    let before: Vec<Attempt> = match std::fs::read(&path) {
        // What cannot be understood counts as nothing.
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(error),
    };
    let mine = before.iter().find(|one| one.version == version);
    let mut all: Vec<Attempt> = then(mine)?.into_iter().collect();
    all.extend(before.into_iter().filter(|one| one.version != version));
    all.truncate(MOST);
    std::fs::create_dir_all(store.folder())?;
    let new = store.folder().join(format!("{FILE}.new"));
    std::fs::write(&new, serde_json::to_vec(&all)?)?;
    std::fs::rename(new, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unasked_once_and_once_more_a_day_later_and_when_asked_always() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        let unasked = |version, now| begin(&store, version, false, now);
        assert!(unasked("0.2.0", 1_000));
        assert!(!unasked("0.2.0", 1_000 + AGAIN - 1));
        assert!(unasked("0.3.0", 2_000));
        assert!(unasked("0.2.0", 1_000 + AGAIN));
        assert!(!unasked("0.2.0", 1_000 + 9 * AGAIN));
        assert!(begin(&store, "0.2.0", true, 1_000 + 9 * AGAIN));
        assert!(!unasked("0.2.0", 1_000 + 99 * AGAIN));
        done(&store, "0.2.0");
        assert!(unasked("0.2.0", 0));
    }

    #[test]
    fn what_cannot_be_written_down_is_not_done_unasked() {
        let home = tempfile::tempdir().unwrap();
        let file = home.path().join("file");
        std::fs::write(&file, "").unwrap();
        let store = Store::new(file.join("below"));
        assert!(!begin(&store, "0.2.0", false, 0));
        assert!(begin(&store, "0.2.0", true, 0));
    }
}
