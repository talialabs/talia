//! Tidying the thread list: selecting several, ordering by hand, undo, its width, the filter by
//! machine: the state, and what changes it.
//!
//! A selected thread is a pair of its server and its id, and the selection is the window's: every
//! server's screen holds the same one. What is done to several is done on each row's own screen,
//! and what failed is told together. The list is the one of every server (`one_list.rs`).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rune::Mods;
use talia_native_client::Store;
use talia_native_client::connection::State as Connection;
use talia_native_client::glance;
use talia_native_client::shell::inbox::Kind;
use talia_native_client::shell::{self, Section, ThreadRow, order};
use talia_native_client::thread_groups::Group;
use talia_native_client::threads::actions::RowAction;
use talia_native_client::threads::snooze::Preset;
use talia_native_client::tidy::{self, End, Entry, Part, Pick, Selection, Several, Tally};
use talia_native_client::time::Millis;

use talia_native_client::thread_menu::Title;

use crate::app::folders;
use crate::app::notices::Notice;
use crate::app::one_list::Listed;
use crate::app::shift_guard::{self, Headings, Shape};
use crate::app::short_list;
use crate::app::thread_groups::{Asks, Entry as Line, Grouping};
use crate::app::{App, Main};
use crate::{folders_view, thread_groups_view};

/// What the window knows of the selection.
#[derive(Default)]
pub struct Window {
    picked: Selection<Pick>,
    /// The threads the question about deleting several, or the dialog of a snooze time, is about.
    asked: Vec<Pick>,
    /// Their titles, for one whose server is gone by the time of the answer.
    titles: Vec<String>,
    /// The time that dialog was given for them.
    snoozed: Option<Preset>,
    /// How wide the user made the list.
    width: Option<f32>,
    /// The servers whose threads the list leaves out, by environment.
    hidden: Vec<String>,
    /// The list by project folders.
    folders: folders::Window,
    /// Which rows have just moved under the pointer.
    guard: shift_guard::Guard,
    /// Where the short list has drawn its rows since a question about deleting several was
    /// answered, until the last of them is gone. It closes other sections than the cards do.
    drawn_in_short: Vec<(Pick, Place)>,
    /// The short list is chosen, as the last screen that read the choices said.
    short: bool,
    /// Which of its two lower sections, Snoozed and Settled, are open.
    low_open_in_short: Vec<Section>,
    /// The pins of each server, by environment: one that is pinned goes above them all.
    pins: HashMap<String, Pins>,
}

/// What a server's list has of pinned threads.
#[derive(Default)]
struct Pins {
    /// The first of their keys.
    first: Option<String>,
    /// The threads pinned since that the list does not show so yet, each with its key.
    sent: Vec<(String, String)>,
}

/// What the section of the short list goes by that a row is in.
#[derive(PartialEq)]
struct Place {
    section: Section,
    mark: Option<glance::Mark>,
    pinned: bool,
    group: Option<String>,
}

impl Place {
    fn of(row: &ThreadRow) -> Self {
        Self {
            section: row.section,
            mark: glance::shown(row, None).mark,
            pinned: row.pinned,
            group: row.group.as_deref().map(|member| member.group.id.clone()),
        }
    }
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
    /// Those sent to be told together that have not been heard of.
    open: Vec<Open>,
    /// Threads this screen has deleted: their rows may stand a moment longer.
    deleted: Vec<String>,
    /// Where what the list was like is kept.
    store: Option<Store>,
    /// Settled threads shown besides the first ten.
    settled_more: usize,
    /// Whether the filter by machine is unfolded, where the user said.
    machines_open: Option<bool>,
    /// Files of another program are held over the list, or over the row of this thread.
    over: bool,
    over_row: Option<String>,
    /// They are held over this pane.
    over_pane: Option<super::PaneId>,
    /// The pointer is on the list's edge, and a press of it holds the edge.
    edge_pointed: bool,
    edge_held: bool,
}

/// One call of several that are told together.
struct Open {
    told: Told,
    action: Several,
    thread: String,
    title: String,
}

/// What is done to several that is told together.
fn told_together(action: RowAction) -> Option<Several> {
    match action {
        RowAction::Snooze => Some(Several::Snooze),
        RowAction::RegenerateTitle => Some(Several::RegenerateTitle),
        _ => None,
    }
}

/// A tally for calls of one press: with several servers its words name them.
fn tally(app: &App) -> Told {
    let told = Told::default();
    locked(&told).names_servers = app.several_servers();
    told
}

/// Ends one of several, and returns what there is to tell when it was the last.
fn end(told: &Told, action: Several, end: End) -> Vec<Notice> {
    let mut tally = locked(told);
    if !tally.end(end) {
        return Vec::new();
    }
    let named = tally.names_servers;
    let failed = tally.told(action).into_iter();
    let failed = failed.map(|(title, text)| Notice::error(title).text(text));
    let kept = tally.kept_told().into_iter();
    let kept = kept.map(|(title, text)| Notice::info(title).text(text));
    let notices = failed.chain(kept).map(|notice| {
        if named {
            notice.naming_servers()
        } else {
            notice
        }
    });
    notices.collect()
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

/// Whether the working threads have a shelf of their own. Folders separate the work already, so
/// with them there is none.
pub(crate) fn working_shelf(main: &Main) -> bool {
    main.device().on("sidebarWorkingShelfEnabled") && !folders::on(main)
}

/// The pinned and active rows of the one list, which stand above its shelves.
#[must_use]
pub(crate) fn top_rows(all: &[Listed], shelved: bool) -> Vec<Listed> {
    let of = |section| all.iter().filter(move |it| it.row.section == section);
    let mut rows: Vec<Listed> = of(Section::Active).cloned().collect();
    if !shelved {
        // Without its shelf the working ones are listed with the active ones.
        rows.extend(of(Section::Working).cloned());
        // With groups the order is made before they gather their threads.
        if rows.iter().all(|it| it.group.is_none()) {
            rows = shell::without_shelf(rows);
        }
    }
    rows
}

/// Whether a shelf with these rows is open, and those of them that it shows: a closed one shows
/// the open thread's own, and Settled comes a page at a time. For whatever draws, counts or walks
/// the list.
#[must_use]
pub(crate) fn shelf(main: &Main, section: Section, rows: Vec<Listed>) -> (bool, Vec<Listed>) {
    let chosen = |it: &Listed| !it.there && main.stays_on_shelf(section, &it.row.id);
    let open = main.shelf_open(section);
    let rows = if !open {
        rows.into_iter().filter(chosen).collect()
    } else if section == Section::Settled {
        main.settled_listed(rows)
    } else {
        rows
    };
    (open, rows)
}

/// In the order of the list.
const SHELVES: [Section; 3] = [Section::Working, Section::Snoozed, Section::Settled];

/// The shelves of the list, whether each is open, and the rows that it shows: Working, Snoozed,
/// Settled.
pub(super) fn shelves(main: &Main, all: &[Listed]) -> [(Section, bool, Vec<Listed>); 3] {
    SHELVES.map(|section| {
        // Without its shelf the working ones are above, and there is none to open.
        if section == Section::Working && !working_shelf(main) {
            return (section, false, Vec::new());
        }
        let rows = all.iter().filter(|it| it.row.section == section);
        let (open, rows) = shelf(main, section, rows.cloned().collect());
        (section, open, rows)
    })
}

impl App {
    /// No files are held over the list any more, whichever server was shown when they came. True
    /// where some were.
    pub(crate) fn let_files_go(&mut self) -> bool {
        let shown = self.main_mut().is_some_and(Main::let_files_go);
        let parked = self.machines.every_parked();
        parked.fold(shown, |any, main| main.let_files_go() || any)
    }
}

/// Leaves the threads of the servers `hidden` out of the list, and keeps that for the next
/// start. A project of theirs that the list was narrowed to no longer narrows it. Returns when the
/// search wants to look again.
pub fn show_servers(app: &mut App, hidden: Vec<String>) -> Option<Millis> {
    let now = app.time();
    let main = app.main_mut()?;
    main.clear_picks();
    main.tidy.settled_more = 0;
    // The filter stays unfolded where it is being used, also once nothing is filtered out.
    if main.places.menu {
        main.tidy.machines_open = Some(main.machines_open());
    }
    locked(&main.tidy.window).hidden.clone_from(&hidden);
    let kept = main
        .tidy
        .store
        .as_ref()
        .map(|store| store.keep_hidden_servers(&hidden));
    if let Some(Err(error)) = kept {
        let notice = Notice::error("The filter was not saved");
        main.notify(notice.text(error.to_string()));
    }
    let mut due = None;
    for server in &hidden {
        if let Some(screen) = app.server_mut(server)
            && !screen.scoped_projects().is_empty()
        {
            due = due
                .into_iter()
                .chain(screen.set_scope(Vec::new(), now))
                .min();
        }
    }
    due
}

/// The lines of the list by which it counts as another: its rows, and the headings of folders and
/// groups, which can change places while every row is folded away.
pub(crate) fn placed(app: &App) -> Vec<Pick> {
    let Some(main) = app.main().filter(|main| main.thread_query().is_empty()) else {
        return Vec::new();
    };
    if short_list::on(main) {
        return app.short_list(main).places();
    }
    // What is written and not sent stands above the cards.
    let drafts = app.every_draft(main).into_iter();
    let drafts = drafts.map(|(server, draft)| Pick {
        server,
        thread: draft.id,
    });
    drafts.chain(in_the_cards(app, main, false)).collect()
}

/// Where the headings of the shelves are in a list that draws these rows.
pub(crate) fn headings(main: &Main, all: &[Listed], drawn: &[Pick]) -> Headings {
    let shelves = shelves(main, all);
    let mut above = [0; 3];
    // From the last row up. Of a shelf's rows a closed group hides some: those are not drawn.
    let rows: Vec<&Pick> = drawn.iter().filter(|pick| !is_heading(pick)).collect();
    let mut rows = &rows[..];
    for (at, (_, _, on)) in shelves.iter().enumerate().rev() {
        let on: HashSet<(&str, &str)> = { on.iter() }
            .map(|it| (&*it.server, it.row.id.as_str()))
            .collect();
        while let Some((last, before)) = rows.split_last()
            && on.contains(&(&*last.server, last.thread.as_str()))
        {
            rows = before;
        }
        above[at] = rows.len();
    }
    // A shelf with nothing on it has no heading either.
    let mut heads = 0;
    for (at, (section, ..)) in shelves.iter().enumerate() {
        above[at] += heads;
        heads += usize::from(all.iter().any(|it| it.row.section == *section));
    }
    Headings {
        open: SHELVES.map(|section| main.shelf_open(section)),
        above,
    }
}

/// Which list it is, and which of its shelves or sections are open (`shelfLayoutKey`): where that
/// changes the list lands at once.
pub(crate) fn shape(app: &App, main: &Main, all: &[Listed]) -> Shape {
    let short = short_list::on(main);
    let mut bits = vec![short, folders::on(main)];
    if short {
        let kept = app.short_kept();
        let closed = [Kind::Pinned, Kind::NeedsYou, Kind::Idle, Kind::Drafts].into_iter();
        bits.extend(
            closed
                .chain([Kind::Working])
                .map(|kind| kept.is_closed(kind)),
        );
        bits.extend([Section::Snoozed, Section::Settled].map(|low| main.low_open_in_short(low)));
    } else {
        let shelves = shelves(main, all);
        bits.extend(shelves.map(|(_, open, rows)| open && !rows.is_empty()));
    }
    { bits.into_iter() }.fold(0, |all, bit| all << 1 | Shape::from(bit))
}

/// The rows of the list from the top, as they are drawn; search results are not the list.
#[must_use]
pub fn drawn(app: &App) -> Vec<Pick> {
    in_the_list(app, false)
}

/// The same, and with `closed` also those under the heading of a closed group: the list has them
/// (`threadByKey`), and does not draw them.
fn in_the_list(app: &App, closed: bool) -> Vec<Pick> {
    let Some(main) = app.main() else {
        return Vec::new();
    };
    if !main.thread_query().is_empty() {
        return Vec::new();
    }
    if short_list::on(main) {
        return app.short_list(main).picks();
    }
    let mut rows = in_the_cards(app, main, closed);
    rows.retain(|pick| !is_heading(pick));
    rows
}

/// Stands for the server of a heading of a folder or a group among the rows: no server is called so.
const HEADING: &str = "a heading";

fn heading(name: &str) -> Pick {
    Pick {
        server: HEADING.into(),
        thread: name.to_owned(),
    }
}

fn is_heading(pick: &Pick) -> bool {
    &*pick.server == HEADING
}

/// The rows of the cards from the top, and the headings of folders and groups between them.
fn in_the_cards(app: &App, main: &Main, closed: bool) -> Vec<Pick> {
    let all = app.one_list(main);
    let row = |it: &Listed| Pick {
        server: Arc::clone(&it.server),
        thread: it.row.id.clone(),
    };
    let of = |rows: &[Listed], lines: Option<&[Line]>| -> Vec<Pick> {
        match lines {
            // What is under a heading that is closed is not drawn.
            Some(lines) if !closed => { lines.iter() }
                .filter_map(|line| match line {
                    Line::Row(at) | Line::Folded(at) => rows.get(*at).map(row),
                    Line::Head(head) => {
                        let key = thread_groups_view::key(head.part, &head.group.id);
                        Some(heading(&key))
                    }
                    Line::Folder(folder) => Some(heading(&folder.key)),
                    // It has a room of its own: what comes after it moves with it.
                    Line::More(folder) => Some(heading(&format!("more {}", folder.key))),
                })
                .collect(),
            _ => rows.iter().map(row).collect(),
        }
    };
    let mut picks = if folders::on(main) {
        let (rows, lines) = folders_view::lines(app, main, &all, app.folder_tree(main, &all));
        of(&rows, Some(&lines))
    } else {
        let rows = top_rows(&all, working_shelf(main));
        let lines = app.group_lines(main, &rows, Section::Active);
        of(&rows, lines.as_deref())
    };
    for (section, _, rows) in shelves(main, &all) {
        let lines = app.group_lines(main, &rows, section);
        picks.extend(of(&rows, lines.as_deref()));
    }
    picks
}

/// The selected threads that the list has and that are not being deleted, in the order in which
/// they were picked: what the menu counts and what is done to (`threadByKey`). One whose group was
/// closed is still selected; one on a closed shelf or in a closed folder is not.
#[must_use]
pub fn picked_drawn(app: &App) -> Vec<Pick> {
    let Some(main) = app.main() else {
        return Vec::new();
    };
    let listed = in_the_list(app, true);
    let window = locked(&main.tidy.window);
    let picked = window.picked.ids().iter();
    let going = |one: &Pick| {
        let screen = app.server_screen(&one.server);
        screen.is_some_and(|screen| screen.goes(&one.thread))
    };
    let picked = picked.filter(|one| listed.contains(one) && !going(one));
    picked.cloned().collect()
}

fn row<'a>(app: &'a App, pick: &Pick) -> Option<&'a Arc<ThreadRow>> {
    let shell = &app.server_screen(&pick.server)?.view.shell;
    shell.threads.iter().find(|row| row.id == pick.thread)
}

/// Notes where the rows of the short list are, while several threads are deleted one by one.
fn note_drawn_in_short(app: &App, main: &Main) {
    let rows: Vec<(Pick, Place)> = { app.short_list(main).picks().into_iter() }
        .filter_map(|pick| {
            let place = Place::of(row(app, &pick)?);
            Some((pick, place))
        })
        .collect();
    let mut window = locked(&main.tidy.window);
    for one in rows {
        if !window.drawn_in_short.contains(&one) {
            window.drawn_in_short.push(one);
        }
    }
}

/// The same at each turn of the app, and forgets it once the last is gone.
pub(super) fn follow_deletion_in_short(app: &App) {
    let Some(main) = app.main() else { return };
    let deletes = |(_, screen): (&str, &Main)| screen.tidy.deletion.is_some();
    if app.every_screen(main).any(deletes) {
        if short_list::on(main) {
            note_drawn_in_short(app, main);
        }
    } else {
        locked(&main.tidy.window).drawn_in_short.clear();
    }
}

/// The shelves stay as they are, also when the thread that held one open is gone: on the screens
/// of the servers of `picks` too. The short list has none of them, and its rows are noted.
fn keep_shelves(app: &mut App, picks: &[Pick]) -> bool {
    let Some(main) = app.main() else {
        return false;
    };
    if short_list::on(main) {
        note_drawn_in_short(app, main);
        return app.narrowed(main);
    }
    locked(&main.tidy.window).drawn_in_short.clear();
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
    let join = groups(app).map(|groups| !groups.is_empty());
    let mut entries = tidy::entries(&rows, app.now, titles, join);
    for entry in &mut entries {
        // The web app greys it for all that are selected, not for those in a group alone.
        let of = match entry.action {
            Several::Ungroup => Several::Group,
            action => action,
        };
        let off = tidy::needs_server(of) && !tidy::targets(of, &away).is_empty();
        entry.enabled &= !off;
    }
    (rows.len(), entries)
}

/// The groups that the selected threads can join; None where a server of theirs has groups off.
#[must_use]
pub fn groups(app: &App) -> Option<Vec<Group>> {
    let picks = picked_drawn(app);
    let on = |pick: &Pick| {
        let screen = app.server_screen(&pick.server);
        screen.is_some_and(|screen| screen.draws_groups())
    };
    if !picks.iter().all(on) {
        return None;
    }
    let has = picks.iter().map(|pick| {
        let member = row(app, pick)?.group.as_deref()?;
        Some(member.group.id.as_str())
    });
    let has: Vec<Option<&str>> = has.collect();
    Some(app.groups_to_join(app.main()?, &has))
}

/// Ends the selection and gives the threads of an entry, each with the group it is in.
fn take_grouping(app: &mut App, action: Several) -> Vec<Grouping> {
    let picks = targets(app, action);
    app.close_row_menus();
    if let Some(main) = app.main_mut() {
        main.clear_picks();
    }
    let threads = picks.iter();
    let threads = threads.filter_map(|pick| app.grouping(&pick.server, &pick.thread));
    threads.collect()
}

/// Puts the selected threads into this group.
pub fn join(app: &mut App, group: &Group) {
    let threads = take_grouping(app, Several::Group);
    app.set_groups(threads, Some(group));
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
    app.close_row_menus();
    let what = match action {
        Several::Unpin if app.main().is_some_and(asks_to_unpin) => return ask_unpin(app, picks),
        Several::Unpin => RowAction::Unpin,
        Several::Settle => RowAction::Settle,
        Several::MarkUnread => RowAction::MarkUnread,
        Several::RegenerateTitle => RowAction::RegenerateTitle,
        Several::Delete => return ask_delete(app, picks),
        Several::Group => {
            let threads = take_grouping(app, action);
            return app.ask_group(Asks::Add(threads));
        }
        Several::Ungroup => {
            let threads = take_grouping(app, action);
            return app.set_groups(threads, None);
        }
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
    together(app, picks, one);
}

/// Does to these what the button of each does; the selection stays.
pub(in crate::app) fn swept(app: &mut App, picks: &[Pick], action: RowAction) {
    match picks {
        [] => {}
        [one] => {
            if let Some(main) = app.server_mut(&one.server) {
                main.row_action(&one.thread, action);
            }
        }
        _ => together(app, picks, |main, id| main.row_action(id, action)),
    }
}

/// Does to each of `picks` what `one` does, and tells what fails of them together.
fn together(app: &mut App, picks: &[Pick], one: impl Fn(&mut Main, &str)) {
    let told = tally(app);
    for (server, ids) in tidy::by_server(picks) {
        if let Some(main) = app.server_mut(&server) {
            main.send_together(ids, &told, &one);
        }
    }
    if let Some(main) = app.main_mut() {
        main.part_with(picks);
    }
}

pub fn snooze(app: &mut App, preset: &Preset, now: Millis) {
    let picks = targets(app, Several::Snooze);
    snooze_picks(app, &picks, preset, now);
}

pub(in crate::app) fn snooze_picks(app: &mut App, picks: &[Pick], preset: &Preset, now: Millis) {
    app.close_row_menus();
    let Some(main) = app.main_mut() else { return };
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
    snooze_custom_of(app, picks, now);
}

/// The same dialog for these.
pub(in crate::app) fn snooze_custom_of(app: &mut App, picks: Vec<Pick>, now: Millis) {
    let Some(first) = picks.first().cloned() else {
        return;
    };
    app.close_row_menus();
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

fn asks_to_unpin(main: &Main) -> bool {
    main.device().on("confirmThreadUnpin")
}

impl App {
    pub(crate) fn asks_before_unpinning(&self) -> bool {
        self.main().is_some_and(asks_to_unpin)
    }
}

/// One question for all that are to be unpinned.
fn ask_unpin(app: &mut App, picks: Vec<Pick>) {
    let first = picks.first().and_then(|pick| row(app, pick));
    let (Some(first), Some(main)) = (first.map(Arc::clone), app.main()) else {
        return;
    };
    let count = picks.len();
    locked(&main.tidy.window).asked = picks;
    if let Some(main) = app.main_mut() {
        main.ask_unpin(first, Some(count));
    }
}

/// The button of "Unpin 3 threads?", on the screen of `server`.
pub fn unpin_confirmed(app: &mut App, server: &str) {
    let Some(main) = app.server_mut(server) else {
        return;
    };
    if !main.take_question_about_unpinning_several() {
        return;
    }
    let picks = std::mem::take(&mut locked(&main.tidy.window).asked);
    each(app, &picks, |main, id| {
        main.row_action(id, RowAction::Unpin);
    });
}

fn ask_delete(app: &mut App, picks: Vec<Pick>) {
    let first = picks
        .first()
        .and_then(|pick| row(app, pick))
        .map(Arc::clone);
    let titles: Vec<String> = { picks.iter() }
        .map(|pick| row(app, pick).map_or_else(String::new, |row| row.title.clone()))
        .collect();
    let (Some(first), Some(main)) = (first, app.main()) else {
        return;
    };
    // Switched off, they go at once (`confirmThreadDelete`).
    if !main.device().on("confirmThreadDelete") {
        delete_these(app, &picks, &titles);
        return;
    }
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
    let mut tasks = Vec::new();
    for (server, ids) in tidy::by_server(&picks) {
        if let Some(screen) = app.server_screen(&server) {
            let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
            tasks.extend(screen.tasks_of_threads(&ids));
        }
    }
    let said: Vec<String> = (whose.into_iter())
        .chain(tidy::tasks_go_too(&tasks))
        .collect();
    let whose = (!said.is_empty()).then(|| said.join("\n"));
    let count = picks.len();
    let mut window = locked(&main.tidy.window);
    window.asked = picks;
    window.titles = titles;
    drop(window);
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
    let mut window = locked(&main.tidy.window);
    let picks = std::mem::take(&mut window.asked);
    let titles = std::mem::take(&mut window.titles);
    drop(window);
    delete_these(app, &picks, &titles);
}

fn delete_these(app: &mut App, picks: &[Pick], titles: &[String]) {
    let narrowed = keep_shelves(app, picks);
    let told = tally(app);
    // All are counted before the first can end.
    for _ in picks {
        locked(&told).sent();
    }
    let mut said = Vec::new();
    for (server, ids) in tidy::by_server(picks) {
        if let Some(main) = app.server_mut(&server) {
            main.delete_in_turn(ids, narrowed, &told);
            continue;
        }
        // Its server is not here any more: nothing of it can be deleted.
        for (pick, title) in picks.iter().zip(titles) {
            if pick.server == server {
                let part = tidy::Part {
                    server: None,
                    title: title.clone(),
                };
                let why = "Its server is not here any more.".to_owned();
                said.extend(end(&told, Several::Delete, End::Failed(part, why)));
            }
        }
    }
    if let Some(main) = app.main_mut() {
        for notice in said {
            main.notify(notice);
        }
    }
}

impl Main {
    /// Takes up what the list was like last time, and the window's selection.
    pub fn load_tidy(&mut self, store: Store, window: Shared) {
        [self.working_open, self.snoozed_open, self.settled_open] = store.shelves_open();
        locked(&window).width = store.list_width();
        locked(&window).hidden = store.hidden_servers();
        locked(&window).folders.load(&store);
        self.tidy.store = Some(store);
        self.tidy.window = window;
        self.list_chosen();
    }

    /// Another list of the server has arrived.
    pub(in crate::app) fn note_pins(&self) {
        let threads = &self.view.shell.threads;
        let first = { threads.iter() }
            .filter_map(|row| row.pin_key.as_ref())
            .min();
        let mut window = locked(&self.tidy.window);
        let pins = window.pins.entry(self.server().to_owned()).or_default();
        pins.first = first.cloned();
        pins.sent.retain(|(thread, _)| {
            { self.view.shell.thread(thread) }.is_some_and(|row| row.pin_key.is_none())
        });
    }

    /// The key that lists `thread` above the pinned threads of every server.
    pub(in crate::app) fn key_above_pins(&self, thread: &str) -> Option<String> {
        self.note_pins();
        let mut window = locked(&self.tidy.window);
        let keys = window.pins.values().flat_map(|pins| {
            let sent = pins.sent.iter().map(|(_, key)| key);
            pins.first.iter().chain(sent)
        });
        let key = order::above_pins(keys.map(String::as_str))?;
        let pins = window.pins.entry(self.server().to_owned()).or_default();
        pins.sent.push((thread.to_owned(), key.clone()));
        Some(key)
    }

    /// The server did not pin it.
    pub(in crate::app) fn forget_pin(&self, thread: &str) {
        if let Some(pins) = locked(&self.tidy.window).pins.get_mut(self.server()) {
            pins.sent.retain(|(of, _)| of != thread);
        }
    }

    /// The choices were read: with the other list a selection made in this one is over, as it may
    /// hold rows that the other does not show.
    pub(in crate::app) fn list_chosen(&mut self) {
        let short = short_list::on(self);
        let before = std::mem::replace(&mut locked(&self.tidy.window).short, short);
        if before != short {
            self.clear_picks();
        }
    }

    pub(in crate::app) fn lists_short(&self) -> bool {
        locked(&self.tidy.window).short
    }

    /// What the shift guard is told (`Sidebar.shiftGuard.ts`).
    ///
    /// `told`: the server said what changed, and did not send its whole list.
    pub(crate) fn list_news(&self, told: bool) {
        locked(&self.tidy.window).guard.news(told);
    }

    /// The list lands at once with the next change.
    pub(crate) fn list_lands(&self) {
        locked(&self.tidy.window).guard.lands();
    }

    /// A server said something of its list since it was drawn.
    pub(crate) fn list_has_news(&self) -> bool {
        locked(&self.tidy.window).guard.has_news()
    }

    /// Whether the list that is drawn moves to `order`.
    pub(crate) fn list_would_move(&self, order: &[Pick], shape: Shape) -> bool {
        locked(&self.tidy.window).guard.moves(order, shape)
    }

    pub(crate) fn own_input(&self) {
        locked(&self.tidy.window).guard.own();
    }

    /// Whether a change from the list before may be seen moving.
    pub(crate) fn list_seen(&self, order: Vec<Pick>, shape: Shape, now: Millis) -> bool {
        locked(&self.tidy.window).guard.seen(order, shape, now)
    }

    /// The list is drawn with the headings of its shelves there.
    pub(crate) fn headings_seen(&self, headings: Headings, now: Millis) {
        locked(&self.tidy.window).guard.heads(headings, now);
    }

    /// Something at the foot of the list came or went: every line of it moved.
    pub(crate) fn list_slid(&self, now: Millis) {
        locked(&self.tidy.window).guard.foot(now);
    }

    /// Whether the list as a whole did not just move.
    pub(crate) fn list_stands(&self, now: Millis) -> bool {
        locked(&self.tidy.window).guard.stands(now)
    }

    /// Whether a press of the pointer on a shelf's heading counts: not on one that just moved.
    pub(crate) fn heading_takes_press(&self, section: Section, now: Millis) -> bool {
        let shelf = SHELVES.iter().position(|one| *one == section);
        shelf.is_none_or(|shelf| locked(&self.tidy.window).guard.takes_heading(shelf, now))
    }

    /// Whether a press of the pointer on a row counts: not one on a row that just moved.
    pub(crate) fn row_takes_press(&self, server: &Arc<str>, thread: &str, now: Millis) -> bool {
        locked(&self.tidy.window).guard.press(server, thread, now)
    }

    /// What the window knows of the folders.
    pub(crate) fn folder_window<T>(&self, with: impl FnOnce(&mut folders::Window) -> T) -> T {
        with(&mut locked(&self.tidy.window).folders)
    }

    /// Where what the list was like is kept; none in scenes.
    pub(crate) fn list_store(&self) -> Option<Store> {
        self.tidy.store.clone()
    }

    /// Whether the list leaves out the threads of this server.
    #[must_use]
    pub fn hides(&self, server: &str) -> bool {
        let window = locked(&self.tidy.window);
        window.hidden.iter().any(|one| one == server)
    }

    #[must_use]
    pub fn hidden_servers(&self) -> Vec<String> {
        locked(&self.tidy.window).hidden.clone()
    }

    /// The filter by machine is open where something is filtered out, until the user says.
    #[must_use]
    pub fn machines_open(&self) -> bool {
        let filtered = !locked(&self.tidy.window).hidden.is_empty();
        self.tidy.machines_open.unwrap_or(filtered)
    }

    pub fn toggle_machines(&mut self) {
        self.tidy.machines_open = Some(!self.machines_open());
    }

    /// The environment of this screen's server.
    pub(super) fn server(&self) -> &str {
        &self.quotes.environment
    }

    /// The width the user wants the list to have; a small window gives it less.
    #[must_use]
    pub fn list_wanted(&self) -> f32 {
        let width = locked(&self.tidy.window).width;
        width.unwrap_or(tidy::LIST_WIDTH)
    }

    /// The list's edge is dragged: `to` is where the pointer asks for it, in a window of this
    /// width. Far enough in, the list hides, as the web app's does.
    pub fn resize_list(&mut self, to: f32, window: f32) {
        self.sidebar_hidden = to < tidy::HIDES_UNDER;
        if !self.sidebar_hidden {
            locked(&self.tidy.window).width = Some(tidy::list_width(to, window));
        }
    }

    /// A window that gets too narrow for the list and the thread hides the list, and shows it again
    /// when it gets wider. In between it is there when the user asks for it.
    pub(super) fn list_gives_way(&mut self, window: f32) {
        match (window < tidy::GIVES_WAY_UNDER, self.list_gave_way) {
            (true, None) => {
                self.list_gave_way = Some(!self.sidebar_hidden);
                self.sidebar_hidden = true;
            }
            (false, Some(hid)) => {
                self.list_gave_way = None;
                self.sidebar_hidden &= !hid;
            }
            _ => {}
        }
    }

    /// The drag has ended.
    pub fn keep_list_width(&mut self) {
        let Some(store) = &self.tidy.store else {
            return;
        };
        let width = locked(&self.tidy.window).width;
        if let Err(error) = store.keep_list_width(width) {
            let notice = Notice::error("The list's width was not saved");
            self.notify(notice.text(error.to_string()));
        }
    }

    /// A shelf was opened or closed by hand: it stays so over a restart.
    pub(crate) fn keep_shelf(&mut self, shelf: usize, open: bool) {
        let Some(store) = &self.tidy.store else {
            return;
        };
        if let Err(error) = store.keep_shelf_open(shelf, open) {
            let notice = Notice::error("The section was not saved");
            self.notify(notice.text(error.to_string()));
        }
    }

    /// A double click on the edge: as wide as it was before it was ever dragged.
    pub fn reset_list_width(&mut self) {
        self.sidebar_hidden = false;
        locked(&self.tidy.window).width = None;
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

    /// Whether the list's edge shows its line.
    #[must_use]
    pub fn edge_lit(&self) -> bool {
        self.tidy.edge_pointed || self.tidy.edge_held
    }

    pub fn point_edge(&mut self, on: bool) {
        self.tidy.edge_pointed = on;
    }

    pub fn hold_edge(&mut self, held: bool) {
        self.tidy.edge_held = held;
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

    #[must_use]
    pub(crate) fn files_over_pane(&self) -> bool {
        self.tidy.over_pane == Some(self.pane())
    }

    pub(crate) fn hold_files_over_pane(&mut self, over: bool) {
        // Without a thread there is no message they could go to.
        if over && self.thread_id().is_some() {
            self.tidy.over_pane = Some(self.pane());
        } else if self.files_over_pane() {
            self.tidy.over_pane = None;
        }
    }

    /// No files are held here any more. True where some were.
    fn let_files_go(&mut self) -> bool {
        let row = self.tidy.over_row.take().is_some();
        let pane = self.tidy.over_pane.take().is_some();
        std::mem::take(&mut self.tidy.over) || row || pane
    }

    pub fn show_more_settled(&mut self) {
        self.tidy.settled_more += tidy::SETTLED_MORE;
    }

    /// The settled threads the shelf lists: the first ones, and the open one if it is further
    /// down.
    #[must_use]
    pub(crate) fn settled_listed(&self, all: Vec<Listed>) -> Vec<Listed> {
        let open = |it: &Listed| !it.there && self.thread_id() == Some(it.row.id.as_str());
        self.settled_page(&all, open)
    }

    /// The same of rows in any order; `open` finds the open thread's.
    pub(crate) fn settled_page<T: Clone>(&self, all: &[T], open: impl Fn(&T) -> bool) -> Vec<T> {
        let limit = tidy::SETTLED_FIRST + self.tidy.settled_more;
        tidy::page(all, open, limit)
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
        // One in a group stays with it while it works (`thread_groups::in_place`).
        let in_place = row.group.is_some() && self.draws_groups();
        self.lists(&row.project_id, narrowed)
            && if let Some(drawn) = self.drawn_in_short(row) {
                drawn
            } else {
                match row.section {
                    Section::Active => true,
                    Section::Working if in_place || !working_shelf(self) => true,
                    Section::Unlisted => false,
                    section => {
                        self.shelf_open_here(section) || self.stays_on_shelf(section, &row.id)
                    }
                }
            }
    }

    /// The same by the rows noted of the short list, while several of them are being deleted.
    fn drawn_in_short(&self, row: &ThreadRow) -> Option<bool> {
        let window = locked(&self.tidy.window);
        let mut drawn = window.drawn_in_short.iter();
        let place = Place::of(row);
        (!window.drawn_in_short.is_empty()).then(|| {
            drawn.any(|(pick, at)| {
                pick.thread == row.id && *pick.server == *self.quotes.environment && *at == place
            })
        })
    }

    /// Whether the Snoozed or the Settled section of the short list is open. Both are closed at
    /// every start, and the shelves of the cards are others.
    pub(crate) fn low_open_in_short(&self, section: Section) -> bool {
        let window = locked(&self.tidy.window);
        window.low_open_in_short.contains(&section)
    }

    pub(crate) fn turn_low_in_short(&mut self, section: Section) {
        let mut window = locked(&self.tidy.window);
        let open = &mut window.low_open_in_short;
        if open.contains(&section) {
            open.retain(|one| *one != section);
        } else {
            open.push(section);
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

    /// Whether this one is being deleted, waits to be, or has been.
    fn goes(&self, thread: &str) -> bool {
        let gone = self.tidy.deleted.iter().any(|one| one == thread);
        let waits = self.tidy.deletion.as_ref().is_some_and(|deletion| {
            let current = deletion.current.as_ref();
            current.is_some_and(|(id, ..)| id == thread)
                || deletion.rest.iter().any(|(id, _)| id == thread)
        });
        gone || waits || self.is_deleting(thread)
    }

    /// `title` of this server, as a tally names it.
    fn part(&self, told: &Told, title: String) -> Part {
        let server = locked(told).names_servers.then(|| self.environment.clone());
        Part { server, title }
    }

    /// What a call that is about to be sent belongs to; it is counted there.
    pub(in crate::app) fn sending_batch(
        &mut self,
        row: &ThreadRow,
        action: RowAction,
    ) -> Option<Arc<Mutex<Tally>>> {
        let told = Arc::clone(self.tidy.sending.as_ref()?);
        locked(&told).sent();
        if let Some(action) = told_together(action) {
            self.tidy.open.push(Open {
                told: Arc::clone(&told),
                action,
                thread: row.id.clone(),
                title: row.title.clone(),
            });
        }
        Some(told)
    }

    /// Whether what is being sent is one of several.
    pub(in crate::app) fn sends_together(&self) -> bool {
        self.tidy.sending.is_some()
    }

    /// The new title asked for one of several has come: as asked, kept, or failed with these words.
    pub(in crate::app) fn title_ended(
        &mut self,
        told: &Arc<Mutex<Tally>>,
        thread: &str,
        how: Title,
    ) {
        let open = { self.tidy.open.iter() }
            .position(|one| Arc::ptr_eq(&one.told, told) && one.thread == thread);
        // Told already, as the screen that sent it was let go.
        let Some(sent) = open.map(|at| self.tidy.open.remove(at)) else {
            return;
        };
        let end_as = match how {
            Title::Renamed => End::Done,
            Title::Kept => End::Kept,
            Title::Failed(why) => End::Failed(self.part(told, sent.title), why),
        };
        self.ended(told, Several::RegenerateTitle, end_as);
    }

    /// Does to each of `ids` what `one` does to one thread, as part of `told`.
    fn send_together(&mut self, ids: Vec<String>, told: &Told, one: &impl Fn(&mut Self, &str)) {
        self.tidy.sending = Some(Arc::clone(told));
        self.tidy.leaving.clone_from(&ids);
        self.gather();
        for id in &ids {
            one(self, id);
        }
        self.part_together();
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
        let Some((told, together)) = batch.as_ref().zip(told_together(action)) else {
            if let Some(why) = refused {
                let why = match &title {
                    Some(title) if batch.is_some() => tidy::named(&[title], &why),
                    _ => why,
                };
                self.notify(Notice::error(action.failed()).text(why));
            }
            return failed;
        };
        let at = self.tidy.open.iter();
        let mut at = at.enumerate();
        let at = at.find(|(_, one)| Arc::ptr_eq(&one.told, told) && one.thread == thread);
        let sent = at.map(|(at, _)| at).map(|at| self.tidy.open.remove(at));
        let end_as = match refused {
            Some(why) => {
                // The title of one that has left the list since.
                let title = title.or(sent.map(|one| one.title));
                End::Failed(self.part(told, title.unwrap_or_default()), why)
            }
            None => End::Done,
        };
        self.ended(told, together, end_as);
        failed
    }

    /// One of several has ended; with the last, what failed is told.
    fn ended(&mut self, told: &Told, action: Several, end_as: End) {
        for notice in end(told, action, end_as) {
            self.notify(notice);
        }
    }

    /// This screen goes, and nothing more is heard of what it sent: ends each of several that is
    /// open and returns what there is now to tell.
    pub(in crate::app) fn tidy_let_go(&mut self, why: &str) -> Vec<Notice> {
        let mut said = Vec::new();
        for one in std::mem::take(&mut self.tidy.open) {
            let part = self.part(&one.told, one.title);
            let end_as = End::Failed(part, format!("{why} It is not known whether it was done."));
            said.extend(end(&one.told, one.action, end_as));
        }
        let Some(deletion) = self.tidy.deletion.take() else {
            return said;
        };
        if let Some((id, title, told)) = deletion.current {
            let part = self.part(&told, title);
            // While it was asked about, nothing had been sent to delete it.
            let end_as = if self.is_deleting(&id) {
                End::Unknown(part, why.to_owned())
            } else {
                End::Failed(part, why.to_owned())
            };
            said.extend(end(&told, Several::Delete, end_as));
        }
        for (id, told) in deletion.rest {
            let title = self.view.shell.thread(&id).map(|row| row.title.clone());
            let part = self.part(&told, title.unwrap_or(id));
            said.extend(end(
                &told,
                Several::Delete,
                End::Failed(part, why.to_owned()),
            ));
        }
        said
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
            let gone = self.is_deleting(&id) || self.tidy.deleted.contains(&id);
            let row = self.view.shell.thread(&id).filter(|_| !gone);
            let Some(row) = row.map(Arc::clone) else {
                self.ended(&told, Several::Delete, End::Done);
                continue;
            };
            if !self.draws(&row, narrowed) {
                let part = self.part(&told, row.title.clone());
                self.ended(&told, Several::Delete, End::Skipped(part));
                continue;
            }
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
    fn deletion_over(
        &mut self,
        thread: &str,
        how: impl FnOnce(&Self, &Told, String) -> End,
    ) -> bool {
        let Some(deletion) = &mut self.tidy.deletion else {
            return false;
        };
        let ours = deletion.current.take_if(|(id, ..)| id == thread);
        let Some((_, title, told)) = ours else {
            return false;
        };
        let end_as = how(self, &told, title);
        self.ended(&told, Several::Delete, end_as);
        self.delete_next();
        true
    }

    /// A deletion has come to its end. True when it was one of several, whose failures are told
    /// together.
    pub(in crate::app) fn deletion_ended(&mut self, thread: &str, failure: Option<&str>) -> bool {
        if failure.is_none() {
            self.tidy.deleted.push(thread.to_owned());
            let server = self.server().to_owned();
            locked(&self.tidy.window)
                .picked
                .remove(|one| *one.server == *server && one.thread == thread);
        }
        self.deletion_over(thread, |main, told, title| match failure {
            Some(why) => End::Failed(main.part(told, title), why.to_owned()),
            None => End::Done,
        })
    }

    /// [`Main::deletion_ended`] of one that may have been deleted: the connection was lost.
    pub(in crate::app) fn deletion_unknown(&mut self, thread: &str, why: &str) -> bool {
        self.deletion_over(thread, |main, told, title| {
            End::Unknown(main.part(told, title), why.to_owned())
        })
    }

    /// The dialog of a snooze time was answered for the selected threads.
    pub(in crate::app) fn snooze_several_at(&mut self, preset: Preset) {
        locked(&self.tidy.window).snoozed = Some(preset);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Server;

    #[test]
    fn a_screen_that_goes_tells_what_it_did_not_hear() {
        let mut main = Main::new(Server::Scripted(Vec::new()));
        let told = Told::default();
        for _ in 0..2 {
            locked(&told).sent();
        }
        main.tidy.deletion = Some(Deletion {
            rest: VecDeque::from([("b".to_owned(), Arc::clone(&told))]),
            current: Some(("a".to_owned(), "Lamps".to_owned(), told)),
            narrowed: false,
        });
        let said = main.tidy_let_go("The connection was replaced.");
        let said: Vec<(&str, Option<&str>)> = { said.iter() }
            .map(|notice| (notice.title.as_str(), notice.text.as_deref()))
            .collect();
        assert_eq!(
            said,
            [(
                "Failed to delete threads",
                Some("\"Lamps\", \"b\": The connection was replaced.")
            )]
        );
        assert!(main.tidy.deletion.is_none());
    }
}
