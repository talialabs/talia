//! Filtering the threads by project, and searching inside messages: the state, and what changes it.

use crate::app::forks::Chat;
use crate::app::notices::Notice;
use std::collections::HashMap;
use std::sync::Arc;

use rune::{Tx, WakeKey};
use serde_json::Value;
use talia_native_client::connection::State as Connection;
use talia_native_client::find::{self, Match};
use talia_native_client::shell::{Section, ThreadRow};
use talia_native_client::thread::{Item, Kind, Older};
use talia_native_client::time::Millis;
use talia_native_client::timeline::turn_fold;
use talia_native_client::wire::Project;
use talia_native_client::{Refusal, Store};
use talia_native_parts::searched::Search;

use super::*;
use light::Light;

mod light;

/// The wake of the search's wait.
pub(crate) const WAKE: WakeKey = WakeKey::new(30);
/// The next look of the light on what was found.
pub(super) const LIT: WakeKey = WakeKey::new(293);

/// The search for words in messages that the field asks for.
#[derive(Default)]
pub(super) struct Searcher {
    /// What the field held when it was last looked at.
    pub query: String,
    /// When it is to be sent.
    pub(super) due: Option<Millis>,
    /// The newest answer, and the query it answers.
    answer: Option<(String, Arc<[Match]>)>,
    /// The query the server refused or did not answer.
    failed: Option<String>,
}

impl Searcher {
    /// The query that the newest answer is of.
    pub(super) fn answers(&self) -> Option<String> {
        self.answer.as_ref().map(|(query, _)| query.clone())
    }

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
    pub(super) fn take_due(&mut self, now: Millis) -> Option<String> {
        if self.due.is_some_and(|due| due <= now) {
            self.due = None;
            return Some(self.query.clone());
        }
        None
    }

    pub(super) fn answered(&mut self, query: String, answer: Result<Value, Refusal>) {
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
    /// The message of a thread that a result led to and that is not on the screen yet.
    pub(super) target: Option<Target>,
    /// What a result or a quote led to.
    marked: Option<Marked>,
    /// The row to bring into sight.
    pub(super) jump: Option<String>,
    /// Where the filter is kept, and for which server; none in scenes.
    store: Option<(Store, String)>,
    /// The projects the list is filtered by, as the user chose them; none means all.
    scope: Vec<String>,
    /// What is typed over the list of the project filter.
    pub projects: Search,
    /// The thread last looked at for whether the filter hides it.
    revealed: Option<String>,
}

struct Marked {
    thread: String,
    /// The item. It stays marked when the light is out: what was opened for it stays open.
    row: String,
    light: Option<Light>,
}

pub(super) struct Target {
    thread: String,
    message: String,
}

/// A row of the results.
pub struct Found {
    pub thread: Arc<ThreadRow>,
    /// Set when it is listed for its messages.
    pub hit: Option<Match>,
}

/// A row of the results of every server.
pub(crate) struct FoundAt {
    /// The environment of its server.
    pub server: Arc<str>,
    /// That server is not the one shown.
    pub there: bool,
    /// The thread's id; with its server where two servers have one of that id.
    pub key: String,
    pub found: Found,
    /// The words its server found `hit` for.
    pub hit_query: String,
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
    pub fn load_scope(&mut self, store: Store, environment_id: String) {
        self.find.scope = store.project_scope(&environment_id);
        self.find.store = Some((store, environment_id));
    }

    /// The projects the list is filtered by; one that is gone is passed over, and with none left
    /// every project shows. It stays chosen, for when the project comes back.
    #[must_use]
    pub fn scoped_projects(&self) -> Vec<&Arc<Project>> {
        let projects = self.view.shell.projects.iter();
        projects
            .filter(|project| !project.archived && self.find.scope.contains(&project.id))
            .collect()
    }

    /// The projects a picker offers (`pickableProjectGroups`): those not archived, pinned first.
    #[must_use]
    pub fn pickable_projects(&self) -> Vec<&Arc<Project>> {
        let all = self
            .projects_in_order(&self.view.shell.projects)
            .into_iter();
        let mut open: Vec<&Arc<Project>> = all.filter(|project| !project.archived).collect();
        open.sort_by_key(|project| !project.pinned);
        open
    }

    /// Whether threads of `project` are listed.
    #[must_use]
    pub fn in_scope(&self, project: &str) -> bool {
        let scoped = self.scoped_projects();
        scoped.is_empty() || scoped.iter().any(|one| one.id == project)
    }

    /// Whether they are in the list of all servers: with `narrowed` some server has a filter, and
    /// this one's threads are listed only for a project chosen here.
    #[must_use]
    pub(crate) fn lists(&self, project: &str, narrowed: bool) -> bool {
        self.in_scope(project) && !(narrowed && self.scoped_projects().is_empty())
    }

    /// Filters by these projects. Returns when [`Main::search_tick`] is due, for a search that now
    /// reaches other projects.
    pub fn set_scope(&mut self, projects: Vec<String>, now: Millis) -> Option<Millis> {
        self.list_scope_changed();
        self.find.scope = projects;
        if let Some((store, environment_id)) = &self.find.store
            && let Err(error) = store.keep_project_scope(environment_id, &self.find.scope)
        {
            let notice = Notice::error("The project filter was not saved");
            self.notify(notice.text(error.to_string()));
        }
        self.find.list.again(now)
    }

    /// Adds `projects` to the filter, or takes them out.
    pub(crate) fn toggle_scope(
        &mut self,
        projects: &[&str],
        add: bool,
        now: Millis,
    ) -> Option<Millis> {
        let mut scope = self.find.scope.clone();
        scope.retain(|id| !projects.contains(&id.as_str()));
        if add {
            scope.extend(projects.iter().map(|&id| id.to_owned()));
        }
        self.set_scope(scope, now)
    }

    /// A thread that is opened from elsewhere, and that the filter hides, ends the filter.
    pub(super) fn reveal_thread(&mut self) {
        // What a server that is not shown has open is not open in the window.
        if self.aside || self.find.revealed.as_deref() == self.thread_id() {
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

    /// Opens the list of the projects, or closes it.
    pub fn open_scope_menu(&mut self) {
        self.toggle_projects();
        self.find.projects = Search::default();
    }

    /// What the field holds, as it is searched; empty when the list is not searched.
    #[must_use]
    pub fn thread_query(&self) -> String {
        find::normalize(&self.search.text)
    }

    /// The field was edited. Returns when [`Main::search_tick`] is due.
    pub fn search_changed(&mut self, now: Millis) -> Option<Millis> {
        let query = self.thread_query();
        if query.is_empty() && !self.find.list.query.is_empty() {
            self.find.marked = None;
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
            .filter(|thread| thread.section != Section::Unlisted)
            .filter(|thread| self.in_scope(&thread.project_id))
            .cloned()
            .collect();
        let (hit_query, hits) = self.find.list.hits(&query);
        let mut rows: Vec<Found> = find::titles(&threads, &query, self.ways.now)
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

    /// Opens a result, at the message it was found by.
    pub fn open_result(&mut self, thread: &str) {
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
        let is_it = |item: &Arc<Item>| item.quoted_as() == Some(&target.message);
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
        let id = thread.items[at].id.clone();
        let thread = target.thread.clone();
        self.find.target = None;
        self.open_to(None, at);
        self.find.marked = Some(Marked {
            thread,
            row: id.clone(),
            light: Some(Light::default()),
        });
        self.find.jump = Some(id);
        self.led_elsewhere();
    }

    /// Opens the fold the item at `at` of the open thread is in, so that its row is there.
    /// `side`: of that side chat.
    pub(super) fn open_to(&mut self, side: Option<&str>, at: usize) {
        let thread = match side {
            Some(side) => self.side_chat(side).and_then(Chat::view),
            None => self.thread(),
        };
        let Some(thread) = thread else {
            return;
        };
        let item = &thread.items[at];
        if self.rows_read(side).any(|row| row.key() == item.id) {
            return;
        }
        // Where each turn's work is folded as one, its line has the run in its key, and so has
        // the line of a running turn. A turn that was imported has none: its line has what began it.
        let begins = |one: &&Arc<Item>| matches!(one.kind, Kind::User { .. } | Kind::Wake(_));
        let elsewhere = turn_fold::elsewhere(thread);
        let run = turn_fold::run_of(item, &elsewhere);
        let turn = run.or_else(|| {
            let began = thread.items[..at].iter().rfind(begins)?;
            Some(began.id.as_str())
        });
        let shut = turn.and_then(|run| {
            self.rows_read(side).find_map(|row| match row {
                Row::Fold {
                    key,
                    open: false,
                    turn: Some(_),
                    ..
                } if *key == turn_fold::key_of(run) => Some(key.clone()),
                Row::Working {
                    history: Some(history),
                    ..
                } if !history.open && history.key == turn_fold::history_key(run) => {
                    Some(history.key.clone())
                }
                _ => None,
            })
        });
        if let Some(key) = shut {
            self.toggle(&key);
            return;
        }
        // The work of a turn that is over is folded under its first step.
        let first = thread.items[..at]
            .iter()
            .rposition(|one| {
                turn_fold::run_of(one, &elsewhere) != run
                    || matches!(one.kind, Kind::User { .. } | Kind::ContextHandoff(_))
            })
            .map_or(0, |before| before + 1);
        let fold = format!("fold:{}", thread.items[first].id);
        self.open.insert(fold);
        self.refold();
    }

    /// The row that a result led to, in the open thread.
    #[must_use]
    pub fn found_row(&self) -> Option<&str> {
        let marked = self.find.marked.as_ref()?;
        (self.thread_id() == Some(&marked.thread)).then_some(&marked.row)
    }

    /// How strong the light on that row is, of 255: none once it has gone.
    #[must_use]
    pub fn found_light(&self) -> u8 {
        let marked = self.find.marked.as_ref();
        let light = marked.and_then(|marked| marked.light);
        light.map_or(0, |light| light.strength)
    }

    /// Brings the light on. Whether it is to be drawn again, and when to come again. It does not
    /// wait for a thread that was left.
    pub(super) fn found_light_tick(&mut self, now: Millis) -> (bool, Option<Millis>) {
        let still = self.moves_nothing();
        let left = { self.find.marked.as_ref() }
            .is_some_and(|marked| self.pane_of(&marked.thread).is_none());
        let Some(marked) = &mut self.find.marked else {
            return (false, None);
        };
        let Some(light) = &mut marked.light else {
            return (false, None);
        };
        let before = light.strength;
        let next = light.moves(now, still).filter(|_| !left);
        let changed = light.strength != before || next.is_none();
        if next.is_none() {
            marked.light = None;
        }
        (changed, next)
    }

    /// The row to scroll to, once.
    pub fn take_found(&mut self) -> Option<String> {
        self.find.jump.take()
    }
}

/// The search over every server: the titles of all their threads are ranked as one list, and each
/// server searches its own messages.
impl App {
    /// The rows, with `main` the shown server's screen, and what stands where there is none.
    pub(crate) fn search_results(&self, main: &Main) -> (Vec<FoundAt>, Empty) {
        let query = main.thread_query();
        let narrowed = self.narrowed(main);
        let screens: Vec<(&str, &Main, Vec<Arc<ThreadRow>>)> = self
            .every_screen(main)
            .filter(|(server, _)| !main.hides(server))
            .map(|(server, screen)| {
                let threads = { screen.view.shell.threads.iter() }
                    .filter(|thread| thread.section != Section::Unlisted)
                    .filter(|thread| screen.lists(&thread.project_id, narrowed))
                    .cloned()
                    .collect();
                (server, screen, threads)
            })
            .collect();
        let all: Vec<Arc<ThreadRow>> = { screens.iter() }
            .flat_map(|(.., threads)| threads.iter().cloned())
            .collect();
        let mut ids: HashMap<&str, usize> = HashMap::new();
        for thread in &all {
            *ids.entry(&thread.id).or_default() += 1;
        }
        let names = self.project_names(main);
        let found = |at: usize, thread: &Arc<ThreadRow>, hit: Option<Match>, hit_query: &str| {
            let server = screens[at].0;
            FoundAt {
                server: Arc::from(server),
                there: at != 0,
                key: if ids[thread.id.as_str()] > 1 {
                    format!("{server}:{}", thread.id)
                } else {
                    thread.id.clone()
                },
                found: Found {
                    thread: names.named(server, thread),
                    hit,
                },
                hit_query: hit_query.to_owned(),
            }
        };
        // What a thread is found by: its project as the list calls it, and with several servers
        // its machine.
        let several = self.several_servers();
        let searched: Vec<(usize, &Arc<ThreadRow>, Arc<ThreadRow>)> =
            { screens.iter().enumerate() }
                .flat_map(|(at, (server, screen, threads))| {
                    let names = &names;
                    threads.iter().map(move |thread| {
                        let mut named = ThreadRow::clone(&names.named(server, thread));
                        named.server_name = several.then(|| screen.environment.clone());
                        (at, thread, Arc::new(named))
                    })
                })
                .collect();
        let by: Vec<Arc<ThreadRow>> = { searched.iter() }
            .map(|(.., named)| Arc::clone(named))
            .collect();
        let mut rows: Vec<FoundAt> = find::titles(&by, &query, self.now)
            .iter()
            .filter_map(|named| {
                let one = searched.iter().find(|one| Arc::ptr_eq(&one.2, named))?;
                Some(found(one.0, one.1, None, ""))
            })
            .collect();
        // The first of each server, then the second of each: each keeps its own order.
        let hits: Vec<_> = { screens.iter() }
            .map(|(_, screen, _)| screen.find.list.hits(&query))
            .collect();
        let most = hits.iter().map(|(_, hits)| hits.len()).max().unwrap_or(0);
        for rank in 0..most {
            for (at, (hit_query, hits)) in hits.iter().enumerate() {
                let Some(hit) = hits.get(rank) else {
                    continue;
                };
                let (server, _, threads) = &screens[at];
                if rows
                    .iter()
                    .any(|row| *row.server == **server && row.found.thread.id == hit.thread_id)
                {
                    continue;
                }
                if let Some(thread) = threads.iter().find(|thread| thread.id == hit.thread_id) {
                    rows.push(found(at, thread, Some(hit.clone()), hit_query));
                }
            }
        }
        // Of those that are asked: the shown one and every other that is connected.
        let asked: Vec<Empty> = { screens.iter().enumerate() }
            .filter(|(at, (_, screen, _))| {
                *at == 0 || matches!(screen.view.connection, Connection::Connected { .. })
            })
            .map(|(_, (_, screen, _))| screen.find.list.status(&query))
            .collect();
        let empty = if asked.contains(&Empty::Searching) {
            Empty::Searching
        } else if asked.iter().all(|one| *one == Empty::Failed) {
            Empty::Failed
        } else {
            Empty::Nothing
        };
        (rows, empty)
    }

    /// The result that Return opens.
    #[must_use]
    pub fn found_result(&self, main: &Main) -> Option<String> {
        let words = main.thread_query();
        if words.is_empty() {
            return None;
        }
        let (rows, _) = self.search_results(main);
        match main.highlight() {
            Some((of, key)) if of == words && rows.iter().any(|row| row.key == key) => Some(key),
            _ => rows.into_iter().next().map(|row| row.key),
        }
    }

    /// The arrows in the search field: the next result, or the one before, going round. Returns it.
    pub(crate) fn move_found(&mut self, back: bool) -> Option<String> {
        let main = self.main()?;
        let words = main.thread_query();
        let (rows, _) = self.search_results(main);
        let chosen = self.found_result(main)?;
        let at = rows.iter().position(|row| row.key == chosen)?;
        let step = if back { rows.len() - 1 } else { 1 };
        let to = rows.get((at + step) % rows.len())?.key.clone();
        self.main_mut()?.set_highlight(Some((words, to.clone())));
        Some(to)
    }

    /// Return in the search field: the result is opened, and the search stays, as in the web app.
    pub(crate) fn open_found(&mut self, tx: &mut Tx) -> bool {
        let Some(main) = self.main() else {
            return false;
        };
        let Some(chosen) = self.found_result(main) else {
            return false;
        };
        let (rows, _) = self.search_results(main);
        let Some(row) = rows.into_iter().find(|row| row.key == chosen) else {
            return false;
        };
        self.remember_search();
        self.open_there(&row.server, tx, |main| {
            main.open_result(&row.found.thread.id)
        });
        true
    }
}
