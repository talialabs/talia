//! What this device keeps of its tabs over a restart: what is open, what was closed last, and what
//! was put away with its thread.

use std::collections::{BTreeMap, BTreeSet};
use std::io;

use serde_json::{Map, Value, json};

use super::{Content, Ids, Layout, Tab};
use crate::Store;

const FILE: &str = "tabs.json";
/// The entry of the file that holds them.
const WINDOW: &str = "window";
/// How many closed tabs are remembered (`useClosedViewStore`).
pub(super) const CLOSED: usize = 20;

/// A tab that was closed, and where it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Closed {
    pub content: Content,
    pub pane: String,
    pub index: usize,
}

/// The closed tabs, the last one first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClosedTabs(pub(super) Vec<Closed>);

impl ClosedTabs {
    pub fn remember(&mut self, closed: Closed) {
        self.forget(&closed.content);
        self.0.insert(0, closed);
        self.0.truncate(CLOSED);
    }

    pub fn forget(&mut self, content: &Content) {
        let key = content.key();
        self.0.retain(|one| one.content.key() != key);
    }

    /// Takes the last closed tab that can be opened again (`planNextReopen`): what is open already
    /// is forgotten on the way, and what is not `there` now is passed over.
    pub fn take(&mut self, layout: &Layout, there: impl Fn(&Content) -> bool) -> Option<Closed> {
        self.0
            .retain(|one| layout.find_content(&one.content).is_none());
        let index = self.0.iter().position(|one| there(&one.content))?;
        Some(self.0.remove(index))
    }

    /// Those of which this is true stay.
    pub fn retain(&mut self, stays: impl Fn(&Content) -> bool) {
        self.0.retain(|one| stays(&one.content));
    }

    pub fn iter(&self) -> impl Iterator<Item = &Closed> {
        self.0.iter()
    }

    pub fn contents(&self) -> impl Iterator<Item = &Content> {
        self.0.iter().map(|one| &one.content)
    }

    fn json(&self) -> Value {
        let one = |one: &Closed| json!({"content": one.content.json(), "paneId": one.pane, "index": one.index});
        self.0.iter().map(one).collect()
    }

    fn read(value: &Value, ids: Ids) -> Self {
        let read = |one: &Value| {
            Some(Closed {
                content: Content::read(&one["content"], &mut *ids)?,
                pane: one["paneId"].as_str()?.to_owned(),
                index: usize::try_from(one["index"].as_u64()?).ok()?,
            })
        };
        let list = value.as_array().into_iter().flatten();
        Self(list.filter_map(read).collect())
    }
}

/// What stood beside threads that are not shown now (`hiddenCompanionsByThreadKey`), and what is
/// known of the surfaces besides their ids.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PutAway {
    /// The surfaces of each thread, by their ids. A thread goes by [`super::ThreadRef::key`].
    pub hidden: BTreeMap<String, Vec<String>>,
    /// Those of them that were in front.
    pub fronts: BTreeMap<String, Vec<String>>,
    /// The threads whose side pane the user has closed: it does not come back with the thread.
    pub folded: BTreeSet<String>,
    /// The threads whose terminals stood behind the conversation: they come back there.
    pub behind: BTreeSet<String>,
    /// The terminals of each thread that were opened in its side pane, by their surfaces: they are
    /// tabs of it as a diff is, and not of those below the conversation.
    pub in_panel: BTreeMap<String, Vec<String>>,
    /// The share of a terminal under its conversation, as the user left it (`companionShares`).
    pub share: Option<f64>,
    /// And that of what stands beside it, where all threads share one.
    pub panel_share: Option<f64>,
    /// The same of each thread, where each keeps its own.
    pub panel_shares: BTreeMap<String, f64>,
    /// The file of each thread that the next one opened from the tree takes the place of.
    pub previews: BTreeMap<String, String>,
    /// What a surface's id does not say, such as a device's name.
    pub names: BTreeMap<String, Value>,
}

/// A page of an Incognito tab: what is known of it stays in memory, as the web app keeps it
/// (`closedViewStore.ts`).
fn private(known: &Value) -> bool {
    known["profile"] == "incognito"
}

impl PutAway {
    fn json(&self) -> Value {
        let lists = |of: &BTreeMap<String, Vec<String>>| -> Value {
            let lists = of.iter().map(|(id, all)| (id.clone(), json!(all)));
            Value::Object(lists.collect())
        };
        let names: BTreeMap<_, _> = { self.names.iter() }
            .filter(|(_, known)| !private(known))
            .collect();
        json!({
            "hidden": lists(&self.hidden), "fronts": lists(&self.fronts), "folded": self.folded,
            "behind": self.behind, "terminalsInPanel": lists(&self.in_panel),
            "terminalShare": self.share, "panelShare": self.panel_share,
            "panelShares": self.panel_shares,
            "previews": self.previews, "names": names,
        })
    }

    fn read(value: &Value) -> Self {
        fn by_name<T: FromIterator<(String, V)>, V>(
            value: &Value,
            read: impl Fn(&Value) -> Option<V>,
        ) -> T {
            let all = value.as_object().into_iter().flatten();
            all.filter_map(|(id, one)| Some((id.clone(), read(one)?)))
                .collect()
        }
        fn words<T: FromIterator<String>>(list: &Value) -> T {
            let list = list.as_array().into_iter().flatten();
            { list.filter_map(Value::as_str) }
                .map(str::to_owned)
                .collect()
        }
        let share = |of: &str| {
            let share = value[of].as_f64();
            share.filter(|share| (0.0..1.0).contains(share))
        };
        Self {
            hidden: by_name(&value["hidden"], |list| Some(words(list))),
            fronts: by_name(&value["fronts"], |list| Some(words(list))),
            folded: words(&value["folded"]),
            behind: words(&value["behind"]),
            in_panel: by_name(&value["terminalsInPanel"], |list| Some(words(list))),
            share: share("terminalShare"),
            panel_share: share("panelShare"),
            panel_shares: by_name(&value["panelShares"], Value::as_f64),
            previews: by_name(&value["previews"], |one| one.as_str().map(str::to_owned)),
            names: by_name(&value["names"], |one| Some(one.clone())),
        }
    }
}

/// All that is open on the window, whichever servers it is of.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Opened {
    /// None until something is opened.
    pub layout: Option<Layout>,
    pub closed: ClosedTabs,
    /// By [`super::ThreadRef::key`].
    pub beside: PutAway,
    /// The servers of the tabs that show no thread, by their ids: a page, a new tab.
    pub owners: BTreeMap<String, String>,
}

impl Opened {
    /// The server a tab is of.
    #[must_use]
    pub fn server_of<'a>(&'a self, tab: &'a Tab) -> Option<&'a str> {
        server_of(&self.owners, tab)
    }
}

/// [`Opened::server_of`], where the parts are kept apart.
#[must_use]
pub fn server_of<'a>(owners: &'a BTreeMap<String, String>, tab: &'a Tab) -> Option<&'a str> {
    let of = tab.content.environment();
    of.or_else(|| owners.get(&tab.id).map(String::as_str))
}

impl Store {
    fn tabs_file(&self) -> Option<Map<String, Value>> {
        let text = std::fs::read_to_string(self.folder().join(FILE)).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// The tabs of the last time. None on the first start, or when they cannot be read.
    ///
    /// Until December 2026 each server had its own under its environment: they come into one row,
    /// those of `current`, the server that was shown, in front. The servers of
    /// [`Store::window_servers`] stay beside each other.
    pub fn tabs(&self, current: &str, ids: Ids) -> Option<Opened> {
        let mut all = self.tabs_file()?;
        if let Some(kept) = all.get(WINDOW) {
            let mut opened = read(kept, ids)?;
            let owners = kept["owners"].as_object().into_iter().flatten();
            opened.owners = owners
                .filter_map(|(tab, server)| Some((tab.clone(), server.as_str()?.to_owned())))
                .collect();
            return Some(opened);
        }
        let own = all.remove(current);
        let mut servers = Vec::new();
        for (server, kept) in own
            .map(|own| (current.to_owned(), own))
            .into_iter()
            .chain(all)
        {
            servers.extend(read(&kept, ids).map(|opened| (server, opened)));
        }
        Opened::in_one_row(servers, &self.window_servers(), ids)
    }

    /// # Errors
    /// When the file cannot be written.
    pub fn keep_tabs(&self, opened: &Opened) -> io::Result<()> {
        let Some(layout) = &opened.layout else {
            return Ok(());
        };
        let (closed, beside) = (&opened.closed, &opened.beside);
        let _lock = self.hold_choices()?;
        // What an older version kept of each server stays for it.
        let mut all = self.tabs_file().unwrap_or_default();
        let kept = |one: &Closed| match &one.content {
            Content::Surface { surface, .. } => !beside.names.get(surface).is_some_and(private),
            _ => true,
        };
        let closed = ClosedTabs(closed.0.iter().filter(|one| kept(one)).cloned().collect());
        let value = json!({
            "layout": layout.json(), "closed": closed.json(), "beside": beside.json(),
            "owners": opened.owners,
        });
        all.insert(WINDOW.to_owned(), value);
        // In one step: a write that is cut off must not cost the user the tabs.
        self.put_file(FILE, talia_json::stringify(&Value::Object(all)).as_bytes())
    }
}

fn read(kept: &Value, ids: Ids) -> Option<Opened> {
    Some(Opened {
        layout: Some(Layout::read(kept.get("layout")?, ids)),
        closed: ClosedTabs::read(&kept["closed"], ids),
        beside: PutAway::read(&kept["beside"]),
        owners: BTreeMap::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::super::{NewTabAt, Open, Target, ThreadRef};
    use super::*;

    fn chat(thread: &str) -> Content {
        Content::Chat(Target::Thread(ThreadRef {
            environment: "here".into(),
            thread: thread.into(),
        }))
    }

    fn closed(thread: &str) -> Closed {
        Closed {
            content: chat(thread),
            pane: "pane-1".into(),
            index: 1,
        }
    }

    #[test]
    fn tabs_and_closed_tabs_are_there_after_a_restart() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        let mut count = 0;
        let mut ids = |kind: &str| {
            count += 1;
            format!("{kind}-{count}")
        };
        assert_eq!(store.tabs("here", &mut ids), None);
        let mut layout = Layout::new(&mut ids);
        layout.show(chat("a"), &mut ids);
        layout.open(chat("b"), Open::NewColumn, NewTabAt::AfterCurrent, &mut ids);
        let mut gone = ClosedTabs::default();
        gone.remember(closed("c"));
        let beside = PutAway {
            hidden: BTreeMap::from([("a".to_owned(), vec!["terminal:term-1".to_owned()])]),
            fronts: BTreeMap::from([("a".to_owned(), vec!["diff".to_owned()])]),
            folded: BTreeSet::from(["a".to_owned()]),
            behind: BTreeSet::from(["b".to_owned()]),
            in_panel: BTreeMap::from([("b".to_owned(), vec!["terminal:term-2".to_owned()])]),
            share: Some(0.4),
            panel_share: Some(0.3),
            panel_shares: BTreeMap::from([("a".to_owned(), 0.6)]),
            previews: BTreeMap::from([("a".to_owned(), "file:a.md".to_owned())]),
            names: BTreeMap::from([("issue:1".to_owned(), json!({"key": "T-1"}))]),
        };
        let opened = Opened {
            layout: Some(layout),
            closed: gone,
            beside,
            owners: BTreeMap::from([("tab-1".to_owned(), "there".to_owned())]),
        };
        store.keep_tabs(&opened).unwrap();
        // They are of the window, whichever server is shown.
        assert_eq!(store.tabs("there", &mut ids), Some(opened));
        std::fs::write(store.folder().join(FILE), "{").unwrap();
        assert_eq!(store.tabs("here", &mut ids), None);
    }

    #[test]
    fn an_incognito_page_that_was_closed_is_not_written() {
        let home = tempfile::tempdir().unwrap();
        let store = Store::in_home(home.path());
        let mut count = 0;
        let mut ids = |kind: &str| {
            count += 1;
            format!("{kind}-{count}")
        };
        let layout = Layout::new(&mut ids);
        let page = |surface: &str| Closed {
            content: Content::Surface {
                thread: ThreadRef {
                    environment: "here".into(),
                    thread: "a".into(),
                },
                surface: surface.to_owned(),
            },
            pane: "pane-1".into(),
            index: 1,
        };
        let mut gone = ClosedTabs::default();
        let mut beside = PutAway::default();
        // The first is of a file that was written before profiles were kept.
        for (surface, known) in [
            ("browser:old", json!({"url": "https://old.example/"})),
            (
                "browser:quiet",
                json!({"url": "https://private.example/", "profile": "incognito"}),
            ),
        ] {
            gone.remember(page(surface));
            beside.names.insert(surface.to_owned(), known);
        }
        let opened = Opened {
            layout: Some(layout),
            closed: gone,
            beside,
            owners: BTreeMap::new(),
        };
        store.keep_tabs(&opened).unwrap();
        let file = std::fs::read_to_string(store.folder().join(FILE)).unwrap();
        assert!(!file.contains("private.example") && !file.contains("browser:quiet"));
        let kept = store.tabs("here", &mut ids).unwrap();
        assert_eq!(kept.closed.contents().count(), 1);
        assert!(kept.beside.names.contains_key("browser:old"));
    }

    #[test]
    fn the_last_closed_tab_that_is_still_there_comes_back() {
        let mut count = 0;
        let mut ids = |kind: &str| {
            count += 1;
            format!("{kind}-{count}")
        };
        let mut layout = Layout::new(&mut ids);
        layout.show(chat("open"), &mut ids);
        let mut gone = ClosedTabs::default();
        for thread in ["a", "b", "away", "open", "a"] {
            gone.remember(closed(thread));
        }
        let mut next = || gone.take(&layout, |content| *content != chat("away"));
        assert_eq!(next(), Some(closed("a")));
        assert_eq!(next(), Some(closed("b")));
        assert_eq!(next(), None);
        // It is passed over, not forgotten: its server may only be out of reach.
        assert_eq!(gone.take(&layout, |_| true), Some(closed("away")));
        for index in 0..30 {
            gone.remember(closed(&index.to_string()));
        }
        assert_eq!(gone.0.len(), CLOSED);
    }
}
