//! What is another program's, or another talia's with a data folder of its own,
//! is never stopped, killed, reset or set: not by a start that clears away what
//! a dead server left, and not by anything afterwards.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use talia_agent_scope::names::{AGENTS_SLICE, PARENT_SLICE, owned_slice};
use talia_agent_scope::scripted::{PID, Unit};
use talia_agent_scope::{AgentScopes, Host};
use talia_prims::{SystemRandom, Uuids};

use crate::support::{World, launch};

/// Running, with processes, and the kernel would kill what is in it.
fn busy() -> Unit {
    Unit {
        populated: Some(1),
        oom_kills: Some(0),
        ..Unit::default()
    }
}

/// The record of a server that is gone, so that a start clears away.
fn dead_server(state_dir: &Path) {
    let folder = state_dir.join("agent-scopes");
    fs::create_dir_all(&folder).expect("a folder");
    let record =
        r#"{"version":1,"pid":70,"startTime":"5","boot":"this-boot","pidNamespace":"pid:[1]"}"#;
    fs::write(folder.join("70.json"), record).expect("a record");
}

/// The unit that a call of `systemd-run` or `systemctl` is about.
fn named<'a>(call: &'a [String], option: &str) -> Option<&'a str> {
    call.iter().find_map(|word| word.strip_prefix(option))
}

/// What of the calls ends or changes a unit names one of `own`; the limits are
/// set on talia's two shared slices; what is made has a name of talia's and
/// lies in the server's own slice.
fn only_touches(calls: &[Vec<String>], own: &[&str], own_slice: &str) {
    for call in calls {
        if call[0] == "systemd-run" {
            let unit = named(call, "--unit=").expect("a unit");
            assert!(unit.starts_with("talia-"), "{call:?}");
            let slice = named(call, "--slice=").expect("a slice");
            assert!(slice == own_slice || slice == AGENTS_SLICE, "{call:?}");
            continue;
        }
        match &*call[2] {
            "show" => {}
            "set-property" => {
                let slice = &*call[4];
                assert!(slice == AGENTS_SLICE || slice == PARENT_SLICE, "{call:?}");
            }
            "stop" | "kill" | "reset-failed" => {
                let unit = call.last().expect("a unit");
                assert!(own.contains(&&**unit), "{call:?}");
            }
            verb => panic!("{verb}: {call:?}"),
        }
    }
}

/// The units a launch was given, by its `--unit=`.
fn made(calls: &[Vec<String>]) -> Vec<String> {
    let units = calls.iter().filter_map(|call| named(call, "--unit="));
    units.map(str::to_owned).collect()
}

#[tokio::test]
async fn the_units_of_other_programs_and_of_another_talia_are_left_alone() {
    let world = World::new();
    let state_dir = world.systemd.state_dir();
    let owned = owned_slice(&state_dir.display().to_string());
    let other = owned_slice("/home/someone/elsewhere/userdata");
    let same_hash = owned.strip_prefix("app-talia-").expect("talia's");
    // T3 Code's, also the slice it has for this very folder, and another
    // talia's.
    let theirs = [
        "app-t3code.slice".to_owned(),
        "app-t3code-agents.slice".to_owned(),
        format!("app-t3code-{same_hash}"),
        "t3code-claude-0a1b2c3d.scope".to_owned(),
        "t3code-terminal-0a1b2c3d.scope".to_owned(),
        "t3code.service".to_owned(),
        other,
        "talia-claude-99999999.scope".to_owned(),
    ];
    for name in &theirs {
        world.systemd.unit(name, &busy()).expect("a unit");
    }
    world.systemd.unit(&owned, &busy()).expect("a unit");
    dead_server(&state_dir);

    world.scopes.start().await;
    let launched = world.agent("a").await;
    let unit = launched.unit.expect("a scope");
    world.systemd.unit(&unit, &busy()).expect("a unit");
    assert!(world.scopes.kill("a").await);
    world.scopes.stop(&unit).await;
    for name in &theirs {
        if !name.starts_with("talia-") {
            world.scopes.stop(name).await;
        }
    }
    let failed = Unit {
        active_state: "failed".to_owned(),
        result: "oom-kill".to_owned(),
        ..busy()
    };
    world.systemd.unit(&unit, &failed).expect("a unit");
    assert!(world.scopes.oom_killed("a").await);
    world.scopes.clear("a").await;
    world.scopes.close().await;

    let calls = world.systemd.calls().expect("the calls");
    let stopped: Vec<_> = world.verbs("stop");
    assert_eq!(stopped[0], ["systemctl", "--user", "stop", &owned]);
    only_touches(&calls, &[&owned, &unit], &owned);
    // Nothing was written into a control group of theirs.
    for name in &theirs {
        let kill = world.systemd.cgroups().join(name).join("cgroup.kill");
        assert_eq!(fs::read(&kill).expect("the file"), b"", "{name}");
    }
}

/// A talia started by an agent of another has a data folder of its own, and
/// runs in that agent's scope. Its agents get scopes in its own slice: ending
/// the outer agent, or the outer server's clearing away, is about other units,
/// and so the other way round.
#[tokio::test]
async fn a_talia_inside_an_agents_scope_and_the_one_around_it_keep_to_their_own() {
    let world = World::new();
    let outer_dir = world.systemd.state_dir();
    let outer = owned_slice(&outer_dir.display().to_string());
    world.scopes.start().await;
    let around = world.agent("a").await.unit.expect("a scope");
    world.systemd.unit(&around, &busy()).expect("a unit");
    world.systemd.unit(&outer, &busy()).expect("a unit");
    let before = world.systemd.calls().expect("the calls").len();

    let inner_dir: PathBuf = world.systemd.dir().join("inner");
    let inner = owned_slice(&inner_dir.display().to_string());
    assert_ne!(inner, outer);
    let cgroup = world.systemd.proc().join("self/cgroup");
    let inside = format!("0::/app.slice/{AGENTS_SLICE}/{outer}/{around}\n");
    fs::write(&cgroup, inside).expect("a group");
    world.systemd.process(5000, "S", 200).expect("a process");
    world.systemd.unit(&inner, &busy()).expect("a unit");
    dead_server(&inner_dir);
    let clock = Arc::new(world.clock.clone());
    let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone()));
    let host = Host {
        state_dir: inner_dir,
        pid: 5000,
        ..world.systemd.host(clock, uuids)
    };
    let scopes = AgentScopes::on(move || host.clone());
    scopes.start().await;
    let env = world.systemd.env();
    let within = scopes.wrap(launch(&env, "a")).await.unit.expect("a scope");
    world.systemd.unit(&within, &busy()).expect("a unit");
    assert!(scopes.kill("a").await);
    scopes.stop(&within).await;
    scopes.close().await;
    let calls = world.systemd.calls().expect("the calls").split_off(before);
    only_touches(&calls, &[&inner, &within], &inner);
    let kill = world.systemd.cgroups().join(&around).join("cgroup.kill");
    assert_eq!(fs::read(kill).expect("the file"), b"");

    // The outer server was killed: the next one with its folder clears away.
    fs::write(&cgroup, "0::/user.slice/shell.scope\n").expect("a group");
    dead_server(&outer_dir);
    world.systemd.process(PID, "S", 300).expect("a process");
    let before = world.systemd.calls().expect("the calls").len();
    world.restarted().start().await;
    let calls = world.systemd.calls().expect("the calls").split_off(before);
    let stops: Vec<_> = calls
        .iter()
        .filter(|call| call.get(2).is_some_and(|verb| verb == "stop"))
        .collect();
    assert_eq!(
        stops,
        [&["systemctl", "--user", "stop", &outer]
            .map(str::to_owned)
            .to_vec()]
    );
    only_touches(&calls, &[&outer], &outer);
    assert!(!made(&calls).contains(&within));
}
