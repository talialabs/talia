//! Replays the web app's own answers (`tests/upstream/tabs.mjs`).

use std::collections::HashMap;

use serde_json::{Value, json};

use super::*;

fn answers() -> Value {
    serde_json::from_str(include_str!("../../tests/upstream/expected/tabs.json")).expect("answers")
}

/// Numbers ids in the order in which they are first seen, as the script does.
#[derive(Default)]
struct Names {
    ids: Vec<String>,
    numbers: HashMap<String, usize>,
}

impl Names {
    fn name(&mut self, id: &str) -> usize {
        let next = self.ids.len();
        let number = *self.numbers.entry(id.to_owned()).or_insert(next);
        if number == next {
            self.ids.push(id.to_owned());
        }
        number
    }

    fn some(&mut self, id: Option<&String>) -> String {
        id.map_or("-".to_owned(), |id| self.name(id).to_string())
    }

    fn list<'a>(&mut self, ids: impl IntoIterator<Item = &'a String>) -> String {
        let names: Vec<String> = ids
            .into_iter()
            .map(|id| self.name(id).to_string())
            .collect();
        names.join(" ")
    }

    fn tab(&mut self, tab: &Tab) -> String {
        let id = self.name(&tab.id);
        let content = match &tab.content {
            Content::Chat(one) => target_text(one),
            Content::Surface { thread, surface } => format!("{}!{surface}", thread_text(thread)),
            Content::Launcher { id, context } => {
                let context = context.as_ref().map(target_text).unwrap_or_default();
                format!("+{}{context}", self.name(id))
            }
            Content::Page { kind, href, .. } => {
                format!("{}{}", kind.name(), href.as_deref().unwrap_or_default())
            }
        };
        let hold = match &tab.hold {
            Hold::Kept => String::new(),
            Hold::Ghost => "~".to_owned(),
            Hold::GhostOf(thread) => format!("~{}", thread_text(thread)),
        };
        format!("{id}={content}{hold}")
    }

    fn pane(&mut self, pane: &Pane) -> String {
        let id = self.name(&pane.id);
        let tabs: Vec<String> = pane.tabs.iter().map(|tab| self.tab(tab)).collect();
        let active = self.some(pane.active.as_ref());
        format!("{id}:{}({}){active}", pane.size, tabs.join(" "))
    }

    fn layout(&mut self, layout: &Layout) -> String {
        let mut text = String::new();
        for one in &layout.workspaces {
            let mut columns = Vec::new();
            for column in &one.columns {
                let panes: Vec<String> = column.panes.iter().map(|pane| self.pane(pane)).collect();
                let id = self.name(&column.id);
                columns.push(format!("{id}:{}[{}]", column.width, panes.join(" ")));
            }
            let id = self.name(&one.id);
            let camera = one
                .camera
                .map_or("-".to_owned(), |camera| camera.to_string());
            let focused = self.some(one.focused.as_ref());
            text += &format!("{id}:{camera}{{{}}}{focused} ", columns.join(" "));
        }
        text + &self.name(&layout.focused).to_string()
    }

    fn answers(&mut self, before: &Layout, layout: &Layout) -> String {
        let anchor = layout.anchor().map(|at| layout.tab_at(at).id.clone());
        let of = |wanted: &dyn Fn(&str) -> bool| -> Vec<String> {
            let ids = layout.tabs().map(|tab| tab.id.clone());
            ids.filter(|id| wanted(id)).collect()
        };
        let swaps: Vec<String> = { before.swaps(layout).into_iter() }
            .map(|swap| {
                let only = if swap.focus_only { "." } else { "" };
                format!(
                    "{}>{}{only}",
                    target_text(&swap.from),
                    target_text(&swap.to)
                )
            })
            .collect();
        format!(
            "anchor {}, closes {}, ghosts {}, visible {}, gone {}, swaps {}",
            self.some(anchor.as_ref()),
            self.list(&of(&|tab| layout.can_close(tab))),
            self.list(&of(&|tab| layout.shows_ghost(tab))),
            self.list(layout.visible().map(|tab| &tab.id)),
            self.list(&before.closed_in(layout)),
            swaps.join(" "),
        )
    }
}

fn thread_text(thread: &ThreadRef) -> String {
    format!("{}/{}", thread.environment, thread.thread)
}

fn target_text(target: &Target) -> String {
    match target {
        Target::Draft(draft) => format!("d:{draft}"),
        Target::Thread(thread) => thread_text(thread),
    }
}

fn thread(text: &str) -> ThreadRef {
    let (environment, thread) = text.split_once('/').expect("a thread");
    ThreadRef {
        environment: environment.to_owned(),
        thread: thread.to_owned(),
    }
}

fn target(text: &str) -> Target {
    match text.strip_prefix("d:") {
        Some(draft) => Target::Draft(draft.to_owned()),
        None => Target::Thread(thread(text)),
    }
}

fn content(text: &str, ids: Ids) -> Content {
    let parts: Vec<&str> = text.split('|').collect();
    match *parts {
        ["chat", one] => Content::Chat(target(one)),
        ["page", kind, ref href @ ..] => Content::Page {
            kind: { PageKind::ALL.into_iter() }
                .find(|one| one.name() == kind)
                .expect("a page"),
            href: href.first().map(|href| (*href).to_owned()),
            thread: None,
        },
        ["surface", one, surface] => Content::Surface {
            thread: thread(one),
            surface: surface.to_owned(),
        },
        ["launcher", ref context @ ..] => {
            Content::launcher(context.first().map(|context| target(context)), ids)
        }
        _ => panic!("no content {text}"),
    }
}

fn direction(text: &str) -> Direction {
    match text {
        "left" => Direction::Left,
        "right" => Direction::Right,
        "up" => Direction::Up,
        _ => Direction::Down,
    }
}

fn no_room(text: &str) -> NoRoom {
    match text {
        "always-shrink" => NoRoom::Shrink,
        "shrink-then-scroll" => NoRoom::ShrinkThenScroll,
        _ => NoRoom::Scroll,
    }
}

fn companion(text: &str) -> Companion {
    match text {
        "panel" => Companion::Panel,
        _ => Companion::Terminal,
    }
}

fn step(layout: &mut Layout, step: &[Value], names: &Names, ids: Ids) {
    let text = |index: usize| step[index].as_str().expect("text");
    let number = |index: usize| step[index].as_f64().expect("a number");
    let flag = |index: usize| step[index].as_bool().expect("a flag");
    let known = |value: &Value| {
        let index = value.as_u64().expect("an id");
        names.ids[usize::try_from(index).expect("small")].clone()
    };
    let id = |index: usize| known(&step[index]);
    let all = |index: usize| -> Vec<String> {
        let list = step[index].as_array().expect("ids");
        list.iter().map(known).collect()
    };
    let to = |index: usize| -> Placement {
        let to = step[index].as_array().expect("a destination");
        let index = |value: &Value| value.as_u64().and_then(|index| usize::try_from(index).ok());
        Placement::At(match to[0].as_str().expect("a kind") {
            "pane" => Destination::Pane {
                pane: known(&to[1]),
                index: index(&to[2]),
            },
            "split" => Destination::Split {
                pane: known(&to[1]),
                side: direction(to[2].as_str().expect("a side")),
                exact: to[3] == true,
            },
            "column" => Destination::Column {
                workspace: known(&to[1]),
                index: index(&to[2]).expect("an index"),
            },
            _ => return Placement::After(known(&to[1])),
        })
    };
    let there = |index: usize| match to(index) {
        Placement::At(to) => to,
        Placement::After(_) => panic!("no destination"),
    };
    match text(0) {
        "open" => {
            let open = match text(2) {
                "active-pane" => Open::InPane,
                "new-column" => Open::NewColumn,
                _ => Open::SplitDown,
            };
            let at = match text(3) {
                "end" => NewTabAt::End,
                _ => NewTabAt::AfterCurrent,
            };
            let content = content(text(1), ids);
            layout.open(content, open, at, ids);
        }
        "show" => {
            let content = content(text(1), ids);
            layout.show(content, ids);
        }
        "kept" => {
            let content = content(text(1), ids);
            layout.open_kept(content, ids);
        }
        "child" => {
            layout.open_child(&thread(text(1)), target(text(2)), ids);
        }
        "replace" => {
            let content = content(text(2), ids);
            layout.replace(&id(1), content, flag(3), ids);
        }
        "keep" => layout.keep(&id(1)),
        "close" => layout.close(&id(1), ids),
        "closeAll" => layout.close_all(&all(1), ids),
        "closeThread" => {
            let one = thread(text(1));
            let is_its = |tab: &Tab| match &tab.content {
                Content::Chat(Target::Thread(of)) | Content::Surface { thread: of, .. } => {
                    *of == one
                }
                _ => false,
            };
            layout.close_where(is_its, ids);
        }
        "focusTab" => layout.focus_tab(&id(1), ids),
        "focusPane" => layout.focus_pane(&id(1), ids),
        "adjacent" => layout.focus_adjacent(number(1) < 0.0, ids),
        "direction" => layout.focus_direction(direction(text(1)), ids),
        "edge" => layout.focus_edge(text(1) == "last", ids),
        "moveFocused" => layout.move_focused(direction(text(1)), ids),
        "pull" => layout.pull(text(1) == "right", ids),
        "move" => layout.move_tab(&id(1), &there(2), ids),
        "moveAll" => layout.move_tabs(&all(1), &there(2), ids),
        "place" => {
            let content = content(text(1), ids);
            layout.place(content, &there(2), ids);
        }
        "placeTabs" => {
            let contents = step[1].as_array().expect("contents").iter();
            let tabs: Vec<Tab> = contents
                .map(|one| {
                    let content = content(one.as_str().expect("content"), ids);
                    Tab::new(content, ids)
                })
                .collect();
            let last = tabs.last().map(|tab| tab.id.clone());
            let active = last.filter(|_| !step[3].is_null());
            layout.place_tabs(tabs, &to(2), active.as_deref(), flag(4), ids);
        }
        "column" => layout.resize_column(&id(1), number(2)),
        "drag" => layout.drag_edge(&id(1), number(2), no_room(text(3)), number(4), number(5)),
        "cycle" => layout.cycle_width(&id(1)),
        "pane" => layout.resize_pane(&id(1), number(2)),
        "share" => {
            let (kind, mode) = (companion(text(3)), no_room(text(5)));
            layout.share(&id(1), &id(2), kind, number(4), mode, number(6));
        }
        "reload" => *layout = Layout::read(&layout.json(), ids),
        other => panic!("no step {other}"),
    }
}

fn drawn(layout: &Layout, step: &[Value], names: &mut Names) -> String {
    let window = step[1].as_f64().expect("a width");
    let mode = no_room(step[2].as_str().expect("a mode"));
    let slots = layout.workspace().slots(window, mode);
    let flag = u8::from;
    let each: Vec<String> = { slots.slots.iter() }
        .map(|slot| {
            let Rect {
                left,
                top,
                width,
                height,
            } = slot.rect;
            let sides =
                [slot.left, slot.right, slot.above, slot.below].map(|side| flag(side).to_string());
            let pane = names.name(&slot.pane);
            format!("{pane} {left} {top} {width} {height} {}", sides.concat())
        })
        .collect();
    let id = |index: usize| {
        let index = step[index].as_u64().expect("an id");
        names.ids[usize::try_from(index).expect("small")].clone()
    };
    let shares = [Companion::Panel, Companion::Terminal].map(|kind| {
        let share = layout.share_of(&id(3), &id(4), kind, mode);
        share.map_or("-".to_owned(), |share| share.to_string())
    });
    let each = each.join(", ");
    let (width, fits, unit) = (slots.width, slots.fits, slots.unit);
    format!("{each}; {width} {fits} {unit}; {}", shares.join(" "))
}

#[test]
fn every_walk_through_the_web_apps_layouts_is_the_same_here() {
    let answers = answers();
    let mut kinds: HashMap<String, usize> = HashMap::new();
    for (number, walk) in answers["walks"]
        .as_array()
        .expect("walks")
        .iter()
        .enumerate()
    {
        let mut count = 0;
        let mut new = |kind: &str| {
            count += 1;
            format!("{kind}:{count}")
        };
        let mut names = Names::default();
        let mut layout = Layout::new(&mut new);
        let mut before = layout.clone();
        for (index, one) in walk.as_array().expect("steps").iter().enumerate() {
            let asked = one[0].as_array().expect("a step");
            let place = format!("walk {number}, step {index}: {}", one[0]);
            let kind = asked[0].as_str().expect("a kind");
            *kinds.entry(kind.to_owned()).or_default() += 1;
            let said = if kind == "arrange" {
                let window = asked[1].as_f64().expect("a width");
                let mode = no_room(asked[2].as_str().expect("a mode"));
                layout.arrange(&before, window, mode);
                let text = names.layout(&layout);
                (text, drawn(&layout, asked, &mut names))
            } else {
                if kind != "new" {
                    before = layout.clone();
                    step(&mut layout, asked, &names, &mut new);
                }
                (names.layout(&layout), names.answers(&before, &layout))
            };
            assert_eq!(said.0, one[1].as_str().expect("a layout"), "{place}");
            assert_eq!(said.1, one[2].as_str().expect("answers"), "{place}");
        }
    }
    // Every kind of change was among them.
    assert!(
        kinds.len() == 28 && kinds.values().all(|count| *count >= 5),
        "{kinds:?}"
    );
}

#[test]
fn a_saved_layout_is_read_as_the_web_app_reads_it() {
    /// Whole numbers are written alike in both.
    fn plain(value: &mut Value) {
        match value {
            Value::Number(number) => *value = number.as_f64().into(),
            Value::Array(list) => list.iter_mut().for_each(plain),
            Value::Object(fields) => fields.values_mut().for_each(plain),
            _ => {}
        }
    }
    let answers = answers();
    for case in answers["saved"].as_array().expect("cases") {
        let mut read = Layout::read(&case[0], &mut |kind| kind.to_owned()).json();
        let mut expected = case[1].clone();
        plain(&mut read);
        plain(&mut expected);
        assert_eq!(read, expected, "{}", case[0]);
    }
}

#[test]
fn what_is_chosen_on_a_page_is_read_from_its_address() {
    let chosen = [
        ("repository", Value::from("Harbour/Lighthouse & more")),
        ("number", Value::from(44)),
        ("key", Value::from("12")),
        ("view", Value::Null),
        ("file", Value::from("")),
    ];
    let page = Content::page(PageKind::PullRequests, &chosen);
    let Content::Page { href, .. } = &page else {
        panic!("a page");
    };
    assert_eq!(
        href.as_deref(),
        Some("/pull-requests?repository=Harbour%2FLighthouse+%26+more&number=44&key=%2212%22")
    );
    let read = page.chosen();
    let read: Vec<_> = { read.iter() }
        .map(|(name, value)| (&**name, &**value))
        .collect();
    let wanted = [
        ("repository", "Harbour/Lighthouse & more"),
        ("number", "44"),
        ("key", "12"),
    ];
    assert_eq!(read, wanted);
    let read = Content::read(&page.json(), &mut |kind| kind.to_owned());
    assert_eq!(read, Some(page));
    let alone = Content::page(PageKind::Issues, &[]);
    assert_eq!(
        alone,
        Content::Page {
            kind: PageKind::Issues,
            href: None,
            thread: None,
        }
    );
    assert_eq!(alone.chosen(), Vec::new());
}

/// The web app starts anew then; here the other tabs stay.
#[test]
fn a_tab_of_an_unknown_kind_takes_none_of_the_others_along() {
    let ids: Ids = &mut |kind| format!("{kind}:new");
    let pane = |id: &str, tabs: Value, active: &str| {
        let pane = json!({"id": id, "tabs": tabs, "activeTabId": active, "size": 1});
        json!({"id": format!("column:{id}"), "panes": [pane], "width": 1})
    };
    let issues = json!({"id": "tab:issues", "content": {"kind": "issues"}});
    let later = |id: &str| json!({"id": id, "content": {"kind": "calendar", "month": 3}});
    let layout = |columns: Vec<Value>| {
        json!({"focusedWorkspaceId": "one", "workspaces": [{
            "id": "one", "name": null, "columns": columns, "focusedPaneId": "right",
            "cameraWidth": null
        }]})
    };
    let left = pane("left", json!([issues, later("tab:later")]), "tab:later");
    let right = pane("right", json!([later("tab:last")]), "tab:last");
    let read = Layout::read(&layout(vec![left, right.clone()]), ids);
    let shown: Vec<_> = read.tabs().map(|tab| tab.content.is_launcher()).collect();
    // A pane that lost all its tabs has a new one.
    assert_eq!(shown, [false, true]);
    let left = &read.workspaces[0].columns[0].panes[0];
    assert_eq!(left.active.as_deref(), Some("tab:issues"));
    // Where none can be read there is a new one.
    let read = Layout::read(&layout(vec![right]), ids);
    assert_eq!(read.tabs().count(), 1);
    assert!(read.tabs().all(|tab| tab.content.is_launcher()));
}

#[test]
fn a_chat_that_takes_the_place_of_a_page_says_which_stood_behind_it() {
    let mut count = 0;
    let mut new = |kind: &str| {
        count += 1;
        format!("{kind}:{count}")
    };
    let mut layout = Layout::new(&mut new);
    let chat = |id: &str| Content::Chat(target(&format!("e/{id}")));
    let page = || Content::page(PageKind::Issues, &[]);
    layout.show(chat("a"), &mut new);
    let before = layout.clone();
    layout.open(page(), Open::InPane, NewTabAt::AfterCurrent, &mut new);
    assert_eq!(before.arrivals(&layout), []);

    // The ghost behind the page is gone afterwards.
    let before = layout.clone();
    layout.show(chat("b"), &mut new);
    let arrival = |behind: &[&str], to: &str| Arrival {
        behind: { behind.iter() }
            .map(|id| target(&format!("e/{id}")))
            .collect(),
        to: target(&format!("e/{to}")),
    };
    assert_eq!(before.swaps(&layout), []);
    assert_eq!(before.arrivals(&layout), [arrival(&["a"], "b")]);

    // From chat to chat it is a swap, as in the web app.
    let before = layout.clone();
    layout.show(chat("c"), &mut new);
    assert_eq!(before.swaps(&layout).len(), 1);
    assert_eq!(before.arrivals(&layout), []);

    // Back to the one that stood there: nothing goes, its own come back.
    layout.open(page(), Open::InPane, NewTabAt::AfterCurrent, &mut new);
    let before = layout.clone();
    layout.show(chat("c"), &mut new);
    assert_eq!(before.arrivals(&layout), [arrival(&[], "c")]);
}
