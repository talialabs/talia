//! Tidying the thread list: selecting several threads and what is done with them at once
//! (`threadSelectionStore.ts`, `handleMultiSelectContextMenu`).

use crate::shell::ThreadRow;
use crate::time::Millis;

/// The threads that are selected, in the order in which they were picked, and the one a range
/// begins at.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    picked: Vec<String>,
    anchor: Option<String>,
}

impl Selection {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.picked.is_empty()
    }

    #[must_use]
    pub fn contains(&self, thread: &str) -> bool {
        self.picked.iter().any(|one| one == thread)
    }

    #[must_use]
    pub fn ids(&self) -> &[String] {
        &self.picked
    }

    #[must_use]
    pub fn anchor(&self) -> Option<&str> {
        self.anchor.as_deref()
    }

    fn add(&mut self, thread: &str) {
        if !self.contains(thread) {
            self.picked.push(thread.to_owned());
        }
    }

    /// A press with ⌘ or Ctrl. `open`: the open thread, while the list shows it: it looks
    /// selected, so a new selection starts from it.
    pub fn toggle(&mut self, thread: &str, open: Option<&str>) {
        match open {
            Some(open) if self.picked.is_empty() && open != thread => {
                self.add(open);
                self.add(thread);
            }
            _ if self.contains(thread) => self.picked.retain(|one| one != thread),
            _ => self.add(thread),
        }
        if self.contains(thread) {
            self.anchor = Some(thread.to_owned());
        } else if self.anchor.as_deref() == Some(thread) {
            self.anchor = None;
        }
    }

    /// A press with Shift. `order`: the rows of the list as they are shown.
    pub fn range_to(&mut self, thread: &str, order: &[&str], open: Option<&str>) {
        let anchor = if self.picked.is_empty() {
            open
        } else {
            self.anchor.as_deref()
        };
        let place = |id: &str| order.iter().position(|one| *one == id);
        let ends = anchor.and_then(|anchor| {
            let (from, to) = (place(anchor)?, place(thread)?);
            Some((anchor.to_owned(), from.min(to), from.max(to)))
        });
        let Some((anchor, start, end)) = ends else {
            self.add(thread);
            self.anchor = Some(thread.to_owned());
            return;
        };
        for id in &order[start..=end] {
            self.add(id);
        }
        self.anchor = Some(anchor);
    }

    pub fn clear(&mut self) {
        self.picked.clear();
        self.anchor = None;
    }

    /// Takes out those `gone` says.
    pub fn remove(&mut self, gone: impl Fn(&str) -> bool) {
        self.picked.retain(|one| !gone(one));
        if self.anchor.as_deref().is_some_and(gone) {
            self.anchor = None;
        }
    }
}

/// An entry of the menu of several threads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Several {
    Unpin,
    Snooze,
    Settle,
    MarkUnread,
    RegenerateTitle,
    Delete,
}

/// One line of the menu of several threads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub action: Several,
    pub words: String,
    pub enabled: bool,
    /// A line is drawn above it.
    pub separated: bool,
}

/// The threads of `rows` that an entry is done to.
#[must_use]
pub fn targets<'a>(action: Several, rows: &[&'a ThreadRow]) -> Vec<&'a ThreadRow> {
    let keep = |row: &ThreadRow| match action {
        Several::Unpin => row.pinned,
        Several::Settle => !row.settled,
        Several::MarkUnread => row.can_mark_unread && row.can_archive,
        Several::RegenerateTitle => !row.retitling,
        Several::Snooze | Several::Delete => true,
    };
    rows.iter().copied().filter(|row| keep(row)).collect()
}

/// The menu of `rows`, in the web app's order. `titles`: the server writes titles. Groups of
/// threads are a Labs feature this app has not got.
#[must_use]
pub fn entries(rows: &[&ThreadRow], now: Millis, titles: bool) -> Vec<Entry> {
    let count = |action| targets(action, rows).len();
    let mut all = Vec::new();
    let mut entry = |action, words: String, enabled, separated| {
        all.push(Entry {
            action,
            words,
            enabled,
            separated,
        });
    };
    let pinned = count(Several::Unpin);
    if pinned > 0 {
        entry(Several::Unpin, format!("Unpin ({pinned})"), true, false);
    }
    if rows.iter().all(|row| row.can_snooze(now)) {
        entry(
            Several::Snooze,
            format!("Snooze ({})", rows.len()),
            true,
            false,
        );
    }
    let settling = count(Several::Settle);
    entry(
        Several::Settle,
        format!("Settle ({settling})"),
        settling > 0,
        false,
    );
    let unread = count(Several::MarkUnread);
    if unread > 0 {
        entry(
            Several::MarkUnread,
            format!("Mark unread ({unread})"),
            true,
            false,
        );
    }
    if titles && !rows.is_empty() {
        let free = count(Several::RegenerateTitle);
        let words = if free == 0 {
            format!("Regenerating… ({})", rows.len())
        } else {
            format!("Regenerate titles ({free})")
        };
        entry(Several::RegenerateTitle, words, free > 0, true);
    }
    entry(
        Several::Delete,
        format!("Delete ({})", rows.len()),
        true,
        true,
    );
    all
}

/// "Delete 3 threads?", what it says, and its button.
#[must_use]
pub fn delete_question(count: usize) -> (String, &'static str, &'static str) {
    if count == 1 {
        (
            "Delete 1 thread?".to_owned(),
            "This deletes the thread and its chat history. You can't undo this.",
            "Delete thread",
        )
    } else {
        (
            format!("Delete {count} threads?"),
            "This deletes these threads and their chat history. You can't undo this.",
            "Delete threads",
        )
    }
}

/// The titles of those that failed, to name them before what the server said.
#[must_use]
pub fn named(titles: &[&str], why: &str) -> String {
    let titles: Vec<String> = titles.iter().map(|title| format!("\"{title}\"")).collect();
    format!("{}: {why}", titles.join(", "))
}

/// The one toast of a snooze of several that failed in part or whole.
#[must_use]
pub fn snooze_failed(failed: usize, asked: usize) -> String {
    match failed {
        _ if failed == asked => "Failed to snooze threads".to_owned(),
        1 => "Failed to snooze 1 thread".to_owned(),
        _ => format!("Failed to snooze {failed} threads"),
    }
}

/// The one toast of new titles that failed (`titleRegenerationToast`).
#[must_use]
pub fn titles_failed(failed: usize, asked: usize) -> String {
    if asked == 1 {
        "Failed to regenerate thread title".to_owned()
    } else {
        format!("Failed to regenerate {failed} of {asked} thread titles")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    fn said(selection: &Selection) -> Value {
        let mut ids = selection.ids().to_vec();
        ids.sort();
        json!({"picked": ids, "anchor": selection.anchor()})
    }

    /// Random presses, as the web app's own store answers them.
    #[test]
    fn a_selection_is_the_web_apps() {
        let recorded: Value = serde_json::from_str(include_str!(
            "../tests/upstream/expected/tidy-selection.json"
        ))
        .expect("the recording");
        let order: Vec<&str> = { recorded["order"].as_array().expect("an order") }
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let walks = recorded["walks"].as_array().expect("walks");
        assert!(walks.len() > 20);
        for (walk, steps) in walks.iter().enumerate() {
            let mut selection = Selection::default();
            for (step, one) in steps.as_array().expect("steps").iter().enumerate() {
                let press = &one["press"];
                let (kind, thread) = (press[0].as_str(), press[1].as_str());
                let open = press[2].as_str();
                match (kind, thread) {
                    (Some("toggle"), Some(thread)) => selection.toggle(thread, open),
                    (Some("range"), Some(thread)) => selection.range_to(thread, &order, open),
                    (Some("clear"), _) => selection.clear(),
                    (Some("remove"), Some(thread)) => selection.remove(|one| one == thread),
                    other => panic!("an unknown press {other:?}"),
                }
                assert_eq!(said(&selection), one["after"], "walk {walk}, step {step}");
            }
        }
    }

    #[test]
    fn a_part_that_failed_is_named() {
        assert_eq!(
            named(&["Lamps", "Buoys"], "It is busy."),
            "\"Lamps\", \"Buoys\": It is busy."
        );
        assert_eq!(snooze_failed(2, 2), "Failed to snooze threads");
        assert_eq!(snooze_failed(1, 3), "Failed to snooze 1 thread");
        assert_eq!(
            titles_failed(2, 3),
            "Failed to regenerate 2 of 3 thread titles"
        );
        assert_eq!(delete_question(3).0, "Delete 3 threads?");
        assert_eq!(delete_question(1).2, "Delete thread");
    }
}
