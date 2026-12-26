//! The one list of threads as it is kept, and all that it is made of.
//!
//! The list is asked for many times while the window is drawn, at every message of a server and
//! before anything moves, and with thousands of threads it is dear to put together. So it is made
//! of [`Source`] and of nothing else: the code below reads neither the app nor a screen. As long as
//! the source is the same, the list is; where servers only said more of threads that stay where
//! they are, those rows are changed in it; and only what may move a row makes it anew.
//!
//! What a new part of the list depends on belongs into [`Source`]. Whoever forgets it sees it in
//! the tests: with debug assertions the kept list is compared with a new one each time.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;

use talia_native_client::shell::across::{Placed, merged};
use talia_native_client::shell::groups::{Rules, groups};
use talia_native_client::shell::{self, Section, ShellView, ThreadRow};
use talia_native_client::thread_groups;
use talia_native_client::wire::Project;

use super::drag;
use super::one_list::Listed;
use super::thread_groups::Grouped;
use super::tidy::working_shelf;
use super::{App, Main};

/// How many lists are kept: of the servers shown last. With panes of several servers beside each
/// other the window is drawn with one after the other as the shown one. While a row is dragged,
/// also the list as it was before.
const LISTS: usize = 6;

/// What one server adds to the list.
#[derive(Clone)]
struct Server {
    id: Arc<str>,
    shell: Arc<ShellView>,
    /// The filter by machine leaves it out.
    hidden: bool,
    /// It has thread groups on.
    groups: bool,
    /// The projects the list is narrowed to.
    scope: Vec<String>,
}

/// All that the list is made of.
#[derive(Clone)]
struct Source {
    /// The shown one first.
    servers: Vec<Server>,
    /// More than one server is saved.
    several: bool,
    /// Working threads have a shelf of their own.
    shelf: bool,
    /// Which checkouts are one project.
    rules: Rules,
    /// The drop that is ahead of its servers, or the one that letting go now would make.
    drop: Option<u64>,
}

pub(super) fn same_projects(now: &Arc<ShellView>, was: &Arc<ShellView>) -> bool {
    let same = |(now, was): (&Arc<Project>, &Arc<Project>)| Arc::ptr_eq(now, was) || now == was;
    Arc::ptr_eq(now, was)
        || now.projects.len() == was.projects.len()
            && now.projects.iter().zip(&was.projects).all(same)
}

impl Source {
    fn of(app: &App, main: &Main) -> Self {
        let servers = app.every_screen(main).map(|(id, screen)| Server {
            id: Arc::from(id),
            shell: Arc::clone(&screen.view.shell),
            hidden: main.hides(id),
            groups: screen.draws_groups(),
            scope: { screen.scoped_projects().into_iter() }
                .map(|project| project.id.clone())
                .collect(),
        });
        Self {
            servers: servers.collect(),
            several: app.several_servers(),
            shelf: working_shelf(main),
            rules: main.grouping_rules(),
            drop: app.dragging.shown_drop(),
        }
    }

    fn shown(&self) -> &str {
        self.servers.first().map_or("", |server| &server.id)
    }

    fn server(&self, id: &str) -> Option<&Server> {
        self.servers.iter().find(|server| *server.id == *id)
    }

    /// Whether projects are called the same as for `was`.
    fn names_as(&self, was: &Self) -> bool {
        self.several == was.several
            && self.rules == was.rules
            && self.servers.len() == was.servers.len()
            && { self.servers.iter().zip(&was.servers) }
                .all(|(now, was)| now.id == was.id && same_projects(&now.shell, &was.shell))
    }

    /// Whether all is as for `was` but what the servers say of their threads.
    fn chosen_as(&self, was: &Self) -> bool {
        self.shelf == was.shelf && self.drop == was.drop && self.names_as(was) && {
            self.servers.iter().zip(&was.servers)
        }
        .all(|(now, was)| {
            now.hidden == was.hidden && now.groups == was.groups && now.scope == was.scope
        })
    }

    /// With one server each project keeps its own title.
    fn names(&self) -> Names {
        let mut names = Names::default();
        if !self.several {
            return names;
        }
        let lists = { self.servers.iter() }.map(|one| (&*one.id, &one.shell.projects[..]));
        for group in groups(lists, self.shown(), &self.rules) {
            for &member in &group.members {
                let title = group.title_of(member);
                if title != member.project.title {
                    let of = names.0.entry(member.server.to_owned()).or_default();
                    of.insert(member.project.id.clone(), title.to_owned());
                }
            }
        }
        names
    }

    /// Without a Working section what runs is in the list, wherever groups are on: what is in none
    /// gets its order in `without_shelf`.
    fn mixed(&self) -> bool {
        !self.shelf && { self.servers.iter() }.any(|server| !server.hidden && server.groups)
    }

    /// The rows of all servers with those of a group together, as the servers that have groups on
    /// have them: each with its group, and whether it is listed among the pinned.
    fn rows(&self, dragged: &drag::State) -> Vec<Grouped> {
        let mixed = self.mixed();
        // A server that the filter by machine leaves out has no thread in the list.
        let lists: Vec<(&str, Cow<'_, [Arc<ThreadRow>]>)> = { self.servers.iter() }
            .filter(|server| !server.hidden)
            .map(|server| {
                let rows = &server.shell.threads[..];
                let rows = if mixed || server.groups {
                    Cow::Owned(rows.iter().map(|row| placed(server, mixed, row)).collect())
                } else {
                    Cow::Borrowed(rows)
                };
                (&*server.id, rows)
            })
            .collect();
        let narrowed = self.servers.iter().any(|server| !server.scope.is_empty());
        let shown = |id: &str, row: &ThreadRow| {
            self.server(id).is_some_and(|server| {
                if server.scope.is_empty() {
                    !narrowed
                } else {
                    server.scope.contains(&row.project_id)
                }
            })
        };
        let lists = lists.iter().map(|(server, rows)| (*server, &rows[..]));
        let merged = merged(lists, shown);
        let mut listed: Vec<(Arc<str>, Arc<ThreadRow>)> = { merged.iter() }
            .map(|it| (Arc::from(it.server), Arc::clone(it.row)))
            .collect();
        dragged.arrange(&mut listed, self.shelf);
        let all: Vec<Placed<'_>> = { listed.iter() }
            .map(|(server, row)| Placed { server, row })
            .collect();
        let (arranged, pinned) = thread_groups::arrange(all, |it| in_group(self, it), !mixed);
        { arranged.iter().enumerate() }
            .map(|(at, it)| {
                let server = Arc::from(it.server);
                let group = in_group(self, it).map(Arc::from);
                (server, Arc::clone(it.row), group, at < pinned)
            })
            .collect()
    }
}

/// The row as the list has it.
fn placed(server: &Server, mixed: bool, row: &Arc<ThreadRow>) -> Arc<ThreadRow> {
    if mixed {
        shell::unshelved(row)
    } else if server.groups {
        thread_groups::in_place(row)
    } else {
        Arc::clone(row)
    }
}

/// The group a thread stands in, where its server has groups on.
fn in_group<'a>(of: &Source, it: &Placed<'a>) -> Option<&'a str> {
    let member = it.row.group.as_deref()?;
    let on = of.server(it.server).is_some_and(|server| server.groups);
    on.then_some(member.group.id.as_str())
}

/// What rows call their projects where that is not the project's own title, by server and project.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct Names(HashMap<String, HashMap<String, String>>);

impl Names {
    /// What a row calls this project, where that is not its own title.
    pub(crate) fn title(&self, server: &str, project: &str) -> Option<&str> {
        let name = self.0.get(server)?.get(project)?;
        Some(name)
    }

    /// The row as the list of all servers draws it.
    pub(crate) fn named(&self, server: &str, row: &Arc<ThreadRow>) -> Arc<ThreadRow> {
        match self.title(server, &row.project_id) {
            Some(name) => {
                let mut row = ThreadRow::clone(row);
                name.clone_into(&mut row.project);
                Arc::new(row)
            }
            None => Arc::clone(row),
        }
    }
}

/// A row, and the same under its project's shared name.
type Made = (Arc<ThreadRow>, Arc<ThreadRow>);

struct Entry {
    source: Source,
    names: Arc<Names>,
    /// None where only the names were asked for.
    list: Option<Arc<[Listed]>>,
}

#[derive(Default)]
pub(crate) struct Kept {
    /// One for each server that was the shown one, the latest first.
    entries: RefCell<Vec<Entry>>,
    /// Rows under their project's shared name, each with the row it was made of, by where that one
    /// is. It is held here, so no other row can be there.
    named: RefCell<HashMap<*const ThreadRow, Made>>,
    /// How often a list was put together, for tests.
    made: Cell<usize>,
}

impl Kept {
    /// What is kept for this source's shown server, taken out.
    fn take(&self, source: &Source) -> Option<Entry> {
        let mut entries = self.entries.borrow_mut();
        let of = |one: &Entry| one.source.shown() == source.shown();
        let same = { entries.iter() }.position(|one| of(one) && one.source.drop == source.drop);
        // Another drop takes the place of the one before; the list without any stays.
        let other = || { entries.iter() }.position(|one| of(one) && one.source.drop.is_some());
        if let Some(at) = same.or_else(other) {
            return Some(entries.remove(at));
        }
        let kept = entries.iter().find(|one| of(one))?;
        Some(Entry {
            source: kept.source.clone(),
            names: Arc::clone(&kept.names),
            list: None,
        })
    }

    fn put(&self, entry: Entry) {
        let mut entries = self.entries.borrow_mut();
        entries.insert(0, entry);
        entries.truncate(LISTS);
    }

    fn names(&self, source: Source) -> Arc<Names> {
        let kept = |entries: &[Entry]| {
            let one = entries.iter().find(|one| source.names_as(&one.source))?;
            Some(Arc::clone(&one.names))
        };
        if let Some(names) = kept(&self.entries.borrow()) {
            return names;
        }
        let names = Arc::new(source.names());
        self.take(&source);
        self.put(Entry {
            source,
            names: Arc::clone(&names),
            list: None,
        });
        names
    }

    fn list(&self, source: Source, dragged: &drag::State) -> Arc<[Listed]> {
        let before = self.take(&source);
        let (names, list) = match before {
            Some(before) if source.names_as(&before.source) => {
                let names = before.names;
                let list = { before.list }
                    .and_then(|list| self.follow(&source, &before.source, list, &names));
                (names, list)
            }
            _ => (Arc::new(source.names()), None),
        };
        let list = list.unwrap_or_else(|| {
            self.made.set(self.made.get() + 1);
            self.listed(&names, source.shown(), source.rows(dragged))
                .into()
        });
        // Every test that draws the window looks whether it may be kept.
        debug_assert_eq!(*names, source.names());
        debug_assert_eq!(
            *list,
            *self.listed(&names, source.shown(), source.rows(dragged))
        );
        self.put(Entry {
            source,
            names,
            list: Some(Arc::clone(&list)),
        });
        list
    }

    /// `list`, which was made of `was`, as `now` makes it, where every row stays in its place.
    fn follow(
        &self,
        now: &Source,
        was: &Source,
        mut list: Arc<[Listed]>,
        names: &Names,
    ) -> Option<Arc<[Listed]>> {
        // A drop that is held puts rows by more than what places them otherwise.
        let same = { now.servers.iter().zip(&was.servers) }
            .all(|(now, was)| Arc::ptr_eq(&now.shell, &was.shell));
        if !now.chosen_as(was) || now.drop.is_some() && !same {
            return None;
        }
        // Another row of a server that is left out is no other list.
        let servers = { now.servers.iter().zip(&was.servers) }
            .filter(|(now, was)| !now.hidden && !Arc::ptr_eq(&now.shell, &was.shell));
        let mixed = now.mixed();
        let mut others: HashMap<(&str, &str), (&Server, &Arc<ThreadRow>)> = HashMap::new();
        for (server, was) in servers {
            // Those that no list has come, go and change places all the time: subagents.
            fn in_lists(shell: &ShellView) -> impl Iterator<Item = &Arc<ThreadRow>> {
                { shell.threads.iter() }.filter(|row| row.section != Section::Unlisted)
            }
            let mut before = in_lists(&was.shell);
            for row in in_lists(&server.shell) {
                let was = before.next()?;
                if Arc::ptr_eq(row, was) {
                    continue;
                }
                if !row.placed_as(was) {
                    return None;
                }
                others.insert((&server.id, &row.id), (server, row));
            }
            if before.next().is_some() {
                return None;
            }
        }
        if others.is_empty() {
            return Some(list);
        }
        self.tidy(list.len());
        for it in Arc::make_mut(&mut list) {
            if let Some((server, row)) = others.get(&(&*it.server, it.row.id.as_str())) {
                it.row = self.named(names, &server.id, placed(server, mixed, row));
            }
        }
        Some(list)
    }

    /// The rows as the sidebar draws them, whatever their order.
    pub(super) fn listed(&self, names: &Names, shown: &str, rows: Vec<Grouped>) -> Vec<Listed> {
        let mut ids: HashMap<&str, usize> = HashMap::new();
        for (_, row, ..) in &rows {
            *ids.entry(&row.id).or_default() += 1;
        }
        let ids: Vec<bool> = { rows.iter() }
            .map(|(_, row, ..)| ids[row.id.as_str()] > 1)
            .collect();
        self.tidy(rows.len());
        { rows.into_iter().zip(ids) }
            .map(|((server, row, group, pinned), twice)| Listed {
                group,
                pinned,
                there: *server != *shown,
                key: if twice {
                    format!("{server}:{}", row.id)
                } else {
                    row.id.clone()
                },
                row: self.named(names, &server, row),
                server,
            })
            .collect()
    }

    /// [`Names::named`], without making the row again that was made for the last list.
    fn named(&self, names: &Names, server: &str, row: Arc<ThreadRow>) -> Arc<ThreadRow> {
        let Some(name) = names.title(server, &row.project_id) else {
            return row;
        };
        let mut kept = self.named.borrow_mut();
        if let Some((_, made)) = kept.get(&Arc::as_ptr(&row))
            && made.project == name
        {
            return Arc::clone(made);
        }
        let made = names.named(server, &row);
        kept.insert(Arc::as_ptr(&row), (row, Arc::clone(&made)));
        made
    }

    /// Forgets the rows that nobody else has any more, once they are as many as those listed.
    fn tidy(&self, listed: usize) {
        let mut kept = self.named.borrow_mut();
        if kept.len() > 2 * listed + 64 {
            kept.retain(|_, (row, _)| Arc::strong_count(row) > 1);
        }
    }
}

impl App {
    /// The list, with `main` the shown server's screen.
    pub(crate) fn one_list(&self, main: &Main) -> Arc<[Listed]> {
        self.kept_list.list(Source::of(self, main), &self.dragging)
    }

    /// The same without what is dragged now: as it is until that is let go.
    pub(crate) fn list_at_rest(&self, main: &Main) -> Arc<[Listed]> {
        if !self.dragging.is_ahead() {
            return self.one_list(main);
        }
        let source = Source {
            drop: None,
            ..Source::of(self, main)
        };
        self.kept_list.list(source, &drag::State::default())
    }

    /// What rows call the projects of every server.
    pub(crate) fn project_names(&self, main: &Main) -> Arc<Names> {
        self.kept_list.names(Source::of(self, main))
    }

    /// The rows of another list than [`App::one_list`] as they are drawn, whatever their order.
    pub(crate) fn as_listed(&self, main: &Main, rows: Vec<Grouped>) -> Vec<Listed> {
        let names = self.project_names(main);
        self.kept_list.listed(&names, self.shown_server(), rows)
    }

    /// How often the list of threads was put together so far, which a message of a thread that
    /// stays where it is must not cost.
    #[must_use]
    pub fn lists_made(&self) -> usize {
        self.kept_list.made.get()
    }
}

#[cfg(test)]
mod tests {
    use talia_native_client::shell::ThreadState;

    use super::*;

    fn row(id: &str) -> Arc<ThreadRow> {
        let mut row = ThreadRow::sample(id, id, "own title", ThreadState::Completed, 0);
        "p".clone_into(&mut row.project_id);
        Arc::new(row)
    }

    fn names(title: &str) -> Names {
        let projects = HashMap::from([("p".to_owned(), title.to_owned())]);
        Names(HashMap::from([("one".to_owned(), projects)]))
    }

    /// With two servers every row under a shared name was copied for each picture.
    #[test]
    fn a_row_under_a_shared_name_is_made_once() {
        let kept = Kept::default();
        let (first, second) = (row("first"), row("second"));
        let made = kept.named(&names("Shared"), "one", Arc::clone(&first));
        assert_eq!((&*made.project, &*first.project), ("Shared", "own title"));
        let again = kept.named(&names("Shared"), "one", Arc::clone(&first));
        assert!(Arc::ptr_eq(&made, &again));
        let renamed = kept.named(&names("Other"), "one", Arc::clone(&first));
        assert_eq!(renamed.project, "Other");
        let other = kept.named(&names("Other"), "one", Arc::clone(&second));
        assert_eq!((&*other.id, &*other.project), ("second", "Other"));
        // Without another name it is the row itself.
        let own = kept.named(&Names::default(), "one", Arc::clone(&first));
        assert!(Arc::ptr_eq(&own, &first));
    }

    fn source(rows: Vec<Arc<ThreadRow>>) -> Source {
        let shell = ShellView {
            threads: rows,
            ..ShellView::default()
        };
        Source {
            servers: vec![Server {
                id: Arc::from("one"),
                shell: Arc::new(shell),
                hidden: false,
                groups: false,
                scope: Vec::new(),
            }],
            several: true,
            shelf: true,
            rules: Rules::default(),
            drop: None,
        }
    }

    /// `row` with another title, `there` its section.
    fn said(row: &Arc<ThreadRow>, title: &str, there: Section) -> Arc<ThreadRow> {
        let mut row = ThreadRow::clone(row);
        title.clone_into(&mut row.title);
        row.section = there;
        Arc::new(row)
    }

    #[test]
    fn a_row_that_changes_for_long_leaves_nothing_behind() {
        let (kept, names) = (Kept::default(), names("Shared"));
        let mut was = source(vec![row("first"), row("second")]);
        let mut list: Arc<[Listed]> =
            { kept.listed(&names, "one", was.rows(&drag::State::default())) }.into();
        for step in 0..500 {
            let first = said(&row("first"), &step.to_string(), row("first").section);
            let now = source(vec![first, Arc::clone(&was.servers[0].shell.threads[1])]);
            list = kept.follow(&now, &was, list, &names).unwrap();
            was = now;
        }
        assert_eq!(
            (&*list[0].row.title, &*list[0].row.project),
            ("499", "Shared")
        );
        assert!(kept.named.borrow().len() < 100);
    }

    #[test]
    fn a_subagent_that_comes_or_goes_leaves_the_list_as_it_is() {
        let (kept, names) = (Kept::default(), Names::default());
        let first = row("first");
        let agent = |id: &str| said(&row(id), "looks around", Section::Unlisted);
        let was = source(vec![Arc::clone(&first), agent("a"), agent("b")]);
        let list: Arc<[Listed]> =
            { kept.listed(&names, "one", was.rows(&drag::State::default())) }.into();
        let now = source(vec![Arc::clone(&first), agent("b"), agent("c"), agent("a")]);
        let same = kept.follow(&now, &was, Arc::clone(&list), &names).unwrap();
        assert!(Arc::ptr_eq(&list, &same));
        // One that is listed from now on is another list.
        let now = source(vec![first, row("a")]);
        assert!(kept.follow(&now, &was, list, &names).is_none());
    }

    #[test]
    fn rows_that_nobody_has_any_more_are_forgotten() {
        let kept = Kept::default();
        let stays = row("stays");
        kept.named(&names("Shared"), "one", Arc::clone(&stays));
        for at in 0..70 {
            kept.named(&names("Shared"), "one", row(&at.to_string()));
        }
        kept.tidy(1);
        assert_eq!(kept.named.borrow().len(), 1);
    }
}
