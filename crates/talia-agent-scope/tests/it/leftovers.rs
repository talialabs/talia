//! When the agents of an earlier server are stopped, and when not.

use std::fs;

use serde_json::{Value, json};
use talia_agent_scope::names::owned_slice;
use talia_agent_scope::scripted::{PID, Unit};

use crate::support::{World, listen, logged};

/// A record as another server with the same state directory leaves it.
pub fn other_server(world: &World, pid: u32, started: u64, change: impl Fn(&mut Value)) {
    let folder = world.systemd.state_dir().join("agent-scopes");
    fs::create_dir_all(&folder).unwrap();
    let mut record = json!({
        "version": 1,
        "pid": pid,
        "startTime": started.to_string(),
        "boot": "this-boot",
        "pidNamespace": "pid:[1]",
    });
    change(&mut record);
    fs::write(folder.join(format!("{pid}.json")), record.to_string()).unwrap();
}

fn records(world: &World) -> usize {
    let folder = world.systemd.state_dir().join("agent-scopes");
    let files = fs::read_dir(folder).unwrap().map(|file| file.unwrap());
    files.filter(|file| file.file_name() != "on").count()
}

fn with_leftovers() -> (World, String) {
    let world = World::new();
    let slice = owned_slice(&world.systemd.state_dir().display().to_string());
    let unit = Unit {
        populated: Some(1),
        ..Unit::default()
    };
    world.systemd.unit(&slice, &unit).unwrap();
    (world, slice)
}

fn stop_of(slice: &str) -> Vec<Vec<String>> {
    vec![
        ["systemctl", "--user", "stop", slice]
            .map(str::to_owned)
            .into(),
    ]
}

#[tokio::test]
async fn what_a_dead_server_left_is_stopped_once() {
    let (world, slice) = with_leftovers();
    // The process is gone, its id is somebody else's, it is a zombie, or the
    // machine was started again.
    other_server(&world, 70, 5, |_| {});
    other_server(&world, 71, 5, |_| {});
    world.systemd.process(71, "S", 6).unwrap();
    other_server(&world, 72, 5, |_| {});
    world.systemd.process(72, "Z", 5).unwrap();
    other_server(&world, 73, 5, |record| record["boot"] = "earlier".into());
    world.systemd.process(73, "S", 5).unwrap();

    world.scopes.start().await;
    world.scopes.start().await;
    world.agent("a").await;
    assert_eq!(world.ends(), stop_of(&slice));
    // Only this server's own record is left.
    assert_eq!(records(&world), 1);
}

/// `talia service protect` reads it.
#[tokio::test]
async fn a_server_says_that_its_agents_are_in_scopes() {
    let world = World::new();
    world.agent("a").await.unit.unwrap();
    let folder = world.systemd.state_dir().join("agent-scopes");
    let on = folder.join("on");
    assert_eq!(fs::read_to_string(on).unwrap(), "4242 100");
    // The record names the slice, by which a later server knows that it is meant.
    let slice = owned_slice(&world.systemd.state_dir().display().to_string());
    let records = fs::read_dir(folder)
        .unwrap()
        .map(|file| file.unwrap().path());
    let mut records = records.filter(|path| path.extension().is_some_and(|it| it == "json"));
    let record = fs::read_to_string(records.next().unwrap()).unwrap();
    let record: Value = serde_json::from_str(&record).unwrap();
    assert_eq!(record["slice"], Value::from(slice));
}

#[tokio::test]
async fn nothing_is_stopped_while_another_server_may_be_there() {
    type Change = fn(&mut Value);
    let cases: [(&str, Change); 3] = [
        ("it runs", |_| {}),
        // Without a runtime directory nothing can be told about it.
        ("a container's", |it| it["pidNamespace"] = "pid:[2]".into()),
        ("not a record", |it| *it = json!("?")),
    ];
    for (name, change) in cases {
        let (world, _) = with_leftovers();
        other_server(&world, 70, 5, change);
        world.systemd.process(70, "S", 5).unwrap();
        world.scopes.start().await;
        assert_eq!(world.ends(), Vec::<Vec<String>>::new(), "{name}");
        assert_eq!(records(&world), 2, "{name}");
        // Its own agents get scopes all the same.
        assert!(world.agent("a").await.unit.is_some(), "{name}");
    }
}

/// A container or a WSL distribution that was started again has the boot of before
/// and another process namespace, and a new runtime directory. A server in a
/// container that runs beside this one left its record there too.
#[tokio::test]
async fn another_namespace_counts_only_with_a_record_in_the_runtime_directory() {
    // Whether the record is in the runtime directory too, whether one of a dead
    // server is beside it, and whether the slice is stopped then.
    for (in_runtime, beside_dead, stops) in [
        (false, true, true),
        // It is no proof that a server is gone.
        (false, false, false),
        (true, true, false),
    ] {
        let case = format!("{in_runtime} {beside_dead}");
        let (world, slice) = with_leftovers();
        let runtime = world.systemd.dir().join("run");
        fs::create_dir(&runtime).unwrap();
        other_server(&world, 70, 5, |it| it["pidNamespace"] = "pid:[2]".into());
        if in_runtime {
            let folder = runtime.join("talia/agent-scopes").join(&slice);
            fs::create_dir_all(&folder).unwrap();
            let record = world.systemd.state_dir().join("agent-scopes/70.json");
            fs::copy(record, folder.join("70.json")).unwrap();
        }
        if beside_dead {
            other_server(&world, 71, 5, |_| {});
        }
        world.in_runtime(&runtime).start().await;
        let expected = if stops { stop_of(&slice) } else { Vec::new() };
        assert_eq!(world.ends(), expected, "{case}");
        // The other namespace's stays in every case.
        let dead_stays = usize::from(beside_dead && !stops);
        assert_eq!(records(&world), 2 + dead_stays, "{case}");
    }
}

/// A copy of a data folder has the records of the server it was copied from.
#[tokio::test]
async fn a_record_of_another_slice_says_nothing() {
    let elsewhere = |it: &mut Value| it["slice"] = "app-talia-agents-0123456789ab.slice".into();
    // A server that runs does not keep this one from its own leftovers.
    let (world, slice) = with_leftovers();
    other_server(&world, 70, 5, elsewhere);
    world.systemd.process(70, "S", 5).unwrap();
    other_server(&world, 71, 5, |_| {});
    world.scopes.start().await;
    assert_eq!(world.ends(), stop_of(&slice));
    // One that is gone is no proof about this slice.
    let (world, _) = with_leftovers();
    other_server(&world, 70, 5, elsewhere);
    world.scopes.start().await;
    assert_eq!(world.ends(), Vec::<Vec<String>>::new());
    assert_eq!(records(&world), 2);
}

/// The data folder of a living server was moved away, and another one was started
/// on a new folder at that path: its record went with the old one, so there is
/// none, and the slice has the same name.
#[tokio::test]
async fn nothing_is_stopped_without_the_record_of_a_dead_server() {
    listen();
    let (world, slice) = with_leftovers();
    for scope in ["talia-claude-0a1b2c3d.scope", "talia-codex-4e5f6a7b.scope"] {
        let folder = world.systemd.cgroups().join(&slice).join(scope);
        fs::create_dir(folder).unwrap();
    }
    world.scopes.start().await;
    assert_eq!(world.ends(), Vec::<Vec<String>>::new());
    let said = logged().join("\n");
    assert!(
        said.contains(&format!("To end them: systemctl --user stop {slice}")),
        "{said}"
    );
    assert!(said.contains("left=2"), "{said}");
    // Its own agents get scopes all the same.
    assert!(world.agent("a").await.unit.is_some());
}

/// The same, when the two servers have the runtime directory in common, as they
/// do unless one of them was given another: the record there stays.
#[tokio::test]
async fn a_server_whose_data_folder_was_moved_is_still_known() {
    let (world, slice) = with_leftovers();
    let runtime = world.systemd.dir().join("run");
    fs::create_dir(&runtime).unwrap();
    world.in_runtime(&runtime).start().await;
    // Its folder goes, with the record in it. The next server is another
    // process, and finds nothing at that path.
    fs::remove_dir_all(world.systemd.state_dir()).unwrap();
    world.systemd.process(PID + 1, "S", 200).unwrap();
    let second = world.in_runtime_as(&runtime, PID + 1);
    second.start().await;
    assert_eq!(world.ends(), Vec::<Vec<String>>::new());
    // Nor does the one after the second: that the second is gone says nothing
    // about the first.
    fs::remove_dir_all(world.systemd.proc().join((PID + 1).to_string())).unwrap();
    world.systemd.process(PID + 2, "S", 300).unwrap();
    world.in_runtime_as(&runtime, PID + 2).start().await;
    assert_eq!(world.ends(), Vec::<Vec<String>>::new());
    // Once the first is gone too, what is left is nobody's.
    fs::remove_dir_all(world.systemd.proc().join(PID.to_string())).unwrap();
    fs::remove_dir_all(world.systemd.proc().join((PID + 2).to_string())).unwrap();
    world.systemd.process(PID + 3, "S", 400).unwrap();
    world.in_runtime_as(&runtime, PID + 3).start().await;
    assert_eq!(world.ends(), stop_of(&slice));
    let left = runtime.join("talia/agent-scopes").join(&slice);
    assert_eq!(fs::read_dir(left).unwrap().count(), 1);
}

/// talia can start itself again in its own place, with the same process id.
#[tokio::test]
async fn an_earlier_run_of_this_process_is_not_another_server() {
    let (world, slice) = with_leftovers();
    other_server(&world, PID, 100, |_| {});
    world.scopes.start().await;
    assert_eq!(world.ends(), stop_of(&slice));
}

#[tokio::test]
async fn a_server_does_not_stop_the_slice_it_runs_in() {
    let (world, slice) = with_leftovers();
    let groups = format!("0::/app-talia-agents.slice/{slice}/talia-claude-0a1b2c3d.scope\n");
    fs::write(world.systemd.proc().join("self/cgroup"), groups).unwrap();
    world.scopes.start().await;
    assert_eq!(world.ends(), Vec::<Vec<String>>::new());
}

#[tokio::test]
async fn without_a_record_of_its_own_a_server_uses_no_scopes() {
    let (world, _) = with_leftovers();
    fs::write(world.systemd.state_dir(), "not a folder").unwrap();
    world.scopes.start().await;
    assert_eq!(world.agent("a").await.unit, None);
    assert_eq!(world.systemd.calls().unwrap(), Vec::<Vec<String>>::new());
}

/// What a stop did not end is stopped by the next start.
#[tokio::test]
async fn a_stop_that_failed_is_tried_again() {
    let (world, slice) = with_leftovers();
    other_server(&world, 70, 5, |_| {});
    world.systemd.fail("stop").unwrap();
    world.scopes.start().await;
    assert_eq!(records(&world), 2);
    world.systemd.works("stop").unwrap();
    world.restarted().start().await;
    assert_eq!(world.ends(), [stop_of(&slice), stop_of(&slice)].concat());
}

/// An agent that has a server of this machine as its successor: the slice is
/// this state directory's only.
#[tokio::test]
async fn terminals_that_survive_are_in_another_slice() {
    let (world, slice) = with_leftovers();
    let env = world.systemd.env();
    let mut terminal = crate::support::launch(&env, "a");
    terminal.survives_restart = true;
    let terminal = world.scopes.wrap(terminal).await;
    let slices = |args: &[String]| {
        let mut slices = args.iter().filter_map(|it| it.strip_prefix("--slice="));
        slices.next().unwrap().to_owned()
    };
    assert_eq!(slices(&terminal.args), "app-talia-agents.slice");
    assert_eq!(slices(&world.agent("a").await.args), slice);
}
