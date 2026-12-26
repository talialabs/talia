//! Against what the web app's own code answered (`tests/upstream/machines_map.mjs`).

use serde_json::{Value, json};

use super::*;

const NOW: &str = "2026-11-19T12:00:00.000Z";

fn text(value: &Value) -> String {
    value.as_str().expect("words").to_owned()
}

fn machine(one: &Value) -> Machine {
    let outgoing = &one["outgoing"];
    Machine {
        environment_id: text(&one["id"]),
        label: text(&one["label"]),
        phase: match one["phase"].as_str() {
            _ if one["enabled"] == json!(false) => Phase::Off,
            Some("connected") => Phase::Connected,
            Some("connecting") => Phase::Connecting,
            Some("reconnecting") => Phase::Reconnecting,
            Some("offline") => Phase::Offline,
            other => panic!("no phase {other:?}"),
        },
        routes: { one["routes"].as_array().expect("ways").iter() }
            .map(text)
            .collect(),
        active: one["active"].as_str().map(str::to_owned),
        outgoing: match outgoing["state"].as_str() {
            Some("loaded") => Outgoing::Loaded(
                serde_json::from_value(outgoing["links"].clone()).expect("the links"),
            ),
            Some("loading") => Outgoing::Loading,
            Some("error") => Outgoing::Failed("No.".to_owned()),
            Some("off") => Outgoing::Off,
            Some("unknown") => Outgoing::Unknown,
            other => panic!("no list {other:?}"),
        },
    }
}

fn recorded() -> Vec<(Value, Graph)> {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../tests/upstream/expected/machines_map.json"
    ))
    .expect("the recording");
    let now = crate::time::millis(NOW).expect("a time");
    { cases.into_iter() }
        .map(|case| {
            let machines = case["machines"].as_array().expect("machines");
            let machines: Vec<Machine> = machines.iter().map(machine).collect();
            let graph = Graph::new("This device", &machines, now);
            (case, graph)
        })
        .collect()
}

#[test]
fn the_links_that_are_offered_are_the_web_apps() {
    let cases: Vec<Value> = serde_json::from_str(include_str!(
        "../../tests/upstream/expected/machines_map_offers.json"
    ))
    .expect("the recording");
    let now = crate::time::millis(NOW).expect("a time");
    let (mut offered, mut back, mut several) = (0, 0, 0);
    for case in cases {
        let name = &case["name"];
        let machines = case["machines"].as_array().expect("machines");
        let machines: Vec<Machine> = machines.iter().map(machine).collect();
        let graph = Graph::new("This device", &machines, now);
        for one in case["offers"].as_array().expect("offers") {
            let (source, target) = (text(&one[0]), text(&one[1]));
            let offer = graph.link_offer(&source, &target);
            offered += usize::from(offer.is_some());
            let told = offer.map(|offer| match offer.to {
                To::Saved => json!({"renews": offer.renews, "saved": true}),
                To::Address { address, named } => {
                    json!({"renews": offer.renews, "address": address, "named": named})
                }
            });
            assert_eq!(json!(told), one[2], "{name}: {source} to {target}");
        }
        let folded = stacks(&graph, &BTreeSet::new());
        for one in case["actions"].as_array().expect("actions") {
            let picked = one[1]
                .as_array()
                .expect("machines")
                .iter()
                .map(text)
                .collect();
            let action = graph.link_action(&folded, &picked, &text(&one[0]), one[2].as_str());
            several += usize::from(matches!(action, Some(Action::Several(_))));
            let sorted = |mut ids: Vec<String>| {
                ids.sort();
                ids
            };
            let told = action.map(|action| match action {
                Action::Several(ids) => json!(["several", sorted(ids)]),
                Action::NeedCodes(ids) => json!(["codes", sorted(ids)]),
                Action::One(to) => json!(["one", to.map(|(_, offer)| offer.renews)]),
            });
            assert_eq!(json!(told), one[3], "{name}: {one}");
        }
        let edges = graph.links.iter();
        let told: Vec<&str> = edges
            .filter(|one| graph.link_back_offered(one))
            .map(|one| one.id.as_str())
            .collect();
        back += told.len();
        assert_eq!(json!(told), case["back"], "{name}");
    }
    assert!(
        offered > 100 && back > 10 && several > 100,
        "{offered} {back} {several}"
    );
}

#[test]
fn the_machines_and_what_joins_them_are_the_web_apps() {
    for (case, graph) in recorded() {
        let name = &case["name"];
        let nodes: Vec<Value> = { graph.nodes.iter() }
            .map(|one| {
                let kind = match one.kind {
                    Kind::Client => "client",
                    Kind::Saved { .. } => "environment",
                    Kind::Target { .. } => "target",
                };
                json!([kind, one.id, one.label])
            })
            .collect();
        assert_eq!(json!(nodes), case["nodes"], "{name}");
        let routes: Vec<Value> = { graph.routes.iter() }
            .map(|one| {
                let state = match one.state {
                    RouteState::InUse => "in-use",
                    RouteState::Standby => "standby",
                    RouteState::Trying => "trying",
                    RouteState::Down => "down",
                    RouteState::Idle => "idle",
                };
                json!([one.id, state])
            })
            .collect();
        assert_eq!(json!(routes), case["routes"], "{name}");
        let pairs = graph.two_way();
        let links: Vec<Value> = { graph.links.iter() }
            .map(|one| {
                let health = match one.health {
                    Health::Reachable(_) => "reachable",
                    Health::Unreachable(_) => "unreachable",
                    Health::Failing(_) => "failing",
                    Health::Expired => "expired",
                };
                let drawn = pairs.get(one.id.as_str()).map_or(one, |pair| pair.0);
                json!([one.id, health, drawn.id])
            })
            .collect();
        assert_eq!(json!(links), case["links"], "{name}");
        let Summary {
            machines,
            links,
            loading,
        } = graph.summary();
        let summary = json!({"machines": machines, "links": links, "loading": loading});
        assert_eq!(summary, case["summary"], "{name}");
    }
}

#[test]
fn what_is_drawn_as_one_and_what_belongs_together_are_the_web_apps() {
    for (case, graph) in recorded() {
        let name = &case["name"];
        let stacks = stacks(&graph, &BTreeSet::new());
        let told: Vec<Value> = { stacks.iter() }
            .map(|one| {
                let (kind, sources) = match &one.kind {
                    StackKind::Targets(sources) => ("targets", sources.as_slice()),
                    StackKind::Folded(_) => ("environments", [].as_slice()),
                };
                let sources: Vec<Value> = { sources.iter() }
                    .map(|one| json!({"sourceId": one.id, "access": one.access}))
                    .collect();
                json!({
                    "id": one.id,
                    "kind": kind,
                    "sources": sources,
                    "memberIds": one.members,
                    "edgeIds": one.edges,
                    "reachable": one.reachable,
                    "firstLabel": one.first,
                    "lastLabel": one.last,
                    "shownIds": one.shown(),
                })
            })
            .collect();
        assert_eq!(json!(told), case["stacks"], "{name}");
        for one in case["around"].as_array().expect("what was looked at") {
            let id = text(&one["focus"]["id"]);
            let focus = match one["focus"]["kind"].as_str() {
                Some("node") => Focus::Node(id),
                Some("edge") => Focus::Edge(id),
                _ => Focus::Stack(id),
            };
            let found = around(&graph, &stacks, &focus);
            let found = json!({
                "focus": one["focus"],
                "nodes": found.nodes,
                "edges": found.edges,
            });
            assert_eq!(found, *one, "{name}");
        }
    }
}

fn rect(one: &Rect) -> Value {
    json!({"x": one.x, "y": one.y, "width": one.width, "height": one.height})
}

fn arrow(one: &Arrow) -> Value {
    json!({"x": one.x, "y": one.y, "dir": 1.0})
}

fn told(layout: &Layout) -> Value {
    let nodes: BTreeMap<&String, Value> = { layout.nodes.iter() }
        .map(|one| (one.0, rect(one.1)))
        .collect();
    let stacks: BTreeMap<&String, Value> = { layout.stacks.iter() }
        .map(|(id, one)| {
            let lines: Vec<Value> = { one.lines.iter() }
                .map(|one| {
                    let arrow = one.arrow.map(|at| json!({"x": at.x, "y": at.y}));
                    json!({
                        "sourceId": one.source, "access": one.access, "d": one.d, "arrow": arrow,
                    })
                })
                .collect();
            let told = json!({
                "rect": rect(&one.rect),
                "face": rect(&one.face),
                "lines": lines,
                "tray": one.tray.as_ref().map(rect),
                "more": one.more.as_ref().map(rect),
            });
            (id, told)
        })
        .collect();
    let routes: BTreeMap<&String, Value> = { layout.routes.iter() }
        .map(|(id, one)| (id, json!({"d": one.d, "pill": rect(&one.pill)})))
        .collect();
    let links: BTreeMap<&String, Value> = { layout.links.iter() }
        .map(|(id, one)| {
            let two_way = one.two_way.as_ref().map(|one| {
                json!({
                    "backArrow": arrow(&one.back_arrow), "forward": one.forward, "back": one.back,
                })
            });
            let badge = one.badge.map(|one| {
                let mut told = rect(&one.rect);
                told["side"] = json!(if one.right { 1.0 } else { -1.0 });
                told["onDemand"] = json!(one.on_demand);
                told
            });
            let told = json!({
                "d": one.d, "arrow": arrow(&one.arrow), "twoWay": two_way, "badge": badge,
            });
            (id, told)
        })
        .collect();
    let columns: Vec<Value> = { layout.columns.iter() }
        .map(|(id, x)| {
            let id = match id {
                Column::Client => "client",
                Column::Machines => "environments",
                Column::Targets => "targets",
            };
            json!({"id": id, "x": x})
        })
        .collect();
    json!({
        "nodes": nodes,
        "stacks": stacks,
        "routes": routes,
        "links": links,
        "columns": columns,
        "size": [layout.width, layout.height],
    })
}

/// Every number as one with a fraction, as the recording has whole ones too.
fn numbers(value: &Value) -> Value {
    match value {
        Value::Number(one) => json!(one.as_f64()),
        Value::Array(all) => all.iter().map(numbers).collect(),
        Value::Object(all) => { all.iter() }
            .map(|one| (one.0.clone(), numbers(one.1)))
            .collect(),
        other => other.clone(),
    }
}

#[test]
fn everything_stands_where_the_web_app_puts_it() {
    let mut open_ones = 0;
    for (case, graph) in recorded() {
        let closed = stacks(&graph, &BTreeSet::new());
        let all = closed.iter().map(|one| one.id.clone()).collect();
        let open = stacks(&graph, &all);
        for one in case["layouts"].as_array().expect("the layouts") {
            let opened = one["open"] == json!(true);
            open_ones += usize::from(opened);
            let stacks = if opened { &open } else { &closed };
            let width = one["canvas"].as_f64();
            let name = format!("{} at {width:?}, open: {opened}", case["name"]);
            let found = layout(&graph, stacks, width);
            let told = told(&found);
            for part in ["columns", "nodes", "stacks", "routes", "links", "size"] {
                assert_eq!(told[part], numbers(&one[part]), "{part} of {name}");
            }
            let canvas = width.unwrap_or(900.0);
            let height = canvas_height(&found, canvas, 180.0, 840.0);
            let View { x, y, scale } = fit(&found, canvas, height);
            let place = json!({"wanted": height, "fit": {"scale": scale, "x": x, "y": y}});
            assert_eq!(place, numbers(&one["height"]), "the place of {name}");
        }
    }
    assert!(open_ones > 0);
}

#[test]
fn names_are_in_the_order_of_the_web_app() {
    let told: Value = serde_json::from_str(include_str!(
        "../../tests/upstream/expected/machines_map_names.json"
    ))
    .expect("the recording");
    let words = |part: &str| -> Vec<String> {
        { told[part].as_array().expect("names").iter() }
            .map(text)
            .collect()
    };
    let mut names = words("given");
    names.sort_by(|left, right| by_name(left, right));
    assert_eq!(names, words("sorted"));
}

#[test]
fn the_ways_to_a_machine_have_the_names_of_the_web_app() {
    let told: Vec<(String, String)> = serde_json::from_str(include_str!(
        "../../tests/upstream/expected/machines_map_ways.json"
    ))
    .expect("the recording");
    for (origin, kind) in told {
        let named = match kind.as_str() {
            "loopback" => "This device",
            "lan" => "LAN",
            "tailnet" => "Tailscale",
            "vpn" => "VPN",
            _ => "Public",
        };
        assert_eq!(way(&origin), named, "{origin}");
    }
}

#[test]
fn the_width_of_a_layout_goes_in_steps() {
    assert_eq!(layout_width(655.0).total_cmp(&640.0), Ordering::Equal);
    assert_eq!(layout_width(656.0).total_cmp(&656.0), Ordering::Equal);
}

#[test]
fn a_map_moved_by_hand_stays_where_the_web_app_keeps_it() {
    let moves: Vec<Value> = serde_json::from_str(include_str!(
        "../../tests/upstream/expected/machines_map_moves.json"
    ))
    .expect("the recording");
    let view = |one: &View| json!({"scale": one.scale, "x": one.x, "y": one.y});
    let told = |held: &Option<moves::Held>| match held {
        None => Value::Null,
        Some(one) => json!({"view": view(&one.view), "height": one.height}),
    };
    let mut stacks_seen = 0;
    for (at, ((case, graph), moved)) in recorded().into_iter().zip(&moves).enumerate() {
        assert_eq!(case["name"], moved["name"]);
        for one in moved["found"].as_array().expect("searches") {
            let typed = text(&one[0]);
            let found = moves::search(&graph, &typed).unwrap_or_default();
            assert_eq!(json!(found), one[1], "{typed:?} in {}", case["name"]);
        }
        for one in moved["seen"].as_array().expect("stacks") {
            stacks_seen += 1;
            let width = one["width"].as_f64().expect("a width");
            let id = text(&one["stack"]);
            let name = format!("{id} of {} at {width}", case["name"]);
            let closed = stacks(&graph, &BTreeSet::new());
            let open = stacks(&graph, &BTreeSet::from([id.clone()]));
            let small = layout(&graph, &closed, Some(width));
            let large = layout(&graph, &open, Some(width));
            let height = canvas_height(&small, width, 180.0, 840.0);
            let whole = fit(&small, width, height);
            let factor = [0.1, 0.8, 1.25, 9.0][at % 4];
            let zoomed = moves::zoom(whole, factor, Place { x: 120.0, y: 60.0 }, whole.scale);
            assert_eq!(view(&zoomed), numbers(&one["zoomed"]), "{name}");
            let place = |face: Rect| Place {
                x: face.x,
                y: face.y,
            };
            let by_hand = moves::Held {
                shape: "closed".to_owned(),
                view: zoomed,
                height,
                undo: None,
            };
            for (held, run) in [None, Some(by_hand)]
                .into_iter()
                .zip(one["runs"].as_array().expect("runs"))
            {
                let before = moves::Before {
                    shape: "closed".to_owned(),
                    view: held.as_ref().map_or(whole, |one| one.view),
                    held,
                    width,
                    height,
                    face: place(small.stacks[&id].face),
                };
                let bounds = (180.0, 840.0);
                let after = &large.stacks[&id];
                let opened = moves::anchor("open".to_owned(), before, after, &large, bounds);
                assert_eq!(told(&opened), numbers(&run["opened"]), "{name}");
                let opened = opened.expect("a view");
                let back = |held: moves::Held| {
                    let before = moves::Before {
                        shape: "open".to_owned(),
                        view: held.view,
                        width,
                        height: held.height,
                        held: Some(held),
                        face: place(large.stacks[&id].face),
                    };
                    let after = &small.stacks[&id];
                    moves::anchor("closed".to_owned(), before, after, &small, bounds)
                };
                assert_eq!(
                    told(&back(opened.clone())),
                    numbers(&run["closed"]),
                    "{name}"
                );
                let moved = moves::Held {
                    undo: None,
                    ..opened
                };
                assert_eq!(told(&back(moved)), numbers(&run["moved"]), "{name}");
            }
        }
    }
    assert!(stacks_seen >= 10, "{stacks_seen}");
}
