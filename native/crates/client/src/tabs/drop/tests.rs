//! Replays the web app's own answers to drags and to clicks that choose several tabs
//! (`tests/upstream/tabs-drag.mjs`).

use std::collections::BTreeMap;

use serde_json::Value;

use super::*;

fn answers(of: &str) -> Vec<Value> {
    let text = include_str!("../../../tests/upstream/expected/tabs-drag.json");
    let mut answers: Value = serde_json::from_str(text).expect("answers");
    serde_json::from_value(answers[of].take()).expect("a list")
}

fn read(value: &Value) -> Layout {
    let layout = Layout::read(value, &mut |kind| format!("{kind}:unexpected"));
    let first = value["focusedWorkspaceId"].as_str();
    assert_eq!(first, Some(&*layout.focused), "read as it was written");
    layout
}

fn text(value: &Value) -> String {
    value.as_str().expect("text").to_owned()
}

fn list(value: &Value) -> &[Value] {
    value.as_array().expect("a list")
}

fn number(value: &Value) -> f64 {
    value.as_f64().expect("a number")
}

fn frame(value: &Value) -> Frame {
    Frame {
        left: number(&value[0]),
        top: number(&value[1]),
        right: number(&value[2]),
        bottom: number(&value[3]),
    }
}

fn pane(value: &Value) -> PaneFrame {
    let tab = |tab: &Value| (text(&tab[0]), frame(&tab[1]));
    PaneFrame {
        pane: text(&value[0]),
        frame: frame(&value[1]),
        head: 48.0,
        tabs: list(&value[2]).iter().map(tab).collect(),
    }
}

fn content(value: &Value) -> Content {
    match value["kind"].as_str() {
        Some("chat") => {
            let thread = &value["target"]["threadRef"];
            Content::Chat(Target::Thread(ThreadRef {
                environment: text(&thread["environmentId"]),
                thread: text(&thread["threadId"]),
            }))
        }
        Some("launcher") => Content::Launcher {
            id: text(&value["id"]),
            context: None,
        },
        _ => panic!("no content {value}"),
    }
}

fn drop_text(drop: Option<&Drop>) -> String {
    match drop {
        None => "-".to_owned(),
        Some(Drop::Edge(edge)) => format!("{edge:?}").to_lowercase(),
        Some(Drop::Side { pane, side }) => format!("{pane} {}", format!("{side:?}").to_lowercase()),
        Some(Drop::Into { pane, index }) => {
            let index = index.map_or("null".to_owned(), |index| index.to_string());
            format!("{pane} {index}")
        }
    }
}

/// Without the ids of panes and columns, which a drop makes new.
fn shape(layout: &Layout) -> String {
    let workspace = layout.workspace();
    let pane = |one: &Pane| {
        let focused = Some(&one.id) == workspace.focused.as_ref();
        let tabs: Vec<String> = { one.tabs.iter() }
            .map(|tab| {
                format!(
                    "{}{}",
                    tab.content.key(),
                    if tab.is_ghost() { "~" } else { "" }
                )
            })
            .collect();
        let shown = one.active.as_ref().and_then(|tab| one.index_of(tab));
        let shown = shown.map_or("-1".to_owned(), |index| index.to_string());
        let star = if focused { "*" } else { "" };
        format!("{star}{:.6}({}){shown}", one.size, tabs.join(" "))
    };
    let column = |one: &Column| {
        let panes: Vec<String> = one.panes.iter().map(pane).collect();
        format!("{:.6}[{}]", one.width, panes.join(" "))
    };
    let columns: Vec<String> = workspace.columns.iter().map(column).collect();
    columns.join(" ")
}

#[test]
fn every_drag_lands_where_the_web_app_puts_it() {
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for (number_of, drag) in answers("drags").iter().enumerate() {
        let layout = read(&drag["layout"]);
        let panes: Vec<PaneFrame> = list(&drag["panes"]).iter().map(pane).collect();
        let all = frame(&drag["strip"]);
        let what = &drag["what"];
        let tabs: Vec<String> = { what["tabs"].as_array() }
            .map(|tabs| tabs.iter().map(text).collect())
            .unwrap_or_default();
        let content = tabs.is_empty().then(|| content(&what["content"]));
        let dragged = match &content {
            Some(content) => Dragged::Content(content),
            None => Dragged::Tabs(&tabs),
        };
        for step in list(&drag["steps"]) {
            let place = format!("drag {number_of}: {step}");
            let (x, y) = (number(&step[0]), number(&step[1]));
            let drop = under(x, y, &panes, all, dragged);
            assert_eq!(drop_text(drop.as_ref()), text(&step[2]), "{place}");
            let useful = drop
                .as_ref()
                .is_some_and(|drop| layout.is_useful(dragged, drop));
            assert_eq!(Value::Bool(useful), step[3], "{place}");
            let mut after = layout.clone();
            let mut count = 0;
            let ids = &mut |kind: &str| {
                count += 1;
                format!("{kind}:new{count}")
            };
            if let Some(drop) = &drop {
                after.drop(dragged, drop, ids);
            }
            if useful {
                assert_eq!(shape(&after), text(&step[4]), "{place}");
            } else {
                assert_eq!(after, layout, "{place}");
            }
            let kind = drop_text(drop.as_ref());
            let kind = kind.rsplit(' ').next().unwrap_or_default();
            *kinds.entry(format!("{kind} {useful}")).or_default() += 1;
        }
    }
    for kind in ["left", "right", "up", "down", "0", "1"] {
        for useful in [true, false] {
            assert!(kinds.contains_key(&format!("{kind} {useful}")), "{kinds:?}");
        }
    }
}

#[test]
fn clicks_choose_the_tabs_the_web_app_chooses() {
    let mut chosen = 0;
    for (number, walk) in answers("picks").iter().enumerate() {
        let mut layout = read(&walk["layout"]);
        let mut picked = Picked::default();
        let mut count = 0;
        let ids = &mut |kind: &str| {
            count += 1;
            format!("{kind}:new{count}")
        };
        for (index, step) in list(&walk["steps"]).iter().enumerate() {
            let tab = text(&step[1]);
            let how = text(&step[0]);
            // The script can name what an earlier close made new, which has another id here.
            let Some(at) = layout.find_tab(&tab) else {
                break;
            };
            let pane = layout.pane_at(at).id.clone();
            let before = layout.clone();
            match how.as_str() {
                "show" => layout.focus_tab(&tab, ids),
                "close" => layout.close(&tab, ids),
                _ => layout.focus_pane(&pane, ids),
            }
            picked.follow(&before, &layout);
            match how.as_str() {
                "shift" => picked.range(&layout, &tab),
                "meta" => picked.toggle(&layout, &tab),
                _ => {}
            }
            let now = picked.tabs(&layout);
            assert_eq!(
                now.join(" "),
                text(&step[2]),
                "walk {number}, {index}: {step}"
            );
            assert_eq!(picked.is_empty(), now.is_empty());
            chosen += usize::from(!now.is_empty());
        }
    }
    assert!(chosen > 100, "{chosen}");
}
