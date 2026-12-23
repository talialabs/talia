//! Moving a thread in the Active list, against what the web app's own code writes for the same move
//! (`tests/upstream/order.mjs`).

use std::collections::BTreeMap;

use serde_json::{Value, json};
use talia_native_client::shell::across::{Placed, merged};
use talia_native_client::shell::order::{KeyWrite, between, implied, move_to, spread};
use talia_native_client::shell::{Section, ShellView};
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
