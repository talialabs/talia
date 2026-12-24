//! The words the sidebar's search was used for, kept on this device for every server, as the web
//! app keeps them in its browser (`searchQueryHistory.ts`, `searchQueryHistoryStore.ts`). Only
//! what was typed: never a result, a thread or a server.

use std::io;

use serde_json::Value;

use crate::store::Store;

const FILE: &str = "thread-search-history.json";
/// The most searches kept.
const KEPT: usize = 10;

/// Without the space around it, as JavaScript's `trim` finds it.
fn trimmed(words: &str) -> &str {
    words.trim_matches(|one: char| (one.is_whitespace() && one != '\u{85}') || one == '\u{feff}')
}

/// The history after a search for `words`: they stand first, once (`rememberSearchQuery`).
#[must_use]
pub fn remember(history: &[String], words: &str) -> Vec<String> {
    let words = trimmed(words);
    if words.is_empty() {
        return history.to_vec();
    }
    let rest = history.iter().filter(|one| *one != words).cloned();
    std::iter::once(words.to_owned())
        .chain(rest)
        .take(KEPT)
        .collect()
}

/// What was kept, as far as it is a history (`readSearchQueryHistory`).
#[must_use]
pub fn read(kept: &Value) -> Vec<String> {
    let mut read: Vec<String> = Vec::new();
    for one in kept.as_array().into_iter().flatten() {
        let words = one.as_str().map(trimmed).unwrap_or_default();
        if !words.is_empty() && !read.iter().any(|known| known == words) {
            read.push(words.to_owned());
        }
    }
    read.truncate(KEPT);
    read
}

impl Store {
    /// The last searches, the newest first.
    #[must_use]
    pub fn search_history(&self) -> Vec<String> {
        let kept = std::fs::read(self.folder().join(FILE)).ok();
        let kept = kept.and_then(|kept| serde_json::from_slice(&kept).ok());
        kept.map(|kept| read(&kept)).unwrap_or_default()
    }

    /// Writes the history that `change` makes of the one on the disk. None keeps no file.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn change_search_history(
        &self,
        change: impl FnOnce(Vec<String>) -> Vec<String>,
    ) -> io::Result<()> {
        let _lock = self.hold_choices()?;
        let history = change(self.search_history());
        if history.is_empty() {
            return match std::fs::remove_file(self.folder().join(FILE)) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        }
        let text = talia_json::stringify(&Value::from(history));
        self.put_file(FILE, text.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(value: &Value) -> Vec<String> {
        serde_json::from_value(value.clone()).expect("words")
    }

    #[test]
    fn searches_are_kept_as_the_web_app_keeps_them() {
        let expected: Value = serde_json::from_str(include_str!(
            "../tests/upstream/expected/search-history.json"
        ))
        .expect("json");
        let cases = expected["remember"].as_array().expect("cases");
        assert!(cases.len() > 8);
        for case in cases {
            let words_of = case["value"].as_str().expect("words");
            assert_eq!(
                remember(&words(&case["history"]), words_of),
                words(&case["after"]),
                "{case}"
            );
        }
        let cases = expected["read"].as_array().expect("cases");
        assert!(cases.len() > 6);
        for case in cases {
            assert_eq!(read(&case["kept"]), words(&case["read"]), "{case}");
        }
    }

    #[test]
    fn the_history_outlives_the_app_and_goes_with_its_last_word() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        for one in ["lamp", "fog", "lamp"] {
            store
                .change_search_history(|history| remember(&history, one))
                .expect("written");
        }
        assert_eq!(Store::new(folder.path()).search_history(), ["lamp", "fog"]);
        store
            .change_search_history(|_| Vec::new())
            .expect("forgotten");
        assert!(!folder.path().join(FILE).exists());
        store
            .change_search_history(|_| Vec::new())
            .expect("nothing to forget");
    }
}
