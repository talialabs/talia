//! Tidying the thread list: selecting several, ordering by hand, undo, its width, the filter by
//! machine: the state, and what changes it.
//!
//! A selected thread is a pair of its server and its id, and the selection is the window's: every
//! server's screen holds the same one. What is done to several is done on each row's own screen,
//! and what failed is told together. The list is the one of every server (`one_list.rs`).

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rune::Mods;
use talia_native_client::Store;
use talia_native_client::connection::State as Connection;
use talia_native_client::shell::{self, Section, ThreadRow};
use talia_native_client::threads::actions::RowAction;
use talia_native_client::threads::snooze::Preset;
use talia_native_client::tidy::{self, End, Entry, Pick, Selection, Several, Tally};
use talia_native_client::time::Millis;

use crate::app::notices::Notice;
use crate::app::one_list::Listed;
use crate::app::{App, Main};

/// What the window knows of the selection.
#[derive(Default)]
pub struct Window {
    picked: Selection<Pick>,
    /// The threads the question about deleting several, or the dialog of a snooze time, is about.
    asked: Vec<Pick>,
    /// The time that dialog was given for them.
    snoozed: Option<Preset>,
}

/// One [`Window`] for the screens of every server.
pub type Shared = Arc<Mutex<Window>>;
/// The calls that are told together.
type Told = Arc<Mutex<Tally>>;

fn locked<T>(shared: &Mutex<T>) -> MutexGuard<'_, T> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Default)]
pub struct State {
    window: Shared,
    /// The threads that are moved together: the list does not go to one of them.
    leaving: Vec<String>,
    /// What the calls being sent belong to.
    sending: Option<Told>,
    deletion: Option<Deletion>,
    /// The width the list was dragged to, and where it is kept.
    width: Option<f32>,
    store: Option<Store>,
    /// Settled threads shown besides the first ten.
    settled_more: usize,
    /// Files of another program are held over the list, or over the row of this thread.
    over: bool,
    over_row: Option<String>,
}

/// Threads of this server that are deleted one after the other, as the web app does: a worktree is
/// asked about when the thread before it is gone.
struct Deletion {
    rest: VecDeque<(String, Told)>,
    /// The id and title of the one under way.
    current: Option<(String, String, Told)>,
    /// Some server's list was narrowed to projects when the question was answered.
    narrowed: bool,
}

/// Whether the working threads have a shelf of their own.
pub(crate) fn working_shelf(main: &Main) -> bool {
    main.device().on("sidebarWorkingShelfEnabled")
}

/// The pinned and active rows of the one list, which stand above its shelves.
#[must_use]
pub(crate) fn top_rows(all: &[Listed], shelved: bool) -> Vec<Listed> {
    let of = |section| all.iter().filter(move |it| it.row.section == section);
    let mut rows: Vec<Listed> = of(Section::Active).cloned().collect();
    if !shelved {
        // Without its shelf the working ones are listed with the active ones.
        rows.extend(of(Section::Working).cloned());
        rows = shell::without_shelf(rows);
    }
    rows
}

/// Whether a shelf of these rows is open: as asked, or because the open thread is in it.
#[must_use]
pub(crate) fn shelf_open(main: &Main, rows: &[Listed], asked: Option<bool>) -> bool {
    let open = |it: &Listed| !it.there && main.thread_id() == Some(it.row.id.as_str());
    asked.unwrap_or_else(|| rows.iter().any(open))
}

/// What each shelf is asked to be, and whether it is open: Working, Snoozed, Settled.
fn shelves(main: &Main, all: &[Listed]) -> [(Section, bool, Vec<Listed>); 3] {
    [
        (Section::Working, main.working_open),
        (Section::Snoozed, main.snoozed_open),
        (Section::Settled, main.settled_open),
    ]
    .map(|(section, asked)| {
        let rows = all.iter().filter(|it| it.row.section == section);
        let mut rows: Vec<Listed> = rows.cloned().collect();
        // Without its shelf the working ones are above, and there is none to open.
        let gone = section == Section::Working && !working_shelf(main);
        let open = !gone && shelf_open(main, &rows, asked);
        if section == Section::Settled {
            rows = main.settled_listed(rows);
        }
        (section, open, rows)
    })
}

/// The rows of the list from the top, as they are drawn; search results are not the list.
#[must_use]
pub fn drawn(app: &App) -> Vec<Pick> {
    let Some(main) = app.main() else {
        return Vec::new();
    };
    if !main.thread_query().is_empty() {
        return Vec::new();
    }
    let all = app.one_list(main);
    let mut rows = top_rows(&all, working_shelf(main));
    for (_, open, shelf) in shelves(main, &all) {
        if open {
            rows.extend(shelf);
        }
    }
    { rows.into_iter() }
        .map(|it| Pick {
            server: it.server,
            thread: it.row.id.clone(),
        })
        .collect()
}

/// The selected threads that are drawn, in the order in which they were picked: what the menu
/// counts and what is done to (`threadByKey`).
#[must_use]
pub fn picked_drawn(app: &App) -> Vec<Pick> {
    let Some(main) = app.main() else {
        return Vec::new();
    };
    let drawn = drawn(app);
    let window = locked(&main.tidy.window);
    let picked = window.picked.ids().iter();
    picked.filter(|one| drawn.contains(one)).cloned().collect()
}

fn row<'a>(app: &'a App, pick: &Pick) -> Option<&'a Arc<ThreadRow>> {
    let shell = &app.server_screen(&pick.server)?.view.shell;
    shell.threads.iter().find(|row| row.id == pick.thread)
}

/// The shelves stay as they are, also when the thread that held one open is gone: on the screens
/// of the servers of `picks` too.
fn keep_shelves(app: &mut App, picks: &[Pick]) -> bool {
    let Some(main) = app.main() else {
        return false;
    };
    let all = app.one_list(main);
    let [working, snoozed, settled] = shelves(main, &all).map(|(_, open, _)| Some(open));
    let narrowed = app.narrowed(main);
    let keep = |main: &mut Main| {
        (main.working_open, main.snoozed_open, main.settled_open) = (working, snoozed, settled);
    };
    if let Some(main) = app.main_mut() {
        keep(main);
    }
    for (server, _) in tidy::by_server(picks) {
        if let Some(main) = app.server_mut(&server) {
            keep(main);
        }
    }
    narrowed
}

/// How many the menu of the selected threads is about, and its entries. What the web app cannot
/// send later is off while the server of one of those threads is not reached.
#[must_use]
pub fn entries(app: &App) -> (usize, Vec<Entry>) {
    let mut rows = Vec::new();
    let mut away = Vec::new();
    let mut titles = true;
    for pick in picked_drawn(app) {
        let (Some(screen), Some(row)) = (app.server_screen(&pick.server), row(app, &pick)) else {
            continue;
        };
        rows.push(row.as_ref());
        if !matches!(screen.view.connection, Connection::Connected { .. }) {
            away.push(row.as_ref());
        }
        titles &= screen.offers().titles;
    }
    let mut entries = tidy::entries(&rows, app.now, titles);
    for entry in &mut entries {
        let off =
            tidy::needs_server(entry.action) && !tidy::targets(entry.action, &away).is_empty();
        entry.enabled &= !off;
    }
    (rows.len(), entries)
}

/// A press on a row with ⌘, Ctrl or Shift selects. True when this was one.
pub fn press(app: &mut App, pick: &Pick, mods: Mods) -> bool {
    if !mods.cmd && !mods.shift {
        if let Some(main) = app.main_mut() {
            main.clear_picks();
        }
        return false;
    }
    let order = drawn(app);
    let Some(main) = app.main() else {
        return false;
    };
    let open = main.thread_id().map(|id| Pick::new(app.shown_server(), id));
    let open = open.filter(|open| order.contains(open));
    let mut window = locked(&main.tidy.window);
    if mods.cmd {
        window.picked.toggle(pick, open.as_ref());
    } else {
        window.picked.range_to(pick, &order, open.as_ref());
    }
    true
}

/// The selected threads an entry is done to.
fn targets(app: &App, action: Several) -> Vec<Pick> {
    let mut picks = picked_drawn(app);
    picks.retain(|pick| {
        row(app, pick).is_some_and(|row| !tidy::targets(action, &[row.as_ref()]).is_empty())
    });
    picks
}

/// An entry of the menu of several threads, but the times of "Snooze".
pub fn several(app: &mut App, action: Several) {
    let picks = targets(app, action);
    if let Some(main) = app.main_mut() {
        main.close_row_menu();
    }
    let what = match action {
        Several::Unpin => RowAction::Unpin,
        Several::Settle => RowAction::Settle,
        Several::MarkUnread => RowAction::MarkUnread,
        Several::RegenerateTitle => RowAction::RegenerateTitle,
        Several::Delete => return ask_delete(app, picks),
        // Its times are picked one by one.
        Several::Snooze => return,
    };
    each(app, &picks, |main, id| main.row_action(id, what));
}

/// Ends the selection and does to each of `picks`, on its server's screen, what `one` does.
fn each(app: &mut App, picks: &[Pick], one: impl Fn(&mut Main, &str)) {
    if let Some(main) = app.main_mut() {
        main.clear_picks();
    }
    let told = Told::default();
    for (server, ids) in tidy::by_server(picks) {
        if let Some(main) = app.server_mut(&server) {
            main.send_together(ids, &told, &one);
        }
    }
}

pub fn snooze(app: &mut App, preset: &Preset, now: Millis) {
    let picks = targets(app, Several::Snooze);
    snooze_picks(app, &picks, preset, now);
}

fn snooze_picks(app: &mut App, picks: &[Pick], preset: &Preset, now: Millis) {
    let Some(main) = app.main_mut() else { return };
    main.close_row_menu();
    if preset.until(now).is_none() {
        let notice = Notice::error("Could not snooze thread");
        main.notify(notice.text("That snooze time has passed. Choose another time."));
        return;
    }
    each(app, picks, |main, id| main.snooze(id, preset, now));
}

/// "Custom…" of the menu of several: the dialog of one thread, for all of them.
pub fn snooze_custom(app: &mut App, now: Millis) {
    let picks = targets(app, Several::Snooze);
    let Some(first) = picks.first().cloned() else {
        return;
    };
    if let Some(main) = app.server_mut(&first.server) {
        main.open_snooze_form(&first.thread, now);
        main.snooze_form_for_several();
        locked(&main.tidy.window).asked = picks;
    }
}

/// The dialog of a snooze time has closed; where it was for several, they are snoozed.
pub fn snooze_asked(app: &mut App, now: Millis) {
    let Some(main) = app.main() else { return };
    let mut window = locked(&main.tidy.window);
    let Some(preset) = window.snoozed.take() else {
        return;
    };
    let picks = std::mem::take(&mut window.asked);
    drop(window);
    snooze_picks(app, &picks, &preset, now);
}

fn ask_delete(app: &mut App, picks: Vec<Pick>) {
    let first = picks
        .first()
        .and_then(|pick| row(app, pick))
        .map(Arc::clone);
    let (Some(first), Some(main)) = (first, app.main()) else {
        return;
    };
    // With several servers the question says whose they are.
    let whose = app.several_servers().then(|| {
        let mut whose = Vec::new();
        for (server, ids) in tidy::by_server(&picks) {
            let screen = app.server_screen(&server);
            let name = screen.map_or("another server", |screen| screen.environment.as_str());
            whose.push(format!("{} on {name}", ids.len()));
        }
        format!("{}.", whose.join(", "))
    });
    let count = picks.len();
    locked(&main.tidy.window).asked = picks;
    if let Some(main) = app.main_mut() {
        main.ask_about_several(first, count, whose);
    }
}

/// The button of "Delete 3 threads?", on the screen of `server`: those it counted, each on its own
/// server.
pub fn delete_confirmed(app: &mut App, server: &str) {
    let Some(main) = app.server_mut(server) else {
        return;
    };
    if !main.take_question_about_several() {
        return;
    }
    let picks = std::mem::take(&mut locked(&main.tidy.window).asked);
    let narrowed = keep_shelves(app, &picks);
    let told = Told::default();
    // All are counted before the first can end.
    for _ in &picks {
        locked(&told).sent();
    }
    for (server, ids) in tidy::by_server(&picks) {
        if let Some(main) = app.server_mut(&server) {
            main.delete_in_turn(ids, narrowed, &told);
        } else {
            // Its server is not here any more: nothing of it can be deleted.
            for _ in &ids {
                locked(&told).end(End::Done);
            }
        }
    }
}

impl Main {
    /// Takes up what the list was like last time, and the window's selection.
    pub fn load_tidy(&mut self, store: Store, window: Shared) {
        self.tidy.width = store.list_width();
        self.tidy.store = Some(store);
        self.tidy.window = window;
    }

    /// The environment of this screen's server.
    fn server(&self) -> &str {
        &self.quotes.environment
    }

    /// The width the user wants the list to have; a small window gives it less.
    #[must_use]
    pub fn list_wanted(&self) -> f32 {
        self.tidy.width.unwrap_or(tidy::LIST_WIDTH)
    }

    /// The list's edge is dragged: `to` is where the pointer asks for it, in a window of this
    /// width. Far enough in, the list hides, as the web app's does.
    pub fn resize_list(&mut self, to: f32, window: f32) {
        self.sidebar_hidden = to < tidy::HIDES_UNDER;
        if !self.sidebar_hidden {
            self.tidy.width = Some(tidy::list_width(to, window));
        }
    }

    /// The drag has ended.
    pub fn keep_list_width(&mut self) {
        let Some(store) = &self.tidy.store else {
            return;
        };
        if let Err(error) = store.keep_list_width(self.tidy.width) {
            let notice = Notice::error("The list's width was not saved");
            self.notify(notice.text(error.to_string()));
        }
    }

    /// A double click on the edge: as wide as it was before it was ever dragged.
    pub fn reset_list_width(&mut self) {
        self.sidebar_hidden = false;
        self.tidy.width = None;
        self.keep_list_width();
    }

    /// The filter by project has changed: the list starts over.
    pub(in crate::app) fn list_scope_changed(&mut self) {
        self.clear_picks();
        self.tidy.settled_more = 0;
    }

    #[must_use]
    pub fn files_over_list(&self) -> bool {
        self.tidy.over && self.tidy.over_row.is_none()
    }

    pub fn hold_files_over_list(&mut self, over: bool) {
        self.tidy.over = over;
    }

    /// The thread on whose row files are held.
    #[must_use]
    pub fn files_over_row(&self) -> Option<&str> {
        self.tidy.over_row.as_deref()
    }

    pub fn hold_files_over_row(&mut self, thread: &str, over: bool) {
        if over {
            self.tidy.over_row = Some(thread.to_owned());
        } else if self.files_over_row() == Some(thread) {
            self.tidy.over_row = None;
        }
    }

    /// The files have been let go.
    pub fn let_files_go(&mut self) {
        self.tidy.over = false;
        self.tidy.over_row = None;
    }

    pub fn show_more_settled(&mut self) {
        self.tidy.settled_more += tidy::SETTLED_MORE;
    }

    /// The settled threads the shelf lists: the first ones, and the open one if it is further
    /// down.
    #[must_use]
    pub(crate) fn settled_listed(&self, all: Vec<Listed>) -> Vec<Listed> {
        let open = |it: &Listed| !it.there && self.thread_id() == Some(it.row.id.as_str());
        let limit = tidy::SETTLED_FIRST + self.tidy.settled_more;
        tidy::page(&all, open, limit)
    }

    /// The selected threads, of every server.
    #[must_use]
    pub fn picked(&self) -> Vec<Pick> {
        locked(&self.tidy.window).picked.ids().to_vec()
    }

    #[must_use]
    pub fn is_picked(&self, server: &str, thread: &str) -> bool {
        let window = locked(&self.tidy.window);
        let mut picked = window.picked.ids().iter();
        picked.any(|one| one.thread == thread && *one.server == *server)
    }

    /// False when nothing was selected.
    pub fn clear_picks(&mut self) -> bool {
        let mut window = locked(&self.tidy.window);
        let had = !window.picked.is_empty();
        window.picked.clear();
        had
    }

    /// What `act` opens is no press of the user's: the selection stays.
    pub(in crate::app) fn keeping_picks(&mut self, act: impl FnOnce(&mut Self)) {
        let kept = locked(&self.tidy.window).picked.clone();
        act(self);
        locked(&self.tidy.window).picked = kept;
    }

    /// Whether the list still draws the row of this thread, as far as its screen knows.
    fn draws(&self, row: &ThreadRow, narrowed: bool) -> bool {
        self.lists(&row.project_id, narrowed)
            && match row.section {
                Section::Active => true,
                Section::Working => self.working_open == Some(true) || !working_shelf(self),
                Section::Snoozed => self.snoozed_open == Some(true),
                Section::Settled => self.settled_open == Some(true),
                Section::Unlisted => false,
            }
    }

    /// Whether this one leaves the list with those being moved or deleted.
    pub(in crate::app) fn leaves_too(&self, thread: &str) -> bool {
        let moved = self.tidy.leaving.iter().any(|one| one == thread);
        moved
            || self.tidy.deletion.as_ref().is_some_and(|deletion| {
                let current = deletion.current.as_ref();
                current.is_some_and(|(id, ..)| id == thread)
                    || deletion.rest.iter().any(|(id, _)| id == thread)
            })
    }

    /// What a call that is about to be sent belongs to; it is counted there.
    pub(in crate::app) fn sending_batch(&self) -> Option<Arc<Mutex<Tally>>> {
        let told = self.tidy.sending.as_ref()?;
        locked(told).sent();
        Some(Arc::clone(told))
    }

    /// Does to each of `ids` what `one` does to one thread, as part of `told`.
    fn send_together(&mut self, ids: Vec<String>, told: &Told, one: &impl Fn(&mut Self, &str)) {
        self.tidy.sending = Some(Arc::clone(told));
        self.tidy.leaving.clone_from(&ids);
        for id in &ids {
            one(self, id);
        }
        self.tidy.sending = None;
        self.tidy.leaving.clear();
    }

    /// The server has answered what was done to a thread. `batch`: it was done to several at
    /// once. True when it was refused.
    pub(in crate::app) fn row_answered(
        &mut self,
        batch: Option<Arc<Mutex<Tally>>>,
        thread: &str,
        action: RowAction,
        refused: Option<String>,
    ) -> bool {
        let failed = refused.is_some();
        let title = self.listed(thread).map(|row| row.title.clone());
        let together = match action {
            RowAction::Snooze => Some(Several::Snooze),
            RowAction::RegenerateTitle => Some(Several::RegenerateTitle),
            _ => None,
        };
        let Some((told, together)) = batch.as_ref().zip(together) else {
            if let Some(why) = refused {
                let why = match &title {
                    Some(title) if batch.is_some() => tidy::named(&[title], &why),
                    _ => why,
                };
                self.notify(Notice::error(action.failed()).text(why));
            }
            return failed;
        };
        let end = match refused {
            Some(why) => End::Failed {
                title: title.unwrap_or_default(),
                why,
            },
            None => End::Done,
        };
        self.ended(told, together, end);
        failed
    }

    /// One of several has ended; with the last, what failed is told.
    fn ended(&mut self, told: &Told, action: Several, end: End) {
        let mut tally = locked(told);
        if tally.end(end) {
            let said = tally.told(action);
            drop(tally);
            for (title, text) in said {
                self.notify(Notice::error(title).text(text));
            }
        }
    }

    /// Deletes this server's `ids` one after the other, after those already under way.
    fn delete_in_turn(&mut self, ids: Vec<String>, narrowed: bool, told: &Told) {
        let more = ids.into_iter().map(|id| (id, Arc::clone(told)));
        if let Some(deletion) = &mut self.tidy.deletion {
            deletion.rest.extend(more);
            deletion.narrowed = narrowed;
            return;
        }
        self.tidy.deletion = Some(Deletion {
            rest: more.collect(),
            current: None,
            narrowed,
        });
        self.delete_next();
    }

    fn delete_next(&mut self) {
        loop {
            let Some(deletion) = &mut self.tidy.deletion else {
                return;
            };
            let Some((id, told)) = deletion.rest.pop_front() else {
                break;
            };
            let narrowed = deletion.narrowed;
            // As the web app: one that has left the list's drawn rows meanwhile is not deleted.
            let row = self.view.shell.thread(&id);
            let row = row.filter(|row| !self.is_deleting(&row.id) && self.draws(row, narrowed));
            let Some(row) = row.map(Arc::clone) else {
                self.ended(&told, Several::Delete, End::Done);
                continue;
            };
            if let Some(deletion) = &mut self.tidy.deletion {
                deletion.current = Some((row.id.clone(), row.title.clone(), told));
            }
            self.delete_asked(row);
            return;
        }
        self.tidy.deletion = None;
        let server = self.server().to_owned();
        let shell = &self.view.shell;
        locked(&self.tidy.window)
            .picked
            .remove(|one| *one.server == *server && shell.thread(&one.thread).is_none());
    }

    /// The one under way has come to its end. False where this thread is not it.
    fn deletion_over(&mut self, thread: &str, end: impl FnOnce(String) -> End) -> bool {
        let Some(deletion) = &mut self.tidy.deletion else {
            return false;
        };
        let ours = deletion.current.take_if(|(id, ..)| id == thread);
        let Some((_, title, told)) = ours else {
            return false;
        };
        self.ended(&told, Several::Delete, end(title));
        self.delete_next();
        true
    }

    /// A deletion has come to its end. True when it was one of several, whose failures are told
    /// together.
    pub(in crate::app) fn deletion_ended(&mut self, thread: &str, failure: Option<&str>) -> bool {
        if failure.is_none() {
            let server = self.server().to_owned();
            locked(&self.tidy.window)
                .picked
                .remove(|one| *one.server == *server && one.thread == thread);
        }
        self.deletion_over(thread, |title| match failure {
            Some(why) => End::Failed {
                title,
                why: why.to_owned(),
            },
            None => End::Done,
        })
    }

    /// [`Main::deletion_ended`] of one that may have been deleted: the connection was lost.
    pub(in crate::app) fn deletion_unknown(&mut self, thread: &str, why: &str) -> bool {
        self.deletion_over(thread, |title| End::Unknown {
            title,
            why: why.to_owned(),
        })
    }

    /// The dialog of a snooze time was answered for the selected threads.
    pub(in crate::app) fn snooze_several_at(&mut self, preset: Preset) {
        locked(&self.tidy.window).snoozed = Some(preset);
    }
}
