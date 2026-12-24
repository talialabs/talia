//! What this device keeps of its split terminal tabs over a restart, for each server and thread,
//! with the fields of the web app's panel surface (`rightPanelStore`): the parts, the one in use
//! and which way they stand. The parts are of equal size there, so no sizes are kept.

use std::io;

use serde_json::{Map, Value, json};

use crate::Store;
use crate::device::set_aside_unless;

const FILE: &str = "terminals.json";

/// One split tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Split {
    pub thread: String,
    pub tab: String,
    pub parts: Vec<String>,
    pub active: String,
    /// One under another, not beside.
    pub vertical: bool,
}

impl Split {
    fn json(&self) -> Value {
        let direction = if self.vertical {
            "vertical"
        } else {
            "horizontal"
        };
        json!({
            "terminalIds": self.parts,
            "activeTerminalId": self.active,
            "splitDirection": direction,
        })
    }

    fn read(thread: &str, tab: &str, value: &Value) -> Option<Self> {
        let ids = value["terminalIds"].as_array()?.iter();
        let parts: Vec<String> = ids.filter_map(Value::as_str).map(str::to_owned).collect();
        let first = parts.first()?;
        let active = value["activeTerminalId"].as_str();
        let active = active.filter(|active| parts.iter().any(|one| one == active));
        Some(Self {
            thread: thread.to_owned(),
            tab: tab.to_owned(),
            active: active.unwrap_or(first).to_owned(),
            vertical: value["splitDirection"] == "vertical",
            parts,
        })
    }
}

impl Store {
    /// Of each server, by its id.
    fn all_splits(&self) -> Map<String, Value> {
        let text = std::fs::read_to_string(self.folder().join(FILE)).unwrap_or_default();
        serde_json::from_str(&text).unwrap_or_default()
    }

    /// The split tabs of the last time at a server.
    #[must_use]
    pub fn terminal_splits(&self, environment: &str) -> Vec<Split> {
        let all = self.all_splits();
        let threads = all.get(environment).and_then(Value::as_object);
        let threads = threads.into_iter().flatten();
        let splits = threads.flat_map(|(thread, tabs)| {
            let tabs = tabs.as_object().into_iter().flatten();
            tabs.filter_map(move |(tab, value)| Split::read(thread, tab, value))
        });
        splits.collect()
    }

    /// Keeps these as all the split tabs of a server.
    ///
    /// # Errors
    /// When the file cannot be written.
    pub fn keep_terminal_splits(&self, environment: &str, splits: &[Split]) -> io::Result<()> {
        std::fs::create_dir_all(self.folder())?;
        let mut threads = Map::new();
        for split in splits {
            let tabs = threads
                .entry(split.thread.clone())
                .or_insert_with(|| json!({}));
            tabs[&split.tab] = split.json();
        }
        let mut all = self.all_splits();
        all.insert(environment.to_owned(), Value::Object(threads));
        set_aside_unless(&self.folder().join(FILE), |old| {
            serde_json::from_slice::<Map<String, Value>>(old).is_ok()
        })?;
        // In one step: a write that is cut off must not cost the user the splits.
        let new = self.folder().join("terminals.json.new");
        std::fs::write(&new, talia_json::stringify(&Value::Object(all)))?;
        std::fs::rename(new, self.folder().join(FILE))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_that_cannot_be_read_are_set_aside_before_the_next_ones() {
        let folder = tempfile::tempdir().unwrap();
        let store = Store::new(folder.path().to_path_buf());
        let half = r#"{"here":{"a":{"term-1""#;
        std::fs::write(folder.path().join(FILE), half).unwrap();
        store.keep_terminal_splits("there", &[]).unwrap();
        let aside = folder.path().join(format!("{FILE}.bad"));
        assert_eq!(std::fs::read_to_string(aside).expect("set aside"), half);
    }

    #[test]
    fn splits_are_kept_for_each_server_and_thread() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        let split = Split {
            thread: "a".to_owned(),
            tab: "term-1".to_owned(),
            parts: vec!["term-1".to_owned(), "term-2".to_owned()],
            active: "term-2".to_owned(),
            vertical: true,
        };
        store
            .keep_terminal_splits("here", std::slice::from_ref(&split))
            .unwrap();
        store.keep_terminal_splits("there", &[]).unwrap();
        assert_eq!(store.terminal_splits("here"), [split]);
        assert_eq!(store.terminal_splits("there"), []);
    }
}
