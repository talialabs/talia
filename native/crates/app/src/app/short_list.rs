//! The short thread list: which lines it has, from the top, out of the rules in
//! `talia_native_client::shell::inbox`. `crate::short_list` draws them.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::sync::Arc;

use talia_native_client::glance::Link;
use talia_native_client::shell::across::{Placed, merged};
use talia_native_client::shell::inbox::{self, Gathered, How, Kind, List, Section};
use talia_native_client::shell::remote::{self, Server};
use talia_native_client::shell::{Section as Shelf, ThreadRow};
use talia_native_client::short_list::{CHOICE, Kept, SHORT};
use talia_native_client::thread_groups::{self, Part};
use talia_native_client::tidy::Pick;
use talia_native_client::time::Millis;

use super::one_list::Listed;
use super::short_drag::{Lifted, Moving};
use super::thread_groups::Head;
use super::threads::drafts::DraftRow;
use super::{App, Main, folders, tidy};
use crate::app::notices::Notice;

#[derive(Default)]
pub struct State {
    /// Read from this device when first needed.
    kept: OnceCell<Kept>,
    pub(super) moving: Option<Moving>,
    /// The last input that counted as use of the app.
    input: Option<std::time::Instant>,
}

/// Whether the sidebar shows the short list.
pub(crate) fn on(main: &Main) -> bool {
    main.device().value(CHOICE) == SHORT
}

/// A line of the list.
#[derive(Clone)]
pub(crate) enum Line {
    /// A section's heading, with how many threads it has.
    Section {
        kind: Kind,
        count: usize,
        open: bool,
        /// The open thread is all it has, so that there is nothing to close.
        fixed: bool,
    },
    /// A group's heading; `alone`: it is a section of its own.
    Group {
        head: Arc<Head>,
        alone: bool,
    },
    Thread {
        at: usize,
        kind: Kind,
        /// Set in under the heading of its group.
        inset: bool,
    },
    Draft(usize),
    /// The room between a pinned group and the groups that are not.
    Room,
    /// "Show more" of the settled ones, and how many there are.
    More(usize),
    /// Where an empty section takes the row that is dragged, and whether it goes there.
    Slot(Kind, bool),
}

/// The list as it is now.
pub(crate) struct Short {
    pub threads: Arc<[Listed]>,
    pub drafts: Vec<(Arc<str>, DraftRow)>,
    /// From the top; those from `low` on stand at the lower edge while there is room.
    pub lines: Arc<[Line]>,
    pub low: usize,
    /// What is dragged ([`App::short_drawn`]).
    pub lifted: Option<Lifted>,
}

impl Short {
    /// The threads that have a row, from the top.
    pub(crate) fn drawn(&self) -> impl Iterator<Item = &Listed> {
        self.lines.iter().filter_map(|line| match line {
            Line::Thread { at, .. } => self.threads.get(*at),
            _ => None,
        })
    }

    /// The first row that is whole below this height and `stays`.
    pub(crate) fn row_below(&self, top: f32, stays: impl Fn(&Listed) -> bool) -> Option<String> {
        let mut y = 0.0;
        let shown = self.lines[..self.low].iter().find_map(|line| {
            let whole = y >= top;
            y += crate::short_list::height(self, line);
            let Line::Thread { at, .. } = line else {
                return None;
            };
            self.threads.get(*at).filter(|it| whole && stays(it))
        });
        shown.map(|it| it.row.id.clone())
    }

    /// The pinned groups, as they are listed.
    pub(crate) fn pinned_groups(&self) -> Vec<String> {
        let of = self.lines.iter().filter_map(|line| match line {
            Line::Group { head, .. } if head.part == Part::Pinned => Some(head.group.id.clone()),
            _ => None,
        });
        of.collect()
    }

    /// Every line with a room of its own, by what stays the same while it moves: a heading that
    /// comes moves the rows below it as a row does.
    pub(crate) fn places(&self) -> Vec<Pick> {
        let of = |line: &Line| {
            let (server, thread) = match line {
                Line::Thread { at, .. } => {
                    let it = self.threads.get(*at)?;
                    (Arc::clone(&it.server), it.row.id.clone())
                }
                Line::Draft(at) => {
                    let (server, draft) = self.drafts.get(*at)?;
                    (Arc::clone(server), draft.id.clone())
                }
                Line::Section { kind, .. } => ("".into(), format!("section {kind:?}")),
                Line::Group { head, .. } => (
                    "".into(),
                    format!("group {:?} {}", head.part, head.group.id),
                ),
                Line::Room | Line::More(_) | Line::Slot(..) => return None,
            };
            Some(Pick { server, thread })
        };
        self.lines.iter().filter_map(of).collect()
    }

    pub(crate) fn picks(&self) -> Vec<Pick> {
        self.drawn()
            .map(|it| Pick {
                server: Arc::clone(&it.server),
                thread: it.row.id.clone(),
            })
            .collect()
    }

    /// Where the keys stop: the key of each row, its server and its thread, drafts among them.
    pub(crate) fn stops(&self) -> Vec<(String, Arc<str>, String)> {
        let stops = self.lines.iter().filter_map(|line| match line {
            Line::Thread { at, .. } => {
                let it = self.threads.get(*at)?;
                Some((it.key.clone(), Arc::clone(&it.server), it.row.id.clone()))
            }
            Line::Draft(at) => {
                let (server, draft) = self.drafts.get(*at)?;
                Some((draft.id.clone(), Arc::clone(server), draft.id.clone()))
            }
            _ => None,
        });
        stops.collect()
    }
}

impl App {
    pub(crate) fn short_kept(&self) -> &Kept {
        self.short.kept.get_or_init(|| self.store.short_list())
    }

    /// Changes what this device keeps of the short list.
    pub(crate) fn keep_short(&mut self, change: impl FnOnce(&mut Kept)) {
        let mut kept = self.short_kept().clone();
        change(&mut kept);
        let written = self.store.keep_short_list(&kept);
        self.short.kept = OnceCell::from(kept);
        if let Err(error) = written
            && let Some(main) = self.main_mut()
        {
            let notice = Notice::error("The thread list was not saved as it is");
            main.notify(notice.text(error.to_string()));
        }
    }

    /// The app is used: what came unread before a pause of six hours asks no longer to be seen
    /// (`unreadExpiry.ts`). Whether that changes the list.
    pub(super) fn note_use(&mut self, visible: bool, now: Millis) -> bool {
        let input = rune::last_input();
        let known = self.short.kept.get().is_some_and(Kept::is_used);
        if !visible || known && input == self.short.input {
            return false;
        }
        self.short.input = input;
        let mut kept = self.short_kept().clone();
        if !kept.used(now) {
            return false;
        }
        let changed = kept.unread_before() != self.short_kept().unread_before();
        self.keep_short(|old| *old = kept);
        if changed && let Some(main) = self.main() {
            // No press of the user's moves these rows: the guard takes it for a server's news.
            main.list_news();
        }
        changed
    }

    /// Keeps which groups count as pinned at first, once every server has sent its list.
    pub(super) fn keep_first_pinned_groups(&mut self) {
        if self.short_kept().pinned_groups.is_some() {
            return;
        }
        let Some(main) = self.main() else { return };
        let known = self.every_screen(main).all(|(_, one)| {
            let shell = &one.view.shell;
            shell.loaded && !shell.copied
        });
        if !known {
            return;
        }
        let first = self.short_list(main).pinned_groups();
        self.keep_short(|kept| kept.pinned_groups = Some(first));
    }

    /// Whether a group is pinned by its own place in the short list, kept on this device: not where
    /// the list is of project folders, there its threads are pinned.
    pub(crate) fn pins_group_in_short(&self) -> bool {
        self.main()
            .is_some_and(|main| on(main) && !folders::on(main))
    }

    /// "Pin group": above the pinned groups that are there.
    pub(crate) fn pin_group_in_short(&mut self, group: &str) {
        let Some(main) = self.main() else { return };
        let mut next = self.short_pinned_groups(&self.short_list(main));
        next.retain(|id| id != group);
        next.insert(0, group.to_owned());
        self.keep_short(|kept| kept.pinned_groups = Some(next));
    }

    /// "Unpin group", once it is confirmed where the user wants to be asked.
    pub(crate) fn unpin_group_in_short(&mut self, group: &str) {
        let Some(main) = self.main() else { return };
        let mut next = self.short_pinned_groups(&self.short_list(main));
        next.retain(|id| id != group);
        self.keep_short(|kept| kept.pinned_groups = Some(next));
    }

    /// Opens a section that is closed, and closes one that is open.
    pub(crate) fn toggle_section(&mut self, kind: Kind) {
        let Some(main) = self.main_mut() else {
            return;
        };
        match kind {
            Kind::Snoozed => main.turn_low_in_short(Shelf::Snoozed),
            Kind::Settled => main.turn_low_in_short(Shelf::Settled),
            _ => self.keep_short(|kept| kept.set_closed(kind, !kept.is_closed(kind))),
        }
    }

    /// The machine a row names: none for one of this computer, and none where there is only one
    /// server.
    pub(crate) fn machine_named<'a>(&'a self, server: &str) -> Option<&'a str> {
        if !self.several_servers() || self.here.environment_id() == Some(server) {
            return None;
        }
        let name = &*self.server_screen(server)?.environment;
        (!name.is_empty()).then_some(name)
    }

    /// The short list, with `main` the shown server's screen.
    pub(crate) fn short_list(&self, main: &Main) -> Short {
        let lists: Vec<(&str, &Main)> = { self.every_screen(main) }
            .filter(|(server, _)| !main.hides(server))
            .collect();
        let grouping = |server: &str| {
            let found = lists.iter().find(|(id, _)| *id == server);
            found.is_some_and(|(_, one)| thread_groups::enabled(one.server_config().value()))
        };
        let servers: Vec<Server<'_>> = { lists.iter() }
            .map(|(id, one)| Server {
                id,
                view: &one.view.shell,
                connected: Link::of(&one.view.connection).is_none(),
            })
            .collect();
        // What a thread gave another server to do, its row tells of too.
        let changed = remote::rows(&servers);
        let pending = self.pending_drop();
        let rows: Vec<(&str, Cow<'_, [Arc<ThreadRow>]>)> = { lists.iter() }
            .map(|(id, one)| {
                let rows = &one.view.shell.threads[..];
                let mine = changed.keys().any(|(server, _)| server == id);
                let rows = if mine || pending.is_some() {
                    let new = |row: &Arc<ThreadRow>| {
                        let new = changed.get(&((*id).to_owned(), row.id.clone()));
                        let row = new.unwrap_or(row);
                        // As the last drop leaves it, until its server says so.
                        let dropped = pending.and_then(|it| it.of_row(id, row));
                        dropped.unwrap_or_else(|| Arc::clone(row))
                    };
                    Cow::Owned(rows.iter().map(new).collect())
                } else {
                    Cow::Borrowed(rows)
                };
                (*id, rows)
            })
            .collect();
        let rows = rows.iter().map(|(id, rows)| (*id, &rows[..]));
        let visible = merged(rows, self.in_scope_of(main));
        fn group<'a>(it: &Placed<'a>, grouping: impl Fn(&str) -> bool) -> Option<&'a str> {
            let member = it.row.group.as_deref()?;
            grouping(it.server).then_some(member.group.id.as_str())
        }
        let group_of = |it: &Placed<'_>| group(it, grouping).map(Arc::<str>::from);
        let kept = self.short_kept();
        let first;
        let pinned_groups = if let Some(groups) = &kept.pinned_groups {
            groups
        } else {
            first = inbox::first_pinned_groups(&visible, |it| group(it, grouping));
            &first
        };
        let drafts = self.every_draft(main);
        let how = How {
            list: if folders::on(main) {
                List::Folders
            } else {
                List::Sections {
                    working: tidy::working_shelf(main),
                }
            },
            pinned_groups,
            before: kept.unread_before(),
            drafts: !drafts.is_empty(),
            older_settled: false,
            now: self.now,
        };
        let sections = inbox::sections(&visible, |it| group(it, grouping), &how);
        let mut found = Lines {
            app: self,
            main,
            icons: self.group_icons(main),
            rows: Vec::new(),
            lines: Vec::new(),
            low: None,
        };
        for section in sections {
            found.section(section, &drafts, &group_of);
        }
        let low = found.low.unwrap_or(found.lines.len());
        Short {
            threads: self.as_listed(main, found.rows).into(),
            drafts,
            lines: found.lines.into(),
            low,
            lifted: None,
        }
    }
}

type Row = (Arc<str>, Arc<ThreadRow>, Option<Arc<str>>, bool);

/// The lines as they are found.
struct Lines<'a> {
    app: &'a App,
    main: &'a Main,
    icons: std::collections::HashMap<String, serde_json::Value>,
    rows: Vec<Row>,
    lines: Vec<Line>,
    low: Option<usize>,
}

impl Lines<'_> {
    fn is_open(&self, it: &Placed<'_>) -> bool {
        it.server == self.app.shown_server() && self.main.thread_id() == Some(it.row.id.as_str())
    }

    fn row(&mut self, it: &Placed<'_>, kind: Kind, group: Option<Arc<str>>, inset: bool) {
        let pinned = kind == Kind::Pinned;
        self.lines.push(Line::Thread {
            at: self.rows.len(),
            kind,
            inset,
        });
        self.rows
            .push((Arc::from(it.server), Arc::clone(it.row), group, pinned));
    }

    /// A group's heading and its rows. Closed it still shows the open thread; one that has no
    /// other stays open.
    fn group(&mut self, kind: Kind, one: &Gathered<'_>) {
        let part = match kind {
            Kind::Pinned => Part::Pinned,
            Kind::Snoozed => Part::Snoozed,
            Kind::Settled => Part::Settled,
            _ => Part::Active,
        };
        let id: Arc<str> = Arc::from(one.group.id.as_str());
        let lone = matches!(&one.rows[..], [only] if self.is_open(only));
        let closed = !lone && thread_groups::closed(part, &id, self.app.toggled_groups());
        let mut group = one.group.clone();
        if let Some(icon) = self.icons.get(&group.id) {
            group.icon = Some(icon.clone());
        }
        let heading = self.lines.len();
        let mut rows = Vec::new();
        self.lines.push(Line::Room);
        for it in &one.rows {
            rows.push(self.rows.len());
            self.row(it, kind, Some(Arc::clone(&id)), kind != Kind::Group);
            if closed && !self.is_open(it) {
                self.lines.pop();
            }
        }
        let head = Arc::new(Head {
            part,
            group,
            closed,
            open_here: one.rows.iter().any(|it| self.is_open(it)),
            rows,
        });
        self.lines[heading] = Line::Group {
            head,
            alone: kind == Kind::Group,
        };
    }

    fn section(
        &mut self,
        section: Section<'_>,
        drafts: &[(Arc<str>, DraftRow)],
        group_of: &impl Fn(&Placed<'_>) -> Option<Arc<str>>,
    ) {
        let Section { kind, groups, rows } = section;
        if kind == Kind::Group {
            let after_pinned = self
                .lines
                .iter()
                .any(|line| matches!(line, Line::Group { head, .. } if head.part == Part::Pinned));
            let first =
                !{ self.lines.iter() }.any(|line| matches!(line, Line::Group { alone: true, .. }));
            if after_pinned && first {
                self.lines.push(Line::Room);
            }
            for one in &groups {
                self.group(kind, one);
            }
            return;
        }
        let low = matches!(kind, Kind::Snoozed | Kind::Settled);
        if low && self.low.is_none() {
            self.low = Some(self.lines.len());
        }
        let count = match kind {
            Kind::Drafts => drafts.len(),
            _ => groups.len() + rows.len(),
        };
        let fixed = groups.is_empty()
            && match kind {
                Kind::Drafts => false,
                _ => matches!(&rows[..], [only] if self.is_open(only)),
            };
        let open = fixed
            || match kind {
                Kind::Snoozed => self.main.low_open_in_short(Shelf::Snoozed),
                Kind::Settled => self.main.low_open_in_short(Shelf::Settled),
                _ => !self.app.short_kept().is_closed(kind),
            };
        if kind != Kind::Folders {
            self.lines.push(Line::Section {
                kind,
                count,
                open,
                fixed,
            });
        }
        if kind == Kind::Drafts {
            let shown = drafts.iter().enumerate();
            let shown = shown.filter(|(_, (_, draft))| open || draft.open);
            self.lines.extend(shown.map(|(at, _)| Line::Draft(at)));
            return;
        }
        let mut hidden = 0;
        for one in &groups {
            if open {
                self.group(kind, one);
            } else {
                for it in &one.rows {
                    if self.is_open(it) {
                        self.row(it, kind, None, false);
                    }
                }
            }
        }
        let rows = if kind == Kind::Settled {
            let page = self.main.settled_page(&rows, |it| self.is_open(it));
            hidden = rows.len() - page.len();
            page
        } else {
            rows
        };
        if !open {
            let shown: Vec<_> = rows.iter().filter(|it| self.is_open(it)).collect();
            for it in shown {
                self.row(it, kind, None, false);
            }
            return;
        }
        // The rows of a group stand together, where its first one is.
        let mut done: Vec<Arc<str>> = Vec::new();
        for it in &rows {
            let member = { it.row.group.as_deref() }.filter(|_| low);
            let (Some(id), Some(member)) = (group_of(it).filter(|_| low), member) else {
                self.row(it, kind, None, false);
                continue;
            };
            if done.contains(&id) {
                continue;
            }
            let of = |one: &&Placed<'_>| group_of(one).as_deref() == Some(&*id);
            let one = Gathered {
                group: &member.group,
                rows: rows.iter().filter(of).copied().collect(),
            };
            self.group(kind, &one);
            done.push(id);
        }
        if hidden > 0 {
            self.lines.push(Line::More(hidden));
        }
    }
}

/// Whether a row of this shelf has one line.
pub(crate) fn is_slim(kind: Kind) -> bool {
    matches!(kind, Kind::Snoozed | Kind::Settled)
}
