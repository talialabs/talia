use super::*;

struct Window {
    layout: Layout,
    put: PutAway,
    count: u32,
}

fn thread(name: &str) -> ThreadRef {
    ThreadRef {
        environment: "here".into(),
        thread: name.into(),
    }
}

fn talk(name: &str) -> Content {
    chat(&thread(name))
}

/// `a:diff`
fn window(name: &str) -> Content {
    let (of, surface) = name.split_once(':').unwrap();
    Content::Surface {
        thread: thread(of),
        surface: surface.into(),
    }
}

fn issues(of: Option<&str>) -> Content {
    Content::page(PageKind::Issues, &[]).of_thread(of.map(thread))
}

fn name(content: &Content) -> String {
    match content {
        Content::Chat(_) => content.thread().unwrap().thread.clone(),
        Content::Surface { thread, surface } => format!("{}:{surface}", thread.thread),
        Content::Page { kind, thread, .. } => {
            let of = thread.as_ref().map_or("", |thread| &thread.thread);
            format!("{of}:{}", kind.name())
        }
        Content::Launcher { .. } => "+".to_owned(),
    }
}

impl Window {
    fn new() -> Self {
        let mut count = 0;
        let layout = Layout::new(&mut |kind| {
            count += 1;
            format!("{kind}-{count}")
        });
        Self {
            layout,
            put: PutAway::default(),
            count,
        }
    }

    fn of(thread: &str) -> Self {
        let mut window = Self::new();
        window.go(thread);
        window
    }

    fn act(&mut self, change: impl FnOnce(&mut Layout, &mut PutAway, Ids)) {
        let mut count = self.count;
        let ids = &mut |kind: &str| {
            count += 1;
            format!("{kind}-{count}")
        };
        let before = self.layout.clone();
        self.put.measure(&before, false, (0.45, 0.33));
        change(&mut self.layout, &mut self.put, ids);
        self.layout.settle(&before, &mut self.put, 0.33, false, ids);
        self.layout.arrange(&before, 1600.0, NoRoom::Shrink);
        if self.layout.panel_changed(&before) {
            let of = self.layout.panel().and_then(Pane::thread).unwrap();
            let share = self.put.panel_share_of(of, false).unwrap_or(0.45);
            self.layout.size_panel(share);
        }
        // It stays as it is when nothing is done.
        let (settled, put) = (self.layout.clone(), self.put.clone());
        self.layout
            .settle(&settled, &mut self.put, 0.33, false, ids);
        assert_eq!((&settled, &put), (&self.layout, &self.put));
        self.count = count;
        self.holds();
    }

    /// What no change may break.
    fn holds(&self) {
        let mut keys: Vec<String> = self
            .layout
            .workspace()
            .tabs()
            .map(|tab| tab.content.key())
            .collect();
        let count = keys.len();
        keys.sort();
        keys.dedup();
        assert_eq!(count, keys.len(), "{}", self.shown());
        for side in self.layout.sides() {
            let chats = side.tabs.iter().filter(|tab| tab.content.is_chat());
            assert!(chats.count() <= 1, "{}", self.shown());
            let talk = side.talk();
            let own = |tab: &Tab| talk.is_none() || tab.content.thread() == talk;
            assert!(side.tabs.iter().all(own), "{}", self.shown());
        }
        if let Some(panel) = self.layout.panel() {
            let of = panel.thread().expect("a thread");
            assert_eq!(
                self.layout.pane().unwrap().thread(),
                Some(of),
                "{}",
                self.shown()
            );
            let last = self.layout.workspace().columns.last().unwrap();
            assert!(last.panes.len() == 1 && last.panes[0].id == panel.id);
        }
        let total: f64 = { self.layout.workspace().columns.iter() }
            .map(|one| one.width)
            .sum();
        assert!((total - 1.0).abs() < 1e-6, "{total}");
    }

    fn go(&mut self, name: &str) {
        self.act(|layout, _, ids| layout.show_thread(talk(name), ids));
    }

    fn beside(&mut self, name: &str) {
        self.act(|layout, _, ids| layout.open_side(talk(name), Direction::Right, ids));
    }

    fn open(&mut self, name: &str, to: Where) {
        let content = window(name);
        self.act(|layout, _, ids| {
            layout.open_window(content, to, NewTabAt::AfterCurrent, 0.33, ids);
        });
    }

    fn id(&self, content: &Content) -> String {
        let at = self.layout.find_content(content).expect("a tab");
        self.layout.tab_at(at).id.clone()
    }

    fn focus(&mut self, name: &str) {
        let tab = self.id(&if name.contains(':') {
            window(name)
        } else {
            talk(name)
        });
        self.act(|layout, _, ids| layout.focus_tab(&tab, ids));
    }

    fn close(&mut self, name: &str) {
        let tab = self.id(&if name.contains(':') {
            window(name)
        } else {
            talk(name)
        });
        self.act(|layout, _, ids| layout.close(&tab, ids));
    }

    fn moved(&mut self, name: &str, to: Where) {
        let tab = self.id(&window(name));
        self.act(|layout, _, ids| layout.move_windows(&[tab], to, 0.33, ids));
    }

    fn drop(&mut self, name: &str, drop: Drop) -> bool {
        let tab = [self.id(&if name.contains(':') {
            window(name)
        } else {
            talk(name)
        })];
        let does = self.layout.rests(Dragged::Tabs(&tab), &drop).is_some();
        self.act(|layout, _, ids| layout.let_go(Dragged::Tabs(&tab), &drop, 0.33, ids));
        does
    }

    fn pane(&self, name: &str) -> String {
        let content = if name.contains(':') {
            window(name)
        } else {
            talk(name)
        };
        let at = self.layout.find_content(&content).unwrap();
        self.layout.pane_at(at).id.clone()
    }

    fn on(&self, name: &str, side: Direction) -> Drop {
        Drop::Side {
            pane: self.pane(name),
            side,
        }
    }

    /// Columns apart by `|`, panes by `/`, the shown tab in brackets, the panel after `||`.
    fn shown(&self) -> String {
        let mut text = String::new();
        for (at, column) in self.layout.workspace().columns.iter().enumerate() {
            let panel = self.layout.is_panel(&column.panes[0].id);
            text += if panel {
                " || "
            } else if at > 0 {
                " | "
            } else {
                ""
            };
            let panes: Vec<String> = { column.panes.iter() }
                .map(|pane| {
                    let tabs = pane.tabs.iter().map(|tab| {
                        let name = name(&tab.content);
                        if pane.active.as_ref() == Some(&tab.id) {
                            format!("[{name}]")
                        } else {
                            name
                        }
                    });
                    tabs.collect::<Vec<_>>().join(" ")
                })
                .collect();
            text += &panes.join(" / ");
        }
        text
    }
}

#[test]
fn a_thread_takes_the_place_of_another_and_brings_its_own_tabs_back() {
    let mut window = Window::of("a");
    window.open("a:files", Where::Tabs);
    window.focus("a");
    window.open("a:diff", Where::Panel);
    window.open("a:terminal:1", Where::Below);
    assert_eq!(window.shown(), "[a] a:files / [a:terminal:1] || [a:diff]");
    window.go("b");
    assert_eq!(window.shown(), "[b]");
    window.open("b:diff", Where::Panel);
    window.go("a");
    assert_eq!(window.shown(), "[a] a:files / [a:terminal:1] || [a:diff]");
    assert_eq!(window.layout.tab().unwrap().content, talk("a"));
    // From the panel too it is the conversation whose place is taken.
    window.focus("a:diff");
    window.go("b");
    assert_eq!(window.shown(), "[b] || [b:diff]");
}

#[test]
fn each_side_has_its_own_tabs_and_the_panel_is_of_the_one_worked_in() {
    let mut window = Window::of("a");
    window.open("a:diff", Where::Panel);
    window.focus("a");
    window.beside("b");
    assert_eq!(window.shown(), "[a] | [b]");
    window.open("b:files", Where::Panel);
    window.open("b:page", Where::Tabs);
    assert_eq!(window.shown(), "[a] | b [b:page] || [b:files]");
    window.focus("a");
    assert_eq!(window.shown(), "[a] | b [b:page] || [a:diff]");
    window.focus("a:diff");
    // A third takes the place of the one worked in.
    window.go("c");
    assert_eq!(window.shown(), "[c] | b [b:page]");
    window.beside("a");
    assert_eq!(window.shown(), "[c] | [a] | b [b:page] || [a:diff]");
    // One that is there is gone to, and closing its conversation closes the side.
    window.go("b");
    assert_eq!(window.shown(), "[c] | [a] | [b] b:page || [b:files]");
    window.close("b");
    window.focus("a");
    assert_eq!(window.shown(), "[c] | [a] || [a:diff]");
    window.close("a");
    window.close("c");
    assert_eq!(window.shown(), "[+]");
    window.go("b");
    assert_eq!(window.shown(), "[b] b:page || [b:files]");
}

#[test]
fn a_window_moves_between_the_tabs_and_the_panel() {
    let mut window = Window::of("a");
    window.open("a:page", Where::Tabs);
    window.moved("a:page", Where::Panel);
    assert_eq!(window.shown(), "[a] || [a:page]");
    window.open("a:diff", Where::Panel);
    window.moved("a:page", Where::Tabs);
    assert_eq!(window.shown(), "a [a:page] || [a:diff]");
    // The panel stays while the tab changes.
    window.focus("a");
    assert_eq!(window.shown(), "[a] a:page || [a:diff]");
    window.moved("a:diff", Where::Tabs);
    assert_eq!(window.shown(), "a [a:diff] a:page");
    window.moved("a:diff", Where::Below);
    assert_eq!(window.shown(), "[a] a:page / [a:diff]");
}

#[test]
fn a_folded_panel_stays_away_until_something_opens_in_it() {
    let mut window = Window::of("a");
    window.open("a:diff", Where::Panel);
    window.act(|layout, put, _| layout.fold_panel(&thread("a"), put));
    assert_eq!(window.shown(), "[a]");
    window.go("b");
    window.go("a");
    assert_eq!(window.shown(), "[a]");
    window.act(|_, put, _| {
        put.folded.remove(&thread("a").key());
    });
    assert_eq!(window.shown(), "[a] || [a:diff]");
}

#[test]
fn the_panel_is_as_wide_as_the_person_left_it() {
    let mut window = Window::of("a");
    window.open("a:diff", Where::Panel);
    let wide = |window: &Window| window.layout.panel_share().unwrap();
    assert!((wide(&window) - 0.45).abs() < 1e-6);
    window.act(|layout, _, _| layout.size_panel(0.6));
    window.go("b");
    window.open("b:diff", Where::Panel);
    assert!((wide(&window) - 0.45).abs() < 1e-6);
    window.beside("a");
    assert!((wide(&window) - 0.6).abs() < 1e-6, "{}", wide(&window));
    window.focus("b");
    assert!((wide(&window) - 0.45).abs() < 1e-6);
}

#[test]
fn one_page_of_a_kind_is_in_sight() {
    let mut window = Window::of("a");
    window.act(|layout, _, ids| {
        layout.open_window(issues(Some("a")), Where::Tabs, NewTabAt::End, 0.33, ids);
    });
    window.beside("b");
    assert_eq!(window.shown(), "a [a:issues] | [b]");
    window.act(|layout, _, ids| {
        layout.open_window(issues(Some("b")), Where::Tabs, NewTabAt::End, 0.33, ids);
    });
    assert_eq!(window.shown(), "[a] a:issues | b [b:issues]");
}

#[test]
fn a_drop_keeps_to_the_thread() {
    let mut window = Window::of("a");
    window.open("a:diff", Where::Tabs);
    window.beside("b");
    let into = |pane: String| Drop::Into { pane, index: None };
    let other = into(window.pane("b"));
    assert!(!window.drop("a:diff", other));
    let other = window.on("b", Direction::Left);
    assert!(!window.drop("a:diff", other));
    assert_eq!(window.shown(), "a [a:diff] | [b]");
    let right = window.on("a", Direction::Right);
    assert!(window.drop("a:diff", right));
    assert_eq!(window.shown(), "[a] | [b] || [a:diff]");
    let back = window.on("a", Direction::Left);
    assert!(window.drop("a:diff", back));
    assert_eq!(window.shown(), "a [a:diff] | [b]");
    let down = window.on("a", Direction::Down);
    assert!(window.drop("a:diff", down));
    assert_eq!(window.shown(), "[a] / [a:diff] | [b]");
    // The conversation's tab takes all of its side along.
    assert!(window.drop("a", Drop::Edge(Edge::Right)));
    assert_eq!(window.shown(), "[b] | [a] / [a:diff]");
    assert!(!window.drop("a", Drop::Edge(Edge::Right)));
    // A thread from the list comes into the place of one, or beside it.
    let row = |window: &mut Window, name: &str, drop: Drop| {
        let content = talk(name);
        window.act(|layout, _, ids| layout.let_go(Dragged::Content(&content), &drop, 0.33, ids));
    };
    let strip = into(window.pane("b"));
    row(&mut window, "c", strip);
    assert_eq!(window.shown(), "[c] | [a] / [a:diff]");
    let left = window.on("c", Direction::Left);
    row(&mut window, "b", left);
    assert_eq!(window.shown(), "[b] | [c] | [a] / [a:diff]");
}

/// What was saved before this: tabs of several threads in one pane, a thread's surfaces in a
/// column of their own, a page of nobody.
#[test]
fn tabs_that_were_saved_before_become_the_threads_own() {
    let mut window = Window::new();
    let mut count = 100;
    let ids = &mut |kind: &str| {
        count += 1;
        format!("{kind}-{count}")
    };
    let mut old = Layout::new(ids);
    for content in [
        talk("a"),
        window_of("b:terminal:1"),
        talk("b"),
        issues(None),
        talk("c"),
    ] {
        old.open(content, Open::InPane, NewTabAt::End, ids);
    }
    old.open(window_of("b:diff"), Open::NewColumn, NewTabAt::End, ids);
    let b = old.find_content(&talk("b")).unwrap();
    let b = old.tab_at(b).id.clone();
    old.focus_tab(&b, ids);
    window.count = 200;
    window.act(|layout, _, _| *layout = old);
    assert_eq!(window.shown(), "b:terminal:1 [b] b:issues || [b:diff]");
    // The others are in the list, with nothing of theirs lost.
    window.go("c");
    assert_eq!(window.shown(), "[c]");
}

fn window_of(name: &str) -> Content {
    window(name)
}

#[test]
fn the_panel_waits_for_the_end_of_a_press() {
    let mut window = Window::of("a");
    window.open("a:diff", Where::Panel);
    window.beside("b");
    window.focus("a");
    assert_eq!(window.shown(), "[a] | [b] || [a:diff]");
    let before = window.layout.clone();
    let b = window.id(&talk("b"));
    let mut ids = |kind: &str| format!("{kind}-held");
    window.layout.focus_tab(&b, &mut ids);
    window
        .layout
        .settle(&before, &mut window.put, 0.33, true, &mut ids);
    assert_eq!(window.shown(), "[a] | [b] || [a:diff]");
    window.act(|_, _, _| ());
    assert_eq!(window.shown(), "[a] | [b]");
}

/// Whatever is done, the rule holds and no window is lost.
#[test]
fn many_changes_in_any_order_lose_nothing() {
    let mut window = Window::of("a");
    let mut seed = 7_u32;
    let mut pick = |of: usize| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (seed >> 16) as usize % of
    };
    let threads = ["a", "b", "c", "d"];
    let kinds = ["diff", "files", "terminal:1", "page"];
    let places = [Where::Tabs, Where::Panel, Where::Below];
    let sides = [
        Direction::Left,
        Direction::Right,
        Direction::Up,
        Direction::Down,
    ];
    let mut opened = std::collections::BTreeSet::new();
    for _ in 0..3000 {
        let tabs: Vec<Tab> = window.layout.workspace().tabs().cloned().collect();
        let tab = tabs[pick(tabs.len())].clone();
        let panes: Vec<String> = { window.layout.workspace().panes() }
            .map(|pane| pane.id.clone())
            .collect();
        let pane = panes[pick(panes.len())].clone();
        let of = threads[pick(4)];
        match pick(9) {
            0 => window.go(of),
            1 if window.layout.sides().count() < 4 => window.beside(of),
            2 if tab.content.is_chat() => {
                window.act(|layout, _, ids| layout.close(&tab.id, ids));
            }
            3 | 4 => {
                if let Some(of) = tab
                    .content
                    .thread()
                    .filter(|of| window.layout.side_of(of).is_some())
                {
                    let name = format!("{}:{}", of.thread, kinds[pick(4)]);
                    // One that waits in a folded panel is brought there by the app.
                    let waits = window.put.sides.get(&of.key());
                    let waits = waits
                        .is_some_and(|side| side.contents().any(|one| *one == window_of(&name)));
                    if !waits {
                        window.open(&name, places[pick(3)]);
                        opened.insert(name);
                    }
                }
            }
            5 => {
                let to = places[pick(3)];
                window.act(|layout, _, ids| layout.move_windows(&[tab.id], to, 0.33, ids));
            }
            6 => window.act(|layout, _, ids| layout.focus_tab(&tab.id, ids)),
            7 => {
                let drop = match pick(3) {
                    0 => Drop::Into { pane, index: None },
                    1 => Drop::Side {
                        pane,
                        side: sides[pick(4)],
                    },
                    _ => Drop::Edge(if pick(2) == 0 {
                        Edge::Left
                    } else {
                        Edge::Right
                    }),
                };
                window.act(|layout, _, ids| {
                    layout.let_go(Dragged::Tabs(&[tab.id]), &drop, 0.33, ids);
                });
            }
            _ => {
                if let Some(of) = tab.content.thread().cloned() {
                    window.act(|layout, put, _| layout.fold_panel(&of, put));
                }
            }
        }
        let there = window.layout.workspace().tabs().map(|tab| &tab.content);
        let away = window.put.sides.values().flat_map(Side::contents);
        let mut all: Vec<String> = there
            .chain(away)
            .filter(|one| one.is_window())
            .map(name)
            .collect();
        all.sort();
        assert_eq!(
            all,
            opened.iter().cloned().collect::<Vec<_>>(),
            "{}",
            window.shown()
        );
    }
}

/// What an agent shows in the other thread leaves the panel that one works in as it is.
#[test]
fn a_window_revealed_for_the_other_thread_waits_in_its_panel() {
    let mut both = Window::of("a");
    both.beside("b");
    both.focus("a");
    both.open("a:browser", Where::Panel);
    let panel = both.layout.panel().cloned();
    both.act(|_, put, _| put.reveal(&thread("b"), window("b:browser")));
    assert_eq!(both.layout.panel().cloned(), panel);
    both.focus("b");
    assert_eq!(both.shown(), "[a] | [b] || [b:browser]");
}

#[test]
fn a_conversation_is_not_moved_away_from_its_windows() {
    let mut one = Window::of("a");
    one.open("a:diff", Where::Tabs);
    one.focus("a");
    let before = one.shown();
    one.act(|layout, _, ids| layout.shift(Direction::Right, ids));
    assert_eq!(one.shown(), before);
}
