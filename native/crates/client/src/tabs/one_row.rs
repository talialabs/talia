//! From the tabs of each server, as they were kept until December 2026, to one row of all of them.

use super::kept::{CLOSED, server_of};
use super::*;

/// The key of a thread that its server alone knew by its id.
fn scoped(server: &str, thread: &str) -> String {
    let thread = thread.to_owned();
    let environment = server.to_owned();
    ThreadRef {
        environment,
        thread,
    }
    .key()
}

impl PutAway {
    fn rekeyed(self, key: impl Fn(String) -> String) -> Self {
        Self {
            hidden: { self.hidden.into_iter() }
                .map(|(thread, all)| (key(thread), all))
                .collect(),
            fronts: { self.fronts.into_iter() }
                .map(|(thread, all)| (key(thread), all))
                .collect(),
            folded: self.folded.into_iter().map(&key).collect(),
            behind: self.behind.into_iter().map(&key).collect(),
            in_panel: { self.in_panel.into_iter() }
                .map(|(thread, all)| (key(thread), all))
                .collect(),
            panel_shares: { self.panel_shares.into_iter() }
                .map(|(thread, share)| (key(thread), share))
                .collect(),
            previews: { self.previews.into_iter() }
                .map(|(thread, surface)| (key(thread), surface))
                .collect(),
            ..self
        }
    }

    /// Written when it was one server's, whose threads went by their ids alone.
    fn of_server(self, server: &str) -> Self {
        self.rekeyed(|thread| scoped(server, &thread))
    }

    fn join(&mut self, other: Self) {
        self.hidden.extend(other.hidden);
        self.fronts.extend(other.fronts);
        self.folded.extend(other.folded);
        self.behind.extend(other.behind);
        self.in_panel.extend(other.in_panel);
        self.share = self.share.or(other.share);
        self.panel_share = self.panel_share.or(other.panel_share);
        self.panel_shares.extend(other.panel_shares);
        self.previews.extend(other.previews);
        for (surface, known) in other.names {
            self.names.entry(surface).or_insert(known);
        }
    }

    /// Those threads of which this is true, by their [`ThreadRef::key`], stay.
    pub fn retain(&mut self, stays: impl Fn(&str) -> bool) {
        self.hidden.retain(|thread, _| stays(thread));
        self.fronts.retain(|thread, _| stays(thread));
        self.folded.retain(|thread| stays(thread));
        self.behind.retain(|thread| stays(thread));
        self.in_panel.retain(|thread, _| stays(thread));
        self.panel_shares.retain(|thread, _| stays(thread));
        self.previews.retain(|thread, _| stays(thread));
    }
}

/// Where what comes from another server goes ([`Opened::take_in`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Joins {
    /// Its panes stand left of those that are there.
    Left,
    Right,
    /// Its tabs come after those of the pane with the keyboard, and none of them to the front.
    Behind,
}

impl Opened {
    /// The first of the servers is the one that was shown: its panes stay as they are, and those
    /// of the servers beside it (`window`, from the left) beside them.
    pub(super) fn in_one_row(
        servers: Vec<(String, Self)>,
        window: &[String],
        ids: Ids,
    ) -> Option<Self> {
        let place = |server: &str| window.iter().position(|one| one == server);
        let home = place(&servers.first()?.0);
        let mut servers: Vec<_> = { servers.into_iter() }
            .map(|(server, mut opened)| {
                opened.beside = opened.beside.of_server(&server);
                (server, opened)
            })
            .collect();
        let mut row = Self::default();
        let (current, opened) = servers.remove(0);
        row.take_in(&current, opened, Joins::Behind, ids);
        // The nearest first, so that each stands outside the ones before.
        servers.sort_by_key(|(server, _)| match (place(server), home) {
            (Some(at), Some(home)) => at.abs_diff(home),
            _ => usize::MAX,
        });
        for (server, opened) in servers {
            let joins = match (place(&server), home) {
                (Some(at), Some(home)) if at < home => Joins::Left,
                (Some(_), Some(_)) => Joins::Right,
                _ => Joins::Behind,
            };
            row.take_in(&server, opened, joins, ids);
        }
        row.layout.is_some().then_some(row)
    }

    /// What was open of a server by itself comes into the row.
    pub fn take_in(&mut self, server: &str, other: Self, joins: Joins, ids: Ids) {
        let Some(mut layout) = other.layout else {
            return;
        };
        if let Some(all) = &self.layout {
            layout.differ_from(all, ids);
        }
        for tab in layout.tabs() {
            if tab.content.environment().is_none() {
                self.owners.insert(tab.id.clone(), server.to_owned());
            }
        }
        self.beside.join(other.beside);
        self.closed.0.extend(other.closed.0);
        self.closed.0.truncate(CLOSED);
        match (&mut self.layout, joins) {
            (none @ None, _) => *none = Some(layout),
            (Some(all), Joins::Left) => all.join_beside(layout, 0),
            (Some(all), Joins::Right) => all.join_beside(layout, usize::MAX),
            (Some(all), Joins::Behind) => all.join_behind(&layout),
        }
        if let Some(all) = &mut self.layout {
            all.normalize(ids);
            self.owners.retain(|tab, _| all.find_tab(tab).is_some());
        }
    }

    /// Nothing of a server that is gone stays.
    pub fn forget(&mut self, gone: impl Fn(&str) -> bool, ids: Ids) {
        let of = |content: &Content| content.environment().is_some_and(&gone);
        if let Some(layout) = &mut self.layout {
            let owners = &self.owners;
            layout.close_where(|tab| server_of(owners, tab).is_some_and(&gone), ids);
            self.owners.retain(|tab, _| layout.find_tab(tab).is_some());
        }
        self.closed.0.retain(|one| !of(&one.content));
        self.beside.retain(|thread| {
            let server = thread.split_once(':').map_or("", |(server, _)| server);
            !gone(server)
        });
    }

    /// The same of a server that got its name later, as those of a scene do.
    #[must_use]
    pub fn named(mut self, before: &str, now: &str) -> Self {
        let rename = |thread: &mut ThreadRef| {
            if thread.environment == before {
                now.clone_into(&mut thread.environment);
            }
        };
        let of = |content: &mut Content| match content {
            Content::Chat(Target::Thread(thread))
            | Content::Launcher {
                context: Some(Target::Thread(thread)),
                ..
            }
            | Content::Surface { thread, .. } => rename(thread),
            _ => {}
        };
        let panes = self.layout.iter_mut().flat_map(Layout::panes_mut);
        for tab in panes.flat_map(|pane| &mut pane.tabs) {
            of(&mut tab.content);
            if let Hold::GhostOf(thread) = &mut tab.hold {
                rename(thread);
            }
        }
        self.closed
            .0
            .iter_mut()
            .for_each(|one| of(&mut one.content));
        for owner in self.owners.values_mut().filter(|one| *one == before) {
            now.clone_into(owner);
        }
        let prefix = format!("{before}:");
        self.beside = self
            .beside
            .rekeyed(|thread| match thread.strip_prefix(&prefix) {
                Some(thread) => scoped(now, thread),
                None => thread,
            });
        self
    }
}

impl Layout {
    /// Nothing here has an id that something there has: a scene counts its ids from one.
    fn differ_from(&mut self, other: &Self, ids: Ids) {
        for pane in self.panes_mut() {
            if other.find_pane(&pane.id).is_some() {
                pane.id = ids("pane");
            }
            for tab in &mut pane.tabs {
                if other.find_tab(&tab.id).is_some() {
                    let new = ids("tab");
                    if pane.active.as_ref() == Some(&tab.id) {
                        pane.active = Some(new.clone());
                    }
                    tab.id = new;
                }
            }
        }
        let mut columns = other.workspaces.iter().flat_map(|one| &one.columns);
        let taken: Vec<&String> = columns.by_ref().map(|one| &one.id).collect();
        for column in self.workspaces.iter_mut().flat_map(|one| &mut one.columns) {
            if taken.contains(&&column.id) {
                column.id = ids("column");
            }
        }
    }

    /// What the shown workspace of another one has, without what this one shows already.
    fn without_mine(&self, mut other: Self) -> Vec<Column> {
        let shown = other.shown_index();
        let mut columns = std::mem::take(&mut other.workspaces[shown].columns);
        let is_new = |tab: &Tab| self.find_content(&tab.content).is_none();
        for pane in columns.iter_mut().flat_map(|one| &mut one.panes) {
            pane.tabs.retain(is_new);
        }
        columns
    }

    fn join_beside(&mut self, other: Self, at: usize) {
        if other.workspace().is_blank() {
            return;
        }
        let columns = self.without_mine(other);
        let shown = self.shown_index();
        let into = &mut self.workspaces[shown];
        if into.is_blank() {
            into.focused = None;
            into.columns = columns;
        } else {
            let at = at.min(into.columns.len());
            into.columns.splice(at..at, columns);
        }
    }

    fn join_behind(&mut self, other: &Self) {
        let new: Vec<Tab> = { other.tabs() }
            .filter(|tab| !tab.content.is_launcher() && self.find_content(&tab.content).is_none())
            .cloned()
            .collect();
        let shown = self.shown_index();
        let blank = self.workspaces[shown].is_blank();
        let Some(at) = self.focused_at().filter(|_| !new.is_empty()) else {
            return;
        };
        let into = self.pane_at_mut(at);
        if blank {
            into.tabs.clear();
        }
        // Only one tab of a pane gives way to the next, and these were each of another.
        let kept = new.into_iter().map(|tab| Tab {
            hold: Hold::Kept,
            ..tab
        });
        into.tabs.extend(kept);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Store;

    fn chat(server: &str, thread: &str) -> Content {
        Content::Chat(Target::Thread(ThreadRef {
            environment: server.into(),
            thread: thread.into(),
        }))
    }

    /// What `tabs.json` had of a server.
    fn old(layout: &Layout, hidden: &str) -> serde_json::Value {
        serde_json::json!({
            "layout": layout.json(), "closed": [], "beside": {"hidden": {hidden: ["diff"]}},
        })
    }

    fn shown(layout: &Layout) -> Vec<Vec<String>> {
        let columns = layout.workspace().columns.iter();
        let tabs = columns.map(|one| one.panes.iter().flat_map(|pane| &pane.tabs));
        tabs.map(|tabs| tabs.map(|tab| tab.content.key()).collect())
            .collect()
    }

    #[test]
    fn the_tabs_of_every_server_come_into_one_row() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        let mut count = 0;
        let mut ids = |kind: &str| {
            count += 1;
            format!("{kind}-{count}")
        };
        let mut layout = |server: &str, threads: &[&str]| {
            let mut layout = Layout::new(&mut ids);
            for thread in threads {
                layout.open_kept(chat(server, thread), &mut ids);
            }
            layout
        };
        let mut here = layout("here", &["a", "b"]);
        let (beside, away) = (layout("beside", &["a"]), layout("away", &["c", "d"]));
        let page = Content::Page {
            kind: PageKind::Issues,
            href: None,
        };
        here.open_kept(page, &mut ids);
        let issues = here.tab().unwrap().id.clone();
        std::fs::create_dir_all(store.folder()).unwrap();
        let file = serde_json::json!({
            "away": old(&away, "c"), "beside": old(&beside, "a"), "here": old(&here, "a"),
        });
        std::fs::write(store.folder().join("tabs.json"), file.to_string()).unwrap();
        let servers = r#"["beside","here"]"#;
        std::fs::write(store.folder().join("window-servers.json"), servers).unwrap();
        let opened = store.tabs("here", &mut ids).unwrap();
        let all = opened.layout.as_ref().unwrap();
        // The keyboard is where it was, in the pane that gets the tabs which were not seen.
        assert_eq!(
            shown(all),
            [
                vec!["chat:beside:a"],
                vec![
                    "chat:here:a",
                    "chat:here:b",
                    "issues",
                    "chat:away:c",
                    "chat:away:d"
                ],
            ]
        );
        assert_eq!(all.tab().unwrap().id, issues);
        assert_eq!(opened.owners[&issues], "here");
        let hidden: Vec<_> = opened.beside.hidden.keys().collect();
        assert_eq!(hidden, ["away:c", "beside:a", "here:a"]);
        // From then on they are the window's, and what each server had stays in the file.
        store.keep_tabs(&opened).unwrap();
        assert_eq!(store.tabs("away", &mut ids), Some(opened));
        let kept = std::fs::read_to_string(store.folder().join("tabs.json")).unwrap();
        assert!(kept.contains(r#""away":{"#));
    }
}
