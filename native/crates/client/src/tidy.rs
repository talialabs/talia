//! Tidying the thread list: selecting several threads and what is done with them at once
//! (`threadSelectionStore.ts`, `handleMultiSelectContextMenu`), the list's width
//! (`threadSidebarWidth.ts`), the pages of the Settled shelf and the pin of a project.

use std::io;
use std::sync::Arc;

use serde_json::{Value, json};

use crate::Call;
use crate::shell::ThreadRow;
use crate::store::Store;
use crate::time::Millis;

/// The list's width until it is dragged, its least, and what the thread beside it keeps.
pub const LIST_WIDTH: f32 = 256.0;
const LEAST_WIDTH: f32 = 208.0;
const THREAD_WIDTH: f32 = 640.0;
/// A drag that goes this far in from the window's edge hides the list.
pub const HIDES_UNDER: f32 = LEAST_WIDTH / 4.0;

/// The settled threads the shelf shows before "Show more", and how many more that brings.
pub const SETTLED_FIRST: usize = 10;
pub const SETTLED_MORE: usize = 25;

/// The first `limit` of a shelf, and the open one if it is further down
/// (`deriveThreadListShelves`).
#[must_use]
pub fn page<T: Clone>(all: &[T], open: impl Fn(&T) -> bool, limit: usize) -> Vec<T> {
    let mut shown: Vec<T> = all.iter().take(limit).cloned().collect();
    shown.extend(all.iter().skip(limit).find(|one| open(one)).cloned());
    shown
}

/// The width the list has in a window of this width, when the user wants `wanted`.
#[must_use]
pub fn list_width(wanted: f32, window: f32) -> f32 {
    let most = (window.floor() - THREAD_WIDTH).max(LEAST_WIDTH);
    wanted.clamp(LEAST_WIDTH, most)
}

const FILE: &str = "list.json";

impl Store {
    /// The width the user last dragged the list to.
    #[must_use]
    pub fn list_width(&self) -> Option<f32> {
        let kept = std::fs::read_to_string(self.folder().join(FILE)).ok()?;
        let kept: Value = serde_json::from_str(&kept).ok()?;
        #[expect(clippy::cast_possible_truncation, reason = "a width in points")]
        let width = kept["width"].as_f64()? as f32;
        width.is_finite().then(|| width.max(LEAST_WIDTH))
    }

    /// `None` forgets it.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn keep_list_width(&self, width: Option<f32>) -> io::Result<()> {
        let file = self.folder().join(FILE);
        let Some(width) = width else {
            return match std::fs::remove_file(file) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        };
        std::fs::create_dir_all(self.folder())?;
        std::fs::write(file, talia_json::stringify(&json!({"width": width})))
    }
}

/// Lists a project first, or no longer (`useProjectPin`).
#[must_use]
pub fn pin_project(command: &str, project: &str, pinned: bool) -> Call {
    let payload = json!({
        "type": "project.update", "commandId": command, "projectId": project, "pinned": pinned,
    });
    Call::change("projects.mutate", payload)
}

/// A thread of one of the paired servers: two of them can have a thread of one id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pick {
    /// The environment of its server.
    pub server: Arc<str>,
    pub thread: String,
}

impl Pick {
    #[must_use]
    pub fn new(server: &str, thread: &str) -> Self {
        Self {
            server: Arc::from(server),
            thread: thread.to_owned(),
        }
    }
}

/// The picks by their server, the servers and each one's threads in the order in which they were
/// picked: what is done to several is done by each one's own server.
#[must_use]
pub fn by_server(picks: &[Pick]) -> Vec<(Arc<str>, Vec<String>)> {
    let mut all: Vec<(Arc<str>, Vec<String>)> = Vec::new();
    for pick in picks {
        match all.iter_mut().find(|(server, _)| *server == pick.server) {
            Some((_, threads)) => threads.push(pick.thread.clone()),
            None => all.push((Arc::clone(&pick.server), vec![pick.thread.clone()])),
        }
    }
    all
}

/// What is selected, in the order in which it was picked, and where a range begins.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection<K> {
    picked: Vec<K>,
    anchor: Option<K>,
}

impl<K> Default for Selection<K> {
    fn default() -> Self {
        Self {
            picked: Vec::new(),
            anchor: None,
        }
    }
}

impl<K: Clone + PartialEq> Selection<K> {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.picked.is_empty()
    }

    #[must_use]
    pub fn contains(&self, thread: &K) -> bool {
        self.picked.contains(thread)
    }

    #[must_use]
    pub fn ids(&self) -> &[K] {
        &self.picked
    }

    #[must_use]
    pub fn anchor(&self) -> Option<&K> {
        self.anchor.as_ref()
    }

    fn add(&mut self, thread: &K) {
        if !self.contains(thread) {
            self.picked.push(thread.clone());
        }
    }

    /// A press with ⌘ or Ctrl. `open`: the open thread, while the list shows it: it looks
    /// selected, so a new selection starts from it.
    pub fn toggle(&mut self, thread: &K, open: Option<&K>) {
        match open {
            Some(open) if self.picked.is_empty() && open != thread => {
                self.add(open);
                self.add(thread);
            }
            _ if self.contains(thread) => self.picked.retain(|one| one != thread),
            _ => self.add(thread),
        }
        if self.contains(thread) {
            self.anchor = Some(thread.clone());
        } else if self.anchor.as_ref() == Some(thread) {
            self.anchor = None;
        }
    }

    /// A press with Shift. `order`: the rows of the list as they are shown.
    pub fn range_to(&mut self, thread: &K, order: &[K], open: Option<&K>) {
        let anchor = if self.picked.is_empty() {
            open
        } else {
            self.anchor.as_ref()
        };
        let place = |id: &K| order.iter().position(|one| one == id);
        let ends = anchor.and_then(|anchor| {
            let (from, to) = (place(anchor)?, place(thread)?);
            Some((anchor.clone(), from.min(to), from.max(to)))
        });
        let Some((anchor, start, end)) = ends else {
            self.add(thread);
            self.anchor = Some(thread.clone());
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
    pub fn remove(&mut self, gone: impl Fn(&K) -> bool) {
        self.picked.retain(|one| !gone(one));
        if self.anchor.as_ref().is_some_and(gone) {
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

/// Whether an entry is off while the server of one of its threads is not reached: those the web
/// app cannot put by to send later.
#[must_use]
pub fn needs_server(action: Several) -> bool {
    matches!(
        action,
        Several::Unpin | Several::RegenerateTitle | Several::Delete
    )
}

/// "Delete 3 threads?", what it says, and its button.
#[must_use]
pub fn delete_question(count: usize) -> (String, &'static str, &'static str) {
    if count == 1 {
        (
            "Delete 1 thread?".to_owned(),
            "This deletes the thread and its chat history, and any side chats and subagent \
             threads it has, archived ones too. You can't undo this.",
            "Delete thread",
        )
    } else {
        (
            format!("Delete {count} threads?"),
            "This deletes these threads and their chat history, and any side chats and subagent \
             threads they have, archived ones too. You can't undo this.",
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

/// How one of several calls ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    Done,
    Failed {
        title: String,
        why: String,
    },
    /// The connection was lost: it may have been done.
    Unknown {
        title: String,
        why: String,
    },
}

/// What became of several calls that are told together, on one server or several.
#[derive(Debug, Default)]
pub struct Tally {
    asked: usize,
    open: usize,
    /// The titles of those that failed, and what was said of the first.
    failed: (Vec<String>, String),
    unknown: (Vec<String>, String),
}

impl Tally {
    /// One more call is on its way.
    pub fn sent(&mut self) {
        self.asked += 1;
        self.open += 1;
    }

    /// One has ended. True when it was the last, and it is time to tell.
    pub fn end(&mut self, end: End) -> bool {
        let (list, title, why) = match end {
            End::Done => {
                self.open = self.open.saturating_sub(1);
                return self.open == 0;
            }
            End::Failed { title, why } => (&mut self.failed, title, why),
            End::Unknown { title, why } => (&mut self.unknown, title, why),
        };
        if list.0.is_empty() {
            list.1 = why;
        }
        list.0.push(title);
        self.open = self.open.saturating_sub(1);
        self.open == 0
    }

    fn said(list: &(Vec<String>, String)) -> String {
        let titles: Vec<&str> = list.0.iter().map(String::as_str).collect();
        named(&titles, &list.1)
    }

    /// The titles and words of what is to be told of `action`, when something failed.
    #[must_use]
    pub fn told(&self, action: Several) -> Vec<(String, String)> {
        let mut all = Vec::new();
        let failed = self.failed.0.len();
        let lost = self.unknown.0.len();
        match action {
            Several::Delete => {
                if failed > 0 {
                    let title = "Failed to delete threads".to_owned();
                    all.push((title, Self::said(&self.failed)));
                }
                if lost > 0 {
                    let title = if lost == 1 {
                        "It is not known whether the thread was deleted"
                    } else {
                        "It is not known whether the threads were deleted"
                    };
                    all.push((title.to_owned(), Self::said(&self.unknown)));
                }
            }
            Several::Snooze if failed > 0 => {
                let title = snooze_failed(failed, self.asked);
                all.push((title, Self::said(&self.failed)));
            }
            Several::RegenerateTitle if failed > 0 => {
                let title = titles_failed(failed, self.asked);
                all.push((title, Self::said(&self.failed)));
            }
            _ => {}
        }
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(selection: &Selection<String>) -> Value {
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
        let order: Vec<String> = { recorded["order"].as_array().expect("an order") }
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        let walks = recorded["walks"].as_array().expect("walks");
        assert!(walks.len() > 20);
        for (walk, steps) in walks.iter().enumerate() {
            let mut selection = Selection::default();
            for (step, one) in steps.as_array().expect("steps").iter().enumerate() {
                let press = &one["press"];
                let (kind, thread) = (press[0].as_str(), press[1].as_str());
                let thread = thread.map(str::to_owned);
                let open = press[2].as_str().map(str::to_owned);
                let (thread, open) = (thread.as_ref(), open.as_ref());
                match (kind, thread) {
                    (Some("toggle"), Some(thread)) => selection.toggle(thread, open),
                    (Some("range"), Some(thread)) => selection.range_to(thread, &order, open),
                    (Some("clear"), _) => selection.clear(),
                    (Some("remove"), Some(thread)) => selection.remove(|one| *one == *thread),
                    other => panic!("an unknown press {other:?}"),
                }
                assert_eq!(said(&selection), one["after"], "walk {walk}, step {step}");
            }
        }
    }

    #[test]
    fn a_shelf_shows_a_page_and_the_open_thread() {
        let all = [1, 2, 3, 4, 5];
        assert_eq!(page(&all, |_| false, 2), [1, 2]);
        assert_eq!(page(&all, |one| *one == 4, 2), [1, 2, 4]);
        assert_eq!(page(&all, |one| *one == 2, 9), all);
    }

    #[test]
    fn the_list_keeps_the_thread_wide_enough() {
        assert_eq!(list_width(LIST_WIDTH, 1440.0).to_bits(), 256f32.to_bits());
        assert_eq!(list_width(100.0, 1440.0).to_bits(), 208f32.to_bits());
        assert_eq!(list_width(900.0, 1440.5).to_bits(), 800f32.to_bits());
        // A window too narrow for both keeps the list's least.
        assert_eq!(list_width(400.0, 700.0).to_bits(), 208f32.to_bits());
    }

    #[test]
    fn a_width_is_kept_over_a_restart_and_forgotten() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().join("talia"));
        assert_eq!(store.list_width(), None);
        store.keep_list_width(None).expect("nothing to forget");
        store.keep_list_width(Some(320.0)).expect("kept");
        let again = Store::new(folder.path().join("talia"));
        assert_eq!(again.list_width(), Some(320.0));
        again.keep_list_width(None).expect("forgotten");
        assert_eq!(store.list_width(), None);
    }

    /// Two servers can have a thread of one id, and a range goes by the order of the one list.
    #[test]
    fn a_selection_over_two_servers_keeps_them_apart() {
        let order = [("a", "1"), ("b", "1"), ("a", "2"), ("b", "2")];
        let order: Vec<Pick> = order.iter().map(|(of, id)| Pick::new(of, id)).collect();
        let mut selection = Selection::default();
        selection.toggle(&order[1], None);
        assert!(!selection.contains(&order[0]), "the same id elsewhere");
        selection.range_to(&order[3], &order, None);
        assert_eq!(selection.ids(), &order[1..=3]);
        assert_eq!(
            by_server(selection.ids()),
            [
                (Arc::from("b"), vec!["1".to_owned(), "2".to_owned()]),
                (Arc::from("a"), vec!["2".to_owned()]),
            ]
        );
    }

    #[test]
    fn several_calls_are_told_together_when_the_last_has_ended() {
        let mut tally = Tally::default();
        for _ in 0..3 {
            tally.sent();
        }
        let failed = |title: &str, why: &str| End::Failed {
            title: title.to_owned(),
            why: why.to_owned(),
        };
        assert!(!tally.end(failed("Lamps", "It is busy.")));
        assert!(!tally.end(End::Done));
        assert!(tally.end(End::Unknown {
            title: "Buoys".to_owned(),
            why: "The connection was lost.".to_owned(),
        }));
        let snooze = tally.told(Several::Snooze);
        assert_eq!(
            snooze,
            [(
                "Failed to snooze 1 thread".to_owned(),
                "\"Lamps\": It is busy.".to_owned()
            )]
        );
        let delete = tally.told(Several::Delete);
        assert_eq!(delete[0].0, "Failed to delete threads");
        assert_eq!(
            delete[1].0,
            "It is not known whether the thread was deleted"
        );
        assert_eq!(delete[1].1, "\"Buoys\": The connection was lost.");
        assert!(tally.told(Several::Settle).is_empty());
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
