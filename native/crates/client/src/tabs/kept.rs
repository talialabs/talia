//! What this device keeps of its tabs over a restart: what is open, and what was closed last.

use std::io;

use serde_json::{Value, json};

use super::{Content, Ids, Layout};
use crate::Store;

const FILE: &str = "tabs.json";
/// How many closed tabs are remembered (`useClosedViewStore`).
const CLOSED: usize = 20;

/// A tab that was closed, and where it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Closed {
    pub content: Content,
    pub pane: String,
    pub index: usize,
}

/// The closed tabs, the last one first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClosedTabs(Vec<Closed>);

impl ClosedTabs {
    pub fn remember(&mut self, closed: Closed) {
        self.forget(&closed.content);
        self.0.insert(0, closed);
        self.0.truncate(CLOSED);
    }

    pub fn forget(&mut self, content: &Content) {
        let key = content.key();
        self.0.retain(|one| one.content.key() != key);
    }

    /// Takes the last closed tab that can be opened again (`planNextReopen`): what is open already
    /// is forgotten on the way, and what is not `there` now is passed over.
    pub fn take(&mut self, layout: &Layout, there: impl Fn(&Content) -> bool) -> Option<Closed> {
        self.0
            .retain(|one| layout.find_content(&one.content).is_none());
        let index = self.0.iter().position(|one| there(&one.content))?;
        Some(self.0.remove(index))
    }

    fn json(&self) -> Value {
        let one = |one: &Closed| json!({"content": one.content.json(), "paneId": one.pane, "index": one.index});
        self.0.iter().map(one).collect()
    }

    fn read(value: &Value, ids: Ids) -> Self {
        let read = |one: &Value| {
            Some(Closed {
                content: Content::read(&one["content"], &mut *ids)?,
                pane: one["paneId"].as_str()?.to_owned(),
                index: usize::try_from(one["index"].as_u64()?).ok()?,
            })
        };
        let list = value.as_array().into_iter().flatten();
        Self(list.filter_map(read).collect())
    }
}

impl Store {
    /// The tabs of the last time. None on the first start, or when they cannot be read.
    pub fn tabs(&self, ids: Ids) -> Option<(Layout, ClosedTabs)> {
        let text = std::fs::read_to_string(self.folder().join(FILE)).ok()?;
        let kept: Value = serde_json::from_str(&text).ok()?;
        let layout = kept.get("layout")?;
        Some((
            Layout::read(layout, ids),
            ClosedTabs::read(&kept["closed"], ids),
        ))
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_tabs(&self, layout: &Layout, closed: &ClosedTabs) -> io::Result<()> {
        std::fs::create_dir_all(self.folder())?;
        let value = json!({"layout": layout.json(), "closed": closed.json()});
        // In one step: a write that is cut off must not cost the user the tabs.
        let new = self.folder().join("tabs.json.new");
        std::fs::write(&new, talia_json::stringify(&value))?;
        std::fs::rename(new, self.folder().join(FILE))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{NewTabAt, Open, Target, ThreadRef};
    use super::*;

    fn chat(thread: &str) -> Content {
        Content::Chat(Target::Thread(ThreadRef {
            environment: "here".into(),
            thread: thread.into(),
        }))
    }

    fn closed(thread: &str) -> Closed {
        Closed {
            content: chat(thread),
            pane: "pane-1".into(),
            index: 1,
        }
    }

    #[test]
    fn tabs_and_closed_tabs_are_there_after_a_restart() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        let mut count = 0;
        let mut ids = |kind: &str| {
            count += 1;
            format!("{kind}-{count}")
        };
        assert_eq!(store.tabs(&mut ids), None);
        let mut layout = Layout::new(&mut ids);
        layout.show(chat("a"), &mut ids);
        layout.open(chat("b"), Open::NewColumn, NewTabAt::AfterCurrent, &mut ids);
        let mut gone = ClosedTabs::default();
        gone.remember(closed("c"));
        store.keep_tabs(&layout, &gone).unwrap();
        assert_eq!(store.tabs(&mut ids), Some((layout, gone)));
        std::fs::write(store.folder().join(FILE), "{").unwrap();
        assert_eq!(store.tabs(&mut ids), None);
    }

    #[test]
    fn the_last_closed_tab_that_is_still_there_comes_back() {
        let mut count = 0;
        let mut ids = |kind: &str| {
            count += 1;
            format!("{kind}-{count}")
        };
        let mut layout = Layout::new(&mut ids);
        layout.show(chat("open"), &mut ids);
        let mut gone = ClosedTabs::default();
        for thread in ["a", "b", "away", "open", "a"] {
            gone.remember(closed(thread));
        }
        let mut next = || gone.take(&layout, |content| *content != chat("away"));
        assert_eq!(next(), Some(closed("a")));
        assert_eq!(next(), Some(closed("b")));
        assert_eq!(next(), None);
        // It is passed over, not forgotten: its server may only be out of reach.
        assert_eq!(gone.take(&layout, |_| true), Some(closed("away")));
        for index in 0..30 {
            gone.remember(closed(&index.to_string()));
        }
        assert_eq!(gone.0.len(), CLOSED);
    }
}
