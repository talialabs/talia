//! `keybindings.json` of the state folder (`keybindings.ts`): so far the files a
//! first start writes.

use std::fs;
use std::io;
use std::path::Path;

use crate::atomic::write_atomically;

/// What upstream writes on a first start, taken from it by
/// `tests/upstream/record.sh`.
const DEFAULTS: &str = include_str!("default-keybindings.json");
/// The ids of the defaults added after the first release, one a line. A first
/// start has them all already.
const LATE_DEFAULT_IDS: &str = include_str!("late-keybinding-ids");

/// The start of `syncDefaultKeybindingsOnStartup` for a folder without
/// `keybindings.json`. A file that is there is left as it is.
pub(crate) fn write_defaults_if_missing(state_dir: &Path) -> io::Result<()> {
    let config = state_dir.join("keybindings.json");
    if config.try_exists()? {
        return Ok(());
    }
    let migrations = state_dir.join("keybindings-migrations");
    let recorded = fs::read(&migrations).unwrap_or_default();
    let recorded = String::from_utf8_lossy(&recorded);

    write_atomically(&config, DEFAULTS.as_bytes())?;

    let mut ids: Vec<&str> = Vec::new();
    for id in recorded.split('\n').filter(|id| !id.is_empty()) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let applied = ids.len();
    for id in LATE_DEFAULT_IDS.lines() {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    // With nothing new to record, the file keeps the bytes it had.
    if ids.len() > applied {
        write_atomically(&migrations, format!("{}\n", ids.join("\n")).as_bytes())?;
    }
    Ok(())
}
