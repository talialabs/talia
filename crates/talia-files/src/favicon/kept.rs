//! Where each project's icon was last found, so a list of projects does not
//! search the disk again at every look (`ProjectFaviconResolver.ts`: ten
//! minutes, one for a project without an icon).

use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

const FOUND: Duration = Duration::from_secs(10 * 60);
const NONE: Duration = Duration::from_secs(60);
const CAPACITY: usize = 512;

struct Entry {
    root: String,
    named: Option<String>,
    found: Option<String>,
    at: Duration,
    /// When the file changed, with the version of it that this is said of.
    changed: Option<(String, Option<i64>)>,
}

/// The oldest first.
#[derive(Default)]
pub(crate) struct Kept(Mutex<VecDeque<Entry>>);

impl Kept {
    fn entries(&self) -> std::sync::MutexGuard<'_, VecDeque<Entry>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `None` when the disk has to be searched. An icon that is gone is
    /// looked for again.
    pub(crate) fn get(
        &self,
        root: &str,
        named: Option<&str>,
        now: Duration,
    ) -> Option<Option<String>> {
        let entries = self.entries();
        let entry = entries
            .iter()
            .find(|entry| entry.root == root && entry.named.as_deref() == named)?;
        let lasts = if entry.found.is_some() { FOUND } else { NONE };
        if now.saturating_sub(entry.at) >= lasts {
            return None;
        }
        let there = entry
            .found
            .as_deref()
            .is_none_or(|path| std::fs::metadata(path).is_ok_and(|info| info.is_file()));
        there.then(|| entry.found.clone())
    }

    pub(crate) fn keep(&self, root: &str, named: Option<&str>, found: Option<&str>, now: Duration) {
        let mut entries = self.entries();
        entries.retain(|entry| entry.root != root || entry.named.as_deref() != named);
        if entries.len() >= CAPACITY {
            entries.pop_front();
        }
        entries.push_back(Entry {
            root: root.to_owned(),
            named: named.map(str::to_owned),
            found: found.map(str::to_owned),
            at: now,
            changed: None,
        });
    }

    /// When this version of the icon changed; `None` when git was not asked yet.
    pub(crate) fn changed(
        &self,
        (root, named): (&str, Option<&str>),
        version: &str,
    ) -> Option<Option<i64>> {
        let entries = self.entries();
        let entry = entries
            .iter()
            .find(|entry| entry.root == root && entry.named.as_deref() == named)?;
        let (of, at) = entry.changed.as_ref()?;
        (of == version).then_some(*at)
    }

    pub(crate) fn keep_changed(
        &self,
        (root, named): (&str, Option<&str>),
        version: &str,
        at: Option<i64>,
    ) {
        let mut entries = self.entries();
        let entry = entries
            .iter_mut()
            .find(|entry| entry.root == root && entry.named.as_deref() == named);
        if let Some(entry) = entry {
            entry.changed = Some((version.to_owned(), at));
        }
    }

    /// The folder's files came anew, as with a clone.
    pub(crate) fn forget(&self, root: &str) {
        self.entries().retain(|entry| entry.root != root);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_is_kept_ten_minutes_and_a_miss_one() {
        let kept = Kept::default();
        let folder = tempfile::tempdir().expect("a folder");
        let icon = folder.path().join("favicon.svg");
        std::fs::write(&icon, "x").expect("an icon");
        let icon = icon.to_string_lossy().into_owned();
        let at = |seconds| Duration::from_secs(seconds);

        kept.keep("/a", None, Some(&icon), at(0));
        kept.keep("/b", None, None, at(0));
        assert_eq!(kept.get("/a", None, at(599)), Some(Some(icon.clone())));
        assert_eq!(kept.get("/a", None, at(600)), None);
        assert_eq!(kept.get("/a", Some("other.png"), at(0)), None);
        assert_eq!(kept.get("/b", None, at(59)), Some(None));
        assert_eq!(kept.get("/b", None, at(60)), None);
        let of = ("/a", None);
        assert_eq!(kept.changed(of, "v1"), None);
        kept.keep_changed(of, "v1", Some(7));
        assert_eq!(kept.changed(of, "v1"), Some(Some(7)));
        assert_eq!(kept.changed(of, "v2"), None, "another file");
        kept.keep("/a", None, Some(&icon), at(0));
        assert_eq!(kept.changed(of, "v1"), None, "asked again with the search");
        kept.forget("/b");
        assert_eq!(kept.get("/b", None, at(0)), None);
        std::fs::remove_file(&icon).expect("removed");
        assert_eq!(kept.get("/a", None, at(1)), None);
    }
}
