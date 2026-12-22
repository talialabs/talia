//! Filtering the threads by project, and searching inside messages: the state, and what changes it.

use std::sync::Arc;

use rune::{TextEdit, WakeKey};
use serde_json::Value;
use talia_native_client::find::{self, Match};
use talia_native_client::shell::ThreadRow;
use talia_native_client::thread::{Kind, Older};
use talia_native_client::time::Millis;
use talia_native_client::wire::Project;
use talia_native_client::{Refusal, Store};

use super::*;

/// The wake of the search's wait.
pub(crate) const WAKE: WakeKey = WakeKey::new(30);

/// The search for words in messages that the field asks for.
#[derive(Default)]
pub(super) struct Searcher {
    /// What the field held when it was last looked at.
    pub query: String,
    /// When it is to be sent.
    due: Option<Millis>,
    /// The newest answer, and the query it answers.
    answer: Option<(String, Arc<[Match]>)>,
    /// The query the server refused or did not answer.
    failed: Option<String>,
}

impl Searcher {
    /// The field holds `query` now. Returns when to send it.
    pub fn changed(&mut self, query: String, now: Millis) -> Option<Millis> {
        if query == self.query {
            return self.due;
        }
        self.failed = None;
        self.due = find::searches_messages(&query).then_some(now + find::DEBOUNCE_MS);
        if query.is_empty() {
            self.answer = None;
        }
        self.query = query;
        self.due
    }

    /// The query to send now, if the field has rested.
    fn take_due(&mut self, now: Millis) -> Option<String> {
        if self.due.is_some_and(|due| due <= now) {
            self.due = None;
            return Some(self.query.clone());
        }
        None
    }

    fn answered(&mut self, query: String, answer: Result<Value, Refusal>) {
        match answer {
            Ok(answer) => {
                self.failed = None;
                self.answer = Some((query, find::matches(&answer).into()));
            }
            Err(_) => self.failed = Some(query),
        }
    }

    /// Asks again for the same words.
    fn again(&mut self, now: Millis) -> Option<Millis> {
        if !find::searches_messages(&self.query) {
            return None;
        }
        self.answer = None;
        self.failed = None;
        self.due = Some(now);
        self.due
    }

    /// The matches to show for `query`, and the query they were found for. While a query is typed
    /// on, what was found for its start stays.
    pub fn hits(&self, query: &str) -> (&str, &[Match]) {
        let searches = find::searches_messages(query);
        let shown = self.answer.as_ref().filter(|(of, _)| {
            let (now, then) = (find::fold(query), find::fold(of));
            searches && (now.starts_with(&then) || then.starts_with(&now))
        });
        shown.map_or(("", &[][..]), |(of, hits)| (of.as_str(), &hits[..]))
    }

    /// How far the search for `query` is, for where there is no row.
    pub fn status(&self, query: &str) -> Empty {
        let answered = self.answer.as_ref().is_some_and(|(of, _)| of == query);
        if self.failed.as_deref() == Some(query) {
            Empty::Failed
        } else if find::searches_messages(query) && !answered {
            Empty::Searching
        } else {
            Empty::Nothing
        }
    }
}

#[derive(Default)]
pub struct State {
    pub(super) list: Searcher,
    /// The thread whose row Return opens; none: the first.
    highlighted: Option<String>,
    /// The message of a thread that a result led to and that is not on the screen yet.
    target: Option<Target>,
    /// Thread and item that a result led to.
    marked: Option<(String, String)>,
    /// The row to bring into sight.
    jump: Option<String>,
    /// Where the filter is kept; none in scenes.
    store: Option<Store>,
    /// The projects the list is filtered by, as the user chose them; none means all.
    scope: Vec<String>,
    /// The project filter's list is open.
    pub menu: bool,
    /// What that list is searched for.
    pub menu_query: TextEdit,
    /// The thread last looked at for whether the filter hides it.
    revealed: Option<String>,
}

struct Target {
    thread: String,
    message: String,
}

/// A row of the results.
pub struct Found {
    pub thread: Arc<ThreadRow>,
    /// Set when it is listed for its messages.
    pub hit: Option<Match>,
}

/// What stands where there is no row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Empty {
    Searching,
    Failed,
    Nothing,
}

impl Empty {
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Searching => "Searching thread messages…",
            Self::Failed => "Couldn't search thread messages",
            Self::Nothing => "No threads found",
        }
    }
}

pub struct Results {
    pub rows: Vec<Found>,
    /// The query `hit`s were found for, which lags the field while the server is asked.
    pub hit_query: String,
    pub empty: Empty,
}

impl Main {
    /// Takes up the filter of the last time.
    pub fn load_scope(&mut self, store: Store) {
        self.find.scope = store.project_scope();
        self.find.store = Some(store);
    }

    /// The projects the list is filtered by; one that is gone is passed over, and with none left
    /// every project shows. It stays chosen, for when the project comes back.
    #[must_use]
    pub fn scoped_projects(&self) -> Vec<&Arc<Project>> {
        let projects = self.view.shell.projects.iter();
        projects
            .filter(|project| self.find.scope.contains(&project.id))
            .collect()
    }

    /// Whether threads of `project` are listed.
    #[must_use]
    pub fn in_scope(&self, project: &str) -> bool {
        let scoped = self.scoped_projects();
        scoped.is_empty() || scoped.iter().any(|one| one.id == project)
    }

    /// Filters by these projects. Returns when [`Main::search_tick`] is due, for a search that now
    /// reaches other projects.
    pub fn set_scope(&mut self, projects: Vec<String>, now: Millis) -> Option<Millis> {
        self.find.scope = projects;
        self.find.highlighted = None;
        if let Some(store) = &self.find.store
            && let Err(error) = store.keep_project_scope(&self.find.scope)
        {
            self.notice = Some(format!("The project filter was not saved: {error}"));
        }
        self.find.list.again(now)
    }

    /// Adds `project` to the filter, or takes it out.
    pub fn toggle_scope(&mut self, project: &str, now: Millis) -> Option<Millis> {
        let mut scope = self.find.scope.clone();
        match scope.iter().position(|id| id == project) {
            Some(at) => {
                scope.remove(at);
            }
            None => scope.push(project.to_owned()),
        }
        self.set_scope(scope, now)
    }

    /// A thread that is opened from elsewhere, and that the filter hides, ends the filter.
    pub(super) fn reveal_thread(&mut self) {
        if self.find.revealed.as_deref() == self.thread_id() {
            return;
        }
        let Some((id, project)) = self
            .thread_row()
            .map(|row| (row.id.clone(), row.project_id.clone()))
        else {
            return;
        };
        self.find.revealed = Some(id);
        if !self.in_scope(&project) {
            self.set_scope(Vec::new(), 0);
        }
    }

    pub fn open_scope_menu(&mut self) {
        self.find.menu = !self.find.menu;
        self.find.menu_query.replace_text(String::new());
    }

    /// What the field holds, as it is searched; empty when the list is not searched.
    #[must_use]
    pub fn thread_query(&self) -> String {
        find::normalize(&self.search.text)
    }

    /// The field was edited. Returns when [`Main::search_tick`] is due.
    pub fn search_changed(&mut self, now: Millis) -> Option<Millis> {
        let query = self.thread_query();
        if query != self.find.list.query {
            self.find.highlighted = None;
            if query.is_empty() {
                self.find.marked = None;
            }
        }
        self.find.list.changed(query, now)
    }

    /// Asks the server once the field has rested. Returns when to come again.
    pub fn search_tick(&mut self, now: Millis) -> Option<Millis> {
        let Some(query) = self.find.list.take_due(now) else {
            return self.find.list.due;
        };
        let projects: Vec<String> = self
            .scoped_projects()
            .iter()
            .map(|project| project.id.clone())
            .collect();
        self.call(find::call(&query, &projects), move |main, answer| {
            // An answer to what the field no longer holds is of no use.
            if main.find.list.query == query {
                main.find.list.answered(query, answer);
            }
        });
        None
    }

    /// What the list shows for the field: title matches, then threads listed for their messages.
    #[must_use]
    pub fn search_results(&self) -> Results {
        let query = self.thread_query();
        let threads: Vec<Arc<ThreadRow>> = { self.view.shell.threads.iter() }
            .filter(|thread| self.in_scope(&thread.project_id))
            .cloned()
            .collect();
        let (hit_query, hits) = self.find.list.hits(&query);
        let mut rows: Vec<Found> = find::titles(&threads, &query)
            .into_iter()
            .map(|thread| Found { thread, hit: None })
            .collect();
        for hit in hits {
            if rows.iter().any(|row| row.thread.id == hit.thread_id) {
                continue;
            }
            if let Some(thread) = threads.iter().find(|thread| thread.id == hit.thread_id) {
                rows.push(Found {
                    thread: Arc::clone(thread),
                    hit: Some(hit.clone()),
                });
            }
        }
        Results {
            rows,
            hit_query: hit_query.to_owned(),
            empty: self.find.list.status(&query),
        }
    }

    /// The row that Return opens, among `rows`.
    #[must_use]
    pub fn highlighted(&self, rows: &[Found]) -> usize {
        let at = |id: &String| rows.iter().position(|row| row.thread.id == *id);
        self.find.highlighted.as_ref().and_then(at).unwrap_or(0)
    }

    /// Down or up in the results, around the end. Returns the thread now highlighted.
    pub fn search_move(&mut self, down: bool) -> Option<String> {
        let rows = self.search_results().rows;
        let count = rows.len();
        if count == 0 {
            return None;
        }
        let step = if down { 1 } else { count - 1 };
        let next = (self.highlighted(&rows) + step) % count;
        let id = rows[next].thread.id.clone();
        self.find.highlighted = Some(id.clone());
        Some(id)
    }

    /// Opens the highlighted result.
    pub fn open_highlighted(&mut self) {
        let rows = self.search_results().rows;
        if let Some(row) = rows.get(self.highlighted(&rows)) {
            let id = row.thread.id.clone();
            self.open_found(&id);
        }
    }

    /// Opens a result, at the message it was found by.
    pub fn open_found(&mut self, thread: &str) {
        let rows = self.search_results().rows;
        let found = rows.into_iter().find(|row| row.thread.id == thread);
        let message = found.and_then(|row| row.hit).and_then(|hit| hit.message_id);
        self.open_at(thread, message);
    }

    /// Opens a thread, and goes to the message if one is named.
    pub fn open_at(&mut self, thread: &str, message: Option<String>) {
        self.open_thread(thread);
        self.find.marked = None;
        self.find.target = message.map(|message| Target {
            thread: thread.to_owned(),
            message,
        });
        self.find_target();
    }

    pub fn clear_search(&mut self) {
        self.search.replace_text(String::new());
        self.search_changed(0);
    }

    /// Looks for the message a result led to, opening the fold it is in and loading older turns.
    pub(super) fn find_target(&mut self) {
        let Some(target) = &self.find.target else {
            return;
        };
        if self.thread_id() != Some(&target.thread) {
            self.find.target = None;
            return;
        }
        let Some(thread) = self.thread() else {
            return;
        };
        let is_it = |item: &Arc<talia_native_client::thread::Item>| {
            item.message.as_deref() == Some(&target.message)
        };
        let Some(at) = thread.items.iter().position(is_it) else {
            match thread.older {
                Older::More => {
                    self.load_older();
                }
                Older::Loading => {}
                _ => self.find.target = None,
            }
            return;
        };
        let item = &thread.items[at];
        let id = item.id.clone();
        // The work of a turn that is over is folded under its first step.
        let first = thread.items[..at]
            .iter()
            .rposition(|one| one.run != item.run || matches!(one.kind, Kind::User { .. }))
            .map_or(0, |before| before + 1);
        let fold = format!("fold:{}", thread.items[first].id);
        let thread = target.thread.clone();
        self.find.target = None;
        if !self.rows.iter().any(|entry| entry.row.key() == id) {
            self.open.insert(fold);
            self.refold();
        }
        self.find.marked = Some((thread, id.clone()));
        self.find.jump = Some(id);
    }

    /// The row that a result led to, in the open thread.
    #[must_use]
    pub fn found_row(&self) -> Option<&str> {
        let (thread, row) = self.find.marked.as_ref()?;
        (self.thread_id() == Some(thread)).then_some(row)
    }

    /// The row to scroll to, once.
    pub fn take_found(&mut self) -> Option<String> {
        self.find.jump.take()
    }
}
