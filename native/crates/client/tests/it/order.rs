//! Moving a thread in the Active list, against what the web app's own code writes for the same move
//! (`tests/upstream/order.mjs`).

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::shell::across::{Placed, merged};
use talia_native_client::shell::order::{
    Held, KeyWrite, Spot, Step, Told, between, drop_at, implied, move_to, spread,
};
use talia_native_client::shell::{Section, ShellView, ThreadRow};
use talia_native_client::time::millis;

use crate::merged::{named, view};

fn answers() -> Value {
    serde_json::from_str(include_str!("../upstream/expected/order.json")).expect("the answers")
}

#[test]
fn the_keys_are_the_web_apps() {
    let keys = &answers()["keys"];
    for case in keys["between"].as_array().expect("cases") {
        let (before, after) = (case[0].as_str(), case[1].as_str());
        assert_eq!(
            json!(between(before, after)),
            case[2],
            "{before:?} {after:?}"
        );
    }
    for case in keys["spread"].as_array().expect("cases") {
        let count = usize::try_from(case[0].as_u64().expect("a count")).expect("small");
        assert_eq!(json!(spread(count)), case[1], "{count}");
    }
    for case in keys["implied"].as_array().expect("cases") {
        let at = case[0].as_i64().expect("a time");
        assert_eq!(json!(implied(at)), case[1], "{at}");
    }
}

/// The servers of a world, each as this app holds its list.
fn views(servers: &Value, now: &str) -> BTreeMap<String, ShellView> {
    servers
        .as_object()
        .expect("servers")
        .iter()
        .map(|(server, threads)| (server.clone(), view(threads, now)))
        .collect()
}

/// The list as the screen of a world shows it, narrowed as that is.
fn shown<'a>(views: &'a BTreeMap<String, ShellView>, world: &Value) -> Vec<Placed<'a>> {
    let scope: Option<Vec<&str>> = world["scope"]
        .as_array()
        .map(|scope| scope.iter().filter_map(Value::as_str).collect());
    merged(
        views
            .iter()
            .map(|(server, view)| (server.as_str(), view.threads.as_slice())),
        |server, row| {
            let key = format!("{server}:{}", row.project_id);
            scope.as_ref().is_none_or(|it| it.contains(&key.as_str()))
        },
    )
}

fn active<'a>(listed: &[Placed<'a>]) -> Vec<Placed<'a>> {
    listed
        .iter()
        .filter(|it| it.row.section == Section::Active && !it.row.pinned)
        .copied()
        .collect()
}

/// The writes of the move of `name` to place `to`.
fn planned(
    views: &BTreeMap<String, ShellView>,
    world: &Value,
    name: &str,
    to: usize,
    now: &str,
) -> Option<Vec<KeyWrite>> {
    let listed = shown(views, world);
    let moved = *listed.iter().find(|it| named(it) == name).expect("listed");
    let away = |server: &str| {
        world["writable"]
            .as_array()
            .is_some_and(|told| !told.iter().any(|it| it == server))
    };
    move_to(
        &active(&listed),
        views
            .iter()
            .map(|(server, view)| (server.as_str(), view.threads.as_slice())),
        moved,
        to,
        |server| !away(server),
        millis(now).expect("a time"),
    )
}

#[test]
fn every_move_writes_what_the_web_app_writes() {
    let answers = answers();
    let now = answers["now"].as_str().expect("a time");
    for world in answers["worlds"].as_array().expect("worlds") {
        let name = world["name"].as_str().expect("a name");
        let views = views(&world["servers"], now);
        let order: Vec<String> = active(&shown(&views, world)).iter().map(named).collect();
        assert_eq!(json!(order), world["expected"]["active"], "{name}");
        for case in world["expected"]["moves"].as_array().expect("moves") {
            let moved = case[0].as_str().expect("a thread");
            let to = usize::try_from(case[1].as_u64().expect("a place")).expect("small");
            let writes = planned(&views, world, moved, to, now).map(|writes| {
                writes
                    .into_iter()
                    .map(|write| json!([format!("{} {}", write.server, write.thread), write.key]))
                    .collect::<Vec<_>>()
            });
            assert_eq!(json!(writes), case[2], "{name}: {moved} to {to}");
        }
    }
}

/// Once the servers have taken the keys, the thread stands where it was put.
#[test]
fn a_written_move_is_how_the_list_reads_then() {
    let answers = answers();
    let now = answers["now"].as_str().expect("a time");
    let mut moves = 0;
    for world in answers["worlds"].as_array().expect("worlds") {
        let name = world["name"].as_str().expect("a name");
        let before = views(&world["servers"], now);
        let order: Vec<String> = active(&shown(&before, world)).iter().map(named).collect();
        for case in world["expected"]["moves"].as_array().expect("moves") {
            let moved = case[0].as_str().expect("a thread");
            let to = usize::try_from(case[1].as_u64().expect("a place")).expect("small");
            // One from another section has its own commands before these.
            let (true, Some(writes)) = (
                order.iter().any(|it| it == moved),
                planned(&before, world, moved, to, now),
            ) else {
                continue;
            };
            let mut servers = world["servers"].clone();
            for write in &writes {
                let threads = servers[&write.server].as_array_mut().expect("threads");
                let thread = threads
                    .iter_mut()
                    .find(|it| it["id"] == write.thread.as_str())
                    .expect("the thread");
                thread["activeOrderKey"] = write.key.as_str().into();
                thread["activeOrderAt"] = now.into();
            }
            let after = views(&servers, now);
            let found: Vec<String> = active(&shown(&after, world)).iter().map(named).collect();
            let mut wanted = order.clone();
            wanted.retain(|it| it != moved);
            wanted.insert(to, moved.to_owned());
            assert_eq!(found, wanted, "{name}: {moved} to {to}");
            moves += 1;
        }
    }
    assert!(moves > 80, "{moves}");
}

fn block<'a>(listed: &[Placed<'a>], pinned: bool) -> Vec<Placed<'a>> {
    listed
        .iter()
        .filter(|it| it.row.section == Section::Active && it.row.pinned == pinned)
        .copied()
        .collect()
}

fn every(views: &BTreeMap<String, ShellView>) -> Vec<(&str, &[Arc<ThreadRow>])> {
    let lists = views.iter();
    lists
        .map(|(server, view)| (server.as_str(), view.threads.as_slice()))
        .collect()
}

fn dropped(
    views: &BTreeMap<String, ShellView>,
    world: &Value,
    name: &str,
    spot: Spot,
    now: &str,
) -> Option<Vec<Step>> {
    let listed = shown(views, world);
    let moved = *listed.iter().find(|it| named(it) == name).expect("listed");
    drop_at(
        &block(&listed, true),
        &block(&listed, false),
        views
            .iter()
            .map(|(server, view)| (server.as_str(), view.threads.as_slice())),
        moved,
        spot,
        |server| {
            world["writable"]
                .as_array()
                .is_none_or(|told| told.iter().any(|it| it == server))
        },
        millis(now).expect("a time"),
    )
}

fn spot(case: &Value) -> Spot {
    let to = usize::try_from(case[2].as_u64().expect("a place")).expect("small");
    match case[1].as_str() {
        Some("pinned") => Spot::Pinned(to),
        _ => Spot::Active(to),
    }
}

#[test]
fn every_drop_among_the_pinned_or_from_them_sends_what_the_web_app_sends() {
    let answers = answers();
    let now = answers["now"].as_str().expect("a time");
    let mut sent = 0;
    for world in answers["worlds"].as_array().expect("worlds") {
        let name = world["name"].as_str().expect("a name");
        let views = views(&world["servers"], now);
        for case in world["expected"]["drops"].as_array().expect("drops") {
            let moved = case[0].as_str().expect("a thread");
            let steps = dropped(&views, world, moved, spot(case), now).map(|steps| {
                sent += 1;
                steps
                    .into_iter()
                    .map(|step| {
                        let thread = format!("{} {}", step.server, step.thread);
                        match step.told {
                            Told::Unpin => json!(["unpin", thread]),
                            Told::Pin(key) => json!(["pin", thread, key]),
                            Told::PinnedKey(key) => json!(["pinned", thread, key]),
                            Told::ActiveKey(key) => json!(["active", thread, key]),
                            Told::Settle
                            | Told::Unsettle
                            | Told::Unsnooze
                            | Told::PinTop
                            | Told::Group(_) => {
                                panic!("not without headings")
                            }
                        }
                    })
                    .collect::<Vec<_>>()
            });
            assert_eq!(json!(steps), case[3], "{name}: {moved} to {}", case[1]);
        }
    }
    assert!(sent > 80, "{sent}");
}

/// What the server's list says once it has taken a step.
fn take(servers: &mut Value, step: &Step, now: &str) {
    let threads = servers[&step.server].as_array_mut().expect("threads");
    let thread = threads
        .iter_mut()
        .find(|it| it["id"] == step.thread.as_str())
        .expect("the thread");
    match &step.told {
        Told::Unpin => {
            thread["pinnedAt"] = Value::Null;
            thread["pinOrderKey"] = Value::Null;
        }
        Told::Settle | Told::Unsettle | Told::Unsnooze | Told::PinTop | Told::Group(_) => {
            panic!("not without headings")
        }
        Told::Pin(key) => {
            thread["pinnedAt"] = now.into();
            thread["pinOrderKey"] = key.as_str().into();
        }
        Told::PinnedKey(key) => thread["pinOrderKey"] = key.as_str().into(),
        Told::ActiveKey(key) => {
            thread["activeOrderKey"] = key.as_str().into();
            thread["activeOrderAt"] = now.into();
        }
    }
}

/// From the drop on the list reads as it will when the server has taken every step, and the drop
/// is held until then and no longer.
#[test]
fn a_drop_is_shown_at_once_and_held_until_the_server_has_it() {
    let answers = answers();
    let now = answers["now"].as_str().expect("a time");
    let (mut drops, mut between_steps) = (0, 0);
    for world in answers["worlds"].as_array().expect("worlds") {
        let name = world["name"].as_str().expect("a name");
        let before = views(&world["servers"], now);
        let listed: Vec<_> = shown(&before, world)
            .into_iter()
            .filter(|it| it.row.section == Section::Active)
            .collect();
        let every = every(&before);
        let pinned = block(&listed, true).len();
        for &it in &listed {
            let row = it.row;
            let moved = named(&it);
            let places = (0..=listed.len()).flat_map(|to| [Spot::Pinned(to), Spot::Active(to)]);
            for spot in places {
                let in_range = match spot {
                    Spot::Pinned(to) => to + usize::from(row.pinned) <= pinned,
                    Spot::Active(to) => to + usize::from(!row.pinned) <= listed.len() - pinned,
                };
                if !in_range {
                    continue;
                }
                let Some(steps) = dropped(&before, world, &moved, spot, now) else {
                    continue;
                };
                drops += 1;
                let held = Held::new(&listed, &every, it, spot, &steps);
                assert!(!held.over(&every), "{name}: {moved} {spot:?}, nothing said");
                let mut at_once: Vec<(Arc<str>, _)> = listed
                    .iter()
                    .map(|it| (Arc::from(it.server), Arc::clone(it.row)))
                    .collect();
                held.apply(&mut at_once);
                let at_once: Vec<_> = at_once
                    .iter()
                    .map(|(server, row)| format!("{server} {} {}", row.id, row.pinned))
                    .collect();
                let mut servers = world["servers"].clone();
                for (index, step) in steps.iter().enumerate() {
                    take(&mut servers, step, now);
                    let after = views(&servers, now);
                    let rows = self::every(&after);
                    if index + 1 < steps.len() {
                        between_steps += 1;
                        assert!(!held.over(&rows), "{name}: {moved} {spot:?}, step {index}");
                    } else {
                        assert!(held.over(&rows), "{name}: {moved} {spot:?}, all said");
                        let found: Vec<_> = block(&shown(&after, world), true)
                            .into_iter()
                            .chain(block(&shown(&after, world), false))
                            .map(|it| format!("{} {}", named(&it), it.row.pinned))
                            .collect();
                        assert_eq!(found, at_once, "{name}: {moved} {spot:?}");
                    }
                }
                // Another's write of the key, or a thread that is gone, ends it too.
                let mut servers = world["servers"].clone();
                let last = steps.last().expect("a step");
                let other = match &last.told {
                    Told::Unpin => Told::Unpin,
                    Told::Pin(_) | Told::PinnedKey(_) => Told::PinnedKey("qq".to_owned()),
                    Told::ActiveKey(_) => Told::ActiveKey("qq".to_owned()),
                    Told::Settle
                    | Told::Unsettle
                    | Told::Unsnooze
                    | Told::PinTop
                    | Told::Group(_) => {
                        panic!("not without headings")
                    }
                };
                if other != Told::Unpin {
                    let told = Step {
                        told: other,
                        ..last.clone()
                    };
                    take(&mut servers, &told, now);
                    if told.thread == row.id
                        && told.server == it.server
                        && spot.pinned()
                        && !row.pinned
                    {
                        take(
                            &mut servers,
                            &Step {
                                told: Told::Pin("qq".to_owned()),
                                ..told
                            },
                            now,
                        );
                    }
                    let after = views(&servers, now);
                    assert!(held.over(&self::every(&after)), "{name}: {moved} {spot:?}");
                }
                let mut servers = world["servers"].clone();
                let threads = servers[it.server].as_array_mut().expect("threads");
                threads.retain(|thread| thread["id"] != row.id.as_str());
                let after = views(&servers, now);
                assert!(
                    held.over(&self::every(&after)),
                    "{name}: {moved} {spot:?}, gone"
                );
            }
        }
    }
    assert!(drops > 40 && between_steps > 0, "{drops} {between_steps}");
}
