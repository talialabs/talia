//! The Dock of a Mac keeps the picture of an app that is kept in it, also when the app gets another
//! icon. Tried on macOS 15, 26 and 27: neither a new build number nor another name of the icon's file,
//! a new entry in the system's register or a restart of the Dock changes that. An entry without the
//! Dock's own mark of the file does.
//!
//! talia's icon became the letter t with 0.1.0-rehearsal.46. Who has the old one in the Dock is told
//! once ([`Seen::is_old`]), and with a press talia's own entry is made anew (`dock_icon/entry.js`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Deserialize;

use crate::snapshot::run;
use crate::time::Millis;

/// When the building of the first version with the letter t began, 2026-12-27T13:28Z: an app that was
/// made before has the old icon.
pub const MADE_FROM: Millis = 1_798_378_080_000;
/// When that version was given out, 2026-12-27T14:10Z: who has talia only since then never had
/// another icon.
pub const GIVEN_FROM: Millis = 1_798_380_600_000;

const SCRIPT: &str = include_str!("dock_icon/entry.js");
const LOOK: Duration = Duration::from_secs(20);
/// The script waits for the Dock to come back, four times at most, some twelve seconds each.
const RENEW: Duration = Duration::from_secs(90);

/// What the Dock has of this app.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Seen {
    /// Somebody else decides what is in it.
    pub managed: bool,
    /// How many entries it has.
    pub kept: usize,
    /// When the app was made that each entry was made for, where the entry says so. That stays
    /// through updates of the app and restarts of the Dock.
    pub made: Vec<Option<Millis>>,
}

impl Seen {
    /// Whether that is possible at all. Else the Dock need not be asked.
    #[must_use]
    pub fn may_be_old(since: Option<Millis>) -> bool {
        since.is_some_and(|since| since < GIVEN_FROM)
    }

    /// Whether the Dock has the picture from before the letter t. `since`: when talia was first on
    /// this computer. An entry that was made for a later app has the new one: the person has put it
    /// there anew.
    #[must_use]
    pub fn is_old(&self, since: Option<Millis>) -> bool {
        let entry_is = |made: &Option<Millis>| made.is_none_or(|made| made < MADE_FROM);
        !self.managed && Self::may_be_old(since) && self.made.iter().any(entry_is)
    }
}

#[derive(Deserialize)]
struct Renewed {
    done: bool,
    why: String,
}

/// The Dock, as the Mac's own `osascript` reaches it.
#[derive(Clone, Debug)]
pub struct Dock {
    pub osascript: PathBuf,
}

impl Dock {
    /// None where there is no Dock.
    #[must_use]
    pub fn here() -> Option<Self> {
        cfg!(target_os = "macos").then(|| Self {
            osascript: "/usr/bin/osascript".into(),
        })
    }

    fn ask(&self, what: &str, app: &Path, limit: Duration) -> Result<String, String> {
        let app = app.to_str().ok_or("the app's path is no text")?;
        let args = ["-l", "JavaScript", "-", what, app];
        run(&self.osascript, &args, SCRIPT, limit)
    }

    /// What it has of the app at `app`. Blocks.
    ///
    /// # Errors
    /// When that cannot be found out.
    pub fn look(&self, app: &Path) -> Result<Seen, String> {
        let said = self.ask("look", app, LOOK)?;
        serde_json::from_str(said.trim()).map_err(|error| error.to_string())
    }

    /// Makes the app's entry anew, in the same place, and has the Dock begin anew. Blocks for some
    /// seconds; it is done to the end also when this app is gone before.
    ///
    /// # Errors
    /// When it was not done: then the Dock has again what it had.
    pub fn renew(&self, app: &Path) -> Result<(), String> {
        let said = self.ask("renew", app, RENEW)?;
        let renewed: Renewed =
            serde_json::from_str(said.trim()).map_err(|error| error.to_string())?;
        if renewed.done {
            Ok(())
        } else {
            Err(renewed.why)
        }
    }
}
