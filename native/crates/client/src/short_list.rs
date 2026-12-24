//! What this device keeps of the short thread list: which sections are closed, the pinned groups
//! in their order, and when the app was last used. The web app has a key of the browser's store
//! for each.

use std::io;

use serde::{Deserialize, Serialize};

use crate::Store;
use crate::shell::inbox::{Expiry, Kind};
use crate::store::write_whole;
use crate::time::Millis;

const FILE: &str = "short-list.json";

/// Which list of threads the sidebar shows: `"short"`, else the cards.
pub const CHOICE: &str = "sidebarThreadList";
pub const SHORT: &str = "short";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Kept {
    closed: Vec<String>,
    /// None until every server has sent its list once ([`crate::shell::inbox::first_pinned_groups`]).
    pub pinned_groups: Option<Vec<String>>,
    last_used: Option<Millis>,
    unread_before: Millis,
}

/// What a section is called where it is kept. Snoozed and Settled are closed at every start.
fn name(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::Pinned => Some("pinned"),
        Kind::NeedsYou => Some("needs"),
        Kind::Idle => Some("idle"),
        Kind::Drafts => Some("drafts"),
        Kind::Working => Some("working"),
        Kind::Group | Kind::Folders | Kind::Snoozed | Kind::Settled => None,
    }
}

impl Kept {
    #[must_use]
    pub fn is_closed(&self, kind: Kind) -> bool {
        name(kind).is_some_and(|name| self.closed.iter().any(|one| one == name))
    }

    #[must_use]
    pub fn closed_count(&self) -> usize {
        self.closed.len()
    }

    pub fn set_closed(&mut self, kind: Kind, closed: bool) {
        let Some(name) = name(kind) else { return };
        self.closed.retain(|one| one != name);
        if closed {
            self.closed.push(name.to_owned());
        }
    }

    /// Results up to this moment no longer ask to be seen.
    #[must_use]
    pub fn unread_before(&self) -> Millis {
        self.unread_before
    }

    /// Whether a use of the app was ever kept.
    #[must_use]
    pub fn is_used(&self) -> bool {
        self.last_used.is_some()
    }

    /// The app is used. Whether there is something new to keep.
    pub fn used(&mut self, now: Millis) -> bool {
        let kept = self.last_used.map(|last_used| Expiry {
            last_used,
            before: self.unread_before,
        });
        let Some(new) = Expiry::used(kept, now) else {
            return false;
        };
        self.last_used = Some(new.last_used);
        self.unread_before = new.before;
        true
    }
}

impl Store {
    #[must_use]
    pub fn short_list(&self) -> Kept {
        let kept = std::fs::read(self.folder().join(FILE)).ok();
        kept.and_then(|kept| serde_json::from_slice(&kept).ok())
            .unwrap_or_default()
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_short_list(&self, kept: &Kept) -> io::Result<()> {
        self.make_folder()?;
        let kept = serde_json::to_value(kept).map_err(io::Error::other)?;
        let kept = talia_json::stringify(&kept);
        write_whole(&self.folder().join(FILE), kept.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_short_list_was_like_is_there_at_the_next_start() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().to_path_buf());
        let mut kept = store.short_list();
        assert!(!kept.is_closed(Kind::Idle));
        kept.set_closed(Kind::Idle, true);
        kept.set_closed(Kind::Settled, true);
        kept.pinned_groups = Some(vec!["g".to_owned()]);
        assert!(kept.used(1_000));
        assert!(
            !kept.used(2_000),
            "a second later there is nothing to write"
        );
        store.keep_short_list(&kept).expect("kept");
        let mut again = store.short_list();
        assert_eq!(again, kept);
        assert!(again.is_closed(Kind::Idle) && !again.is_closed(Kind::Settled));
        let later = 1_000 + crate::shell::inbox::EXPIRY_GAP;
        assert!(again.used(later));
        assert_eq!(again.unread_before(), later);
        again.set_closed(Kind::Idle, false);
        assert!(!again.is_closed(Kind::Idle));
    }
}
