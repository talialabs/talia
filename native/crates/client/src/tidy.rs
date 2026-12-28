//! Tidying the thread list: selecting several threads and what is done with them at once
//! (`threadSelectionStore.ts`, `handleMultiSelectContextMenu`), the list's width
//! (`threadSidebarWidth.ts`), and the pages of the Settled shelf.

use std::io;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use crate::device::{is_a, set_aside_unless};
use crate::shell::ThreadRow;
use crate::store::Store;
use crate::time::Millis;

/// The list's width until it is dragged, its least, and what the thread beside it keeps.
pub const LIST_WIDTH: f32 = 256.0;
const LEAST_WIDTH: f32 = 208.0;
const THREAD_WIDTH: f32 = 640.0;
/// A drag that goes this far in from the window's edge hides the list.
pub const HIDES_UNDER: f32 = LEAST_WIDTH / 4.0;

/// In a narrower window the list gives way to the thread.
pub const GIVES_WAY_UNDER: f32 = 512.0;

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

/// What the list's three shelves are kept as: Working, Snoozed, Settled.
const SHELVES: [&str; 3] = ["workingOpen", "snoozedOpen", "settledOpen"];

impl Store {
    /// The width the user last dragged the list to.
    #[must_use]
    pub fn list_width(&self) -> Option<f32> {
        #[expect(clippy::cast_possible_truncation, reason = "a width in points")]
        let width = self.list_file()["width"].as_f64()? as f32;
        width.is_finite().then(|| width.max(LEAST_WIDTH))
    }

    /// `None` forgets it.
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn keep_list_width(&self, width: Option<f32>) -> io::Result<()> {
        self.keep_in_list("width", width.map(|width| json!(width)))
    }

    /// The servers whose threads the list leaves out, by environment
    /// (`sidebarExcludedEnvironmentIds`).
    #[must_use]
    pub fn hidden_servers(&self) -> Vec<String> {
        let kept = self.list_file();
        let ids = kept["hidden"].as_array().into_iter().flatten();
        ids.filter_map(|id| id.as_str().map(str::to_owned))
            .collect()
    }

    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn keep_hidden_servers(&self, hidden: &[String]) -> io::Result<()> {
        let hidden = (!hidden.is_empty()).then(|| json!(hidden));
        self.keep_in_list("hidden", hidden)
    }

    /// Whether the shelves Working, Snoozed and Settled were last opened or closed by hand;
    /// `None` for one that never was (`useLocalStorage` in `Sidebar.tsx`).
    #[must_use]
    pub fn shelves_open(&self) -> [Option<bool>; 3] {
        let kept = self.list_file();
        SHELVES.map(|shelf| kept[shelf].as_bool())
    }

    /// The shelf of this number among [`Store::shelves_open`].
    ///
    /// # Errors
    ///
    /// When the file cannot be written.
    pub fn keep_shelf_open(&self, shelf: usize, open: bool) -> io::Result<()> {
        match SHELVES.get(shelf) {
            Some(shelf) => self.keep_in_list(shelf, Some(json!(open))),
            None => Ok(()),
        }
    }

    /// What is kept of the list; nothing where there is no file or it cannot be read.
    fn list_file(&self) -> Value {
        let kept = std::fs::read_to_string(self.folder().join(FILE)).ok();
        let kept = kept.and_then(|kept| serde_json::from_str(&kept).ok());
        kept.unwrap_or_default()
    }

    /// Writes one of the things kept of the list and leaves the others. `None` forgets it.
    fn keep_in_list(&self, key: &str, value: Option<Value>) -> io::Result<()> {
        let _held = self.hold_choices()?;
        let mut kept = self.list_file().as_object().cloned().unwrap_or_default();
        match value {
            Some(value) => {
                kept.insert(key.to_owned(), value);
            }
            None => {
                kept.remove(key);
            }
        }
        let file = self.folder().join(FILE);
        if kept.is_empty() {
            set_aside_unless(&file, is_a::<Map<String, Value>>)?;
            return match std::fs::remove_file(file) {
                Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
                _ => Ok(()),
            };
        }
        let kept = talia_json::stringify(&Value::Object(kept));
        self.put_private_as::<Map<String, Value>>(FILE, kept.as_bytes())
    }
}

/// What the line that opens the filter by machine says. `shown`: the names of those of `all` whose
/// threads are listed.
#[must_use]
pub fn machines_label(all: usize, shown: &[&str]) -> String {
    match shown {
        _ if shown.len() == all => "All environments".to_owned(),
        [] => "No environments".to_owned(),
        [one] => (*one).to_owned(),
        _ => format!("{} environments", shown.len()),
    }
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
    /// Into a group there is or a new one.
    Group,
    Ungroup,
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
        Several::Ungroup => row.group.is_some(),
        Several::Snooze | Several::Group | Several::Delete => true,
    };
    rows.iter().copied().filter(|row| keep(row)).collect()
}

/// The menu of `rows`, in the web app's order. `titles`: the servers write titles. `join`: whether
/// there are groups to join, or None where a server has groups off (`buildGroupMenuItems`).
#[must_use]
pub fn entries(rows: &[&ThreadRow], now: Millis, titles: bool, join: Option<bool>) -> Vec<Entry> {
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
    if let Some(join) = join {
        let grouped = count(Several::Ungroup) > 0;
        let words = if grouped { "Move" } else { "Add" };
        let more = if join { "" } else { "…" };
        entry(
            Several::Group,
            format!("{words} to group{more}"),
            true,
            !titles,
        );
        if grouped {
            let words = "Remove from group".to_owned();
            entry(Several::Ungroup, words, true, false);
        }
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
        Several::Unpin
            | Several::RegenerateTitle
            | Several::Group
            | Several::Ungroup
            | Several::Delete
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

/// The one more line of a deletion's question where scheduled tasks send their runs to what is
/// deleted: the server deletes them with the thread.
#[must_use]
pub fn tasks_go_too(titles: &[String]) -> Option<String> {
    let named: Vec<String> = titles.iter().map(|title| format!("\"{title}\"")).collect();
    let which = match named.as_slice() {
        [] => return None,
        [one] => format!("the scheduled task {one}"),
        [first, second] => format!("the scheduled tasks {first} and {second}"),
        [first, second, third] => {
            format!("the scheduled tasks {first}, {second} and {third}")
        }
        more => format!("{} scheduled tasks", more.len()),
    };
    Some(format!("This also deletes {which}."))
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

/// Which thread of several it is that did not go as asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    /// Its server's name, where the window has several.
    pub server: Option<String>,
    pub title: String,
}

/// How one of several calls ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    Done,
    Failed(Part, String),
    /// The connection was lost: it may have been done.
    Unknown(Part, String),
    /// It was not asked of the server: the thread is there, and the list no longer draws it.
    Skipped(Part),
    /// The title asked for was not changed: the one it has already fits.
    Kept,
}

/// What became of several calls that are told together, on one server or several.
#[derive(Debug, Default)]
pub struct Tally {
    /// Its words name the servers, so no other name goes before them.
    pub names_servers: bool,
    asked: usize,
    open: usize,
    kept: usize,
    failed: Vec<(Part, String)>,
    unknown: Vec<(Part, String)>,
    skipped: Vec<(Part, String)>,
}

/// A line for each reason on each server, with the threads it is about.
fn lines(parts: &[(Part, String)]) -> String {
    let mut reasons: Vec<(Option<&str>, &str, Vec<&str>)> = Vec::new();
    for (part, why) in parts {
        let server = part.server.as_deref();
        let same = reasons
            .iter_mut()
            .find(|(of, said, _)| *of == server && *said == why.as_str());
        match same {
            Some((.., titles)) => titles.push(&part.title),
            None => reasons.push((server, why, vec![&part.title])),
        }
    }
    let lines = reasons.iter().map(|(server, why, titles)| {
        let said = named(titles, why);
        match server {
            Some(server) => format!("{server}: {said}"),
            None => said,
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

impl Tally {
    /// One more call is on its way.
    pub fn sent(&mut self) {
        self.asked += 1;
        self.open += 1;
    }

    /// One has ended. True when it was the last, and it is time to tell.
    pub fn end(&mut self, end: End) -> bool {
        match end {
            End::Done => {}
            End::Kept => self.kept += 1,
            End::Failed(part, why) => self.failed.push((part, why)),
            End::Unknown(part, why) => self.unknown.push((part, why)),
            End::Skipped(part) => {
                let why = "it is no longer in the list".to_owned();
                self.skipped.push((part, why));
            }
        }
        self.open = self.open.saturating_sub(1);
        self.open == 0
    }

    /// What is said of new titles that were not needed, when none failed (`titleRegenerationToast`).
    #[must_use]
    pub fn kept_told(&self) -> Option<(String, String)> {
        let (kept, asked) = (self.kept, self.asked);
        if kept == 0 || !self.failed.is_empty() {
            return None;
        }
        let (title, text) = if asked == 1 {
            ("Title kept", "The current title already fits this thread.")
        } else if kept == asked {
            (
                "Titles kept",
                "The current titles already fit these threads.",
            )
        } else {
            let title = format!("Kept {kept} of {asked} titles");
            return Some((title, "Those titles already fit their threads.".to_owned()));
        };
        Some((title.to_owned(), text.to_owned()))
    }

    /// The titles and words of what is to be told of `action`, when something did not go as asked.
    #[must_use]
    pub fn told(&self, action: Several) -> Vec<(String, String)> {
        let mut all = Vec::new();
        let failed = self.failed.len();
        let lost = self.unknown.len();
        match action {
            Several::Delete => {
                if failed > 0 {
                    let title = "Failed to delete threads".to_owned();
                    all.push((title, lines(&self.failed)));
                }
                if lost > 0 {
                    let title = if lost == 1 {
                        "It is not known whether the thread was deleted"
                    } else {
                        "It is not known whether the threads were deleted"
                    };
                    all.push((title.to_owned(), lines(&self.unknown)));
                }
                if !self.skipped.is_empty() {
                    all.push(("Not deleted".to_owned(), lines(&self.skipped)));
                }
            }
            Several::Snooze if failed > 0 => {
                let title = snooze_failed(failed, self.asked);
                all.push((title, lines(&self.failed)));
            }
            Several::RegenerateTitle if failed > 0 => {
                let title = titles_failed(failed, self.asked);
                all.push((title, lines(&self.failed)));
            }
            _ => {}
        }
        all
    }
}

/// What is asked before a thread is taken out of the pinned ones (`confirmAndUnpinThread`):
/// `title` of one, or the `count` of several.
#[must_use]
pub fn unpin_question(title: &str, count: Option<usize>) -> (String, &'static str) {
    match count {
        None => (
            format!("Unpin thread \"{title}\"?"),
            "This will move the thread out of your pinned section.",
        ),
        Some(count) => {
            let threads = if count == 1 { "thread" } else { "threads" };
            (
                format!("Unpin {count} {threads}?"),
                "This will move these threads out of your pinned section.",
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_file_is_private_and_half_a_file_is_set_aside_before_it_goes() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().to_path_buf());
        let file = folder.path().join(FILE);
        let half = r#"{"hidden":["tow"#;
        std::fs::write(&file, half).expect("written");
        // Nothing is left to keep, so the file goes.
        store.keep_list_width(None).expect("forgotten");
        let aside = folder.path().join("list.json.bad");
        assert_eq!(std::fs::read_to_string(aside).expect("set aside"), half);
        store.keep_list_width(Some(400.0)).expect("kept");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(file).expect("there").permissions();
            assert_eq!(mode.mode() & 0o777, 0o600);
        }
    }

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
    fn the_list_file_is_not_written_in_place() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path().to_path_buf());
        store.keep_list_width(Some(300.0)).expect("kept");
        // A second name of the same file sees only what is written into it.
        let held = folder.path().join("held");
        std::fs::hard_link(folder.path().join(FILE), &held).expect("a link");
        store.keep_list_width(Some(320.0)).expect("kept");
        assert!(std::fs::read_to_string(held).expect("read").contains("300"));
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
        let part = |title: &str| Part {
            server: None,
            title: title.to_owned(),
        };
        let failed = |title: &str, why: &str| End::Failed(part(title), why.to_owned());
        assert!(!tally.end(failed("Lamps", "It is busy.")));
        assert!(!tally.end(End::Done));
        let lost = "The connection was lost.".to_owned();
        assert!(tally.end(End::Unknown(part("Buoys"), lost)));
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
    fn the_filter_by_machine_says_what_it_lists() {
        assert_eq!(machines_label(2, &["Quay", "Pier"]), "All environments");
        assert_eq!(machines_label(2, &[]), "No environments");
        assert_eq!(machines_label(2, &["Pier"]), "Pier");
        assert_eq!(machines_label(3, &["Quay", "Pier"]), "2 environments");
    }

    #[test]
    fn what_is_kept_of_the_list_stays_beside_what_else_is_kept() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::in_home(folder.path());
        store.keep_list_width(Some(300.0)).expect("kept");
        store.keep_hidden_servers(&["a".to_owned()]).expect("kept");
        assert_eq!(store.list_width(), Some(300.0));
        store.keep_list_width(None).expect("forgotten");
        assert_eq!(store.hidden_servers(), ["a"]);
        store.keep_hidden_servers(&[]).expect("forgotten");
        assert!(store.hidden_servers().is_empty());
    }

    #[test]
    fn each_reason_has_its_own_line_with_its_server() {
        let mut tally = Tally::default();
        let part = |server: &str, title: &str| Part {
            server: Some(server.to_owned()),
            title: title.to_owned(),
        };
        for _ in 0..5 {
            tally.sent();
        }
        tally.end(End::Failed(part("Quay", "Lamps"), "It is busy.".to_owned()));
        tally.end(End::Failed(part("Quay", "Buoys"), "It is busy.".to_owned()));
        tally.end(End::Failed(part("Pier", "Ropes"), "It is busy.".to_owned()));
        tally.end(End::Failed(
            part("Quay", "Nets"),
            "It is locked.".to_owned(),
        ));
        tally.end(End::Skipped(part("Pier", "Oars")));
        let told = tally.told(Several::Delete);
        assert_eq!(
            told[0].1,
            "Quay: \"Lamps\", \"Buoys\": It is busy.\n\
             Pier: \"Ropes\": It is busy.\n\
             Quay: \"Nets\": It is locked."
        );
        assert_eq!(
            told[1],
            (
                "Not deleted".to_owned(),
                "Pier: \"Oars\": it is no longer in the list".to_owned()
            )
        );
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
        let tasks = ["A".to_owned(), "B".to_owned()];
        assert_eq!(tasks_go_too(&[]), None);
        assert_eq!(
            tasks_go_too(&tasks).unwrap(),
            "This also deletes the scheduled tasks \"A\" and \"B\"."
        );
    }
}
