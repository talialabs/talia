//! Without scopes agents start exactly as they do without this crate.

use std::ffi::OsString;
use std::sync::Arc;
use std::time::Duration;

use talia_agent_scope::{AgentScopes, Launched};
use talia_prims::{SystemClock, SystemRandom, Uuids};

use crate::support::{World, launch, listen, logged};

fn as_asked() -> Launched {
    Launched {
        command: "agent".to_owned(),
        args: vec!["-p".to_owned()],
        unit: None,
    }
}

async fn start(scopes: &AgentScopes, world: &World) -> Launched {
    let (env, args) = (world.systemd.env(), ["-p".to_owned()]);
    let mut launch = launch(&env, "a");
    launch.args = &args;
    scopes.wrap(launch).await
}

#[tokio::test]
async fn turned_off_nothing_is_touched() {
    let world = World::new();
    let scopes = AgentScopes::default();
    scopes.start().await;
    assert_eq!(start(&scopes, &world).await, as_asked());
    assert!(!scopes.oom_killed("a").await);
    assert!(!scopes.kill("a").await);
    scopes.stop("talia-claude-0a1b2c3d.scope").await;
    scopes.clear("a").await;
    assert_eq!(scopes.groups().await, None);
    scopes.close().await;
    assert_eq!(world.systemd.calls().unwrap(), Vec::<Vec<String>>::new());
    assert!(!world.systemd.state_dir().exists());
}

#[tokio::test]
async fn without_systemd_agents_start_as_asked() {
    type Change = fn(&World, &mut talia_agent_scope::Env);
    let cases: [(&str, Change); 8] = [
        ("no runtime directory", |_, env| {
            env.remove(&OsString::from("XDG_RUNTIME_DIR"));
        }),
        ("no PATH", |_, env| {
            env.remove(&OsString::from("PATH"));
        }),
        ("no systemctl", |world, _| {
            std::fs::remove_file(world.systemd.bin().join("systemctl")).unwrap();
        }),
        ("no systemd-run", |world, _| {
            std::fs::remove_file(world.systemd.bin().join("systemd-run")).unwrap();
        }),
        ("no manager", |world, _| world.systemd.fail("run").unwrap()),
        // The programs and the variable are there, and nothing answers them.
        ("a container", |world, _| {
            for what in ["run", "show", "stop", "set-property"] {
                world.systemd.fail(what).unwrap();
            }
        }),
        ("cgroups v1", |world, _| {
            std::fs::remove_file(world.systemd.cgroups().join("cgroup.controllers")).unwrap();
        }),
        ("no meminfo", |world, _| {
            std::fs::remove_file(world.systemd.proc().join("meminfo")).unwrap();
        }),
    ];
    for (name, change) in cases {
        let world = World::new();
        let clock = Arc::new(SystemClock::new());
        let uuids = Arc::new(Uuids::new(Arc::new(SystemRandom), clock.clone()));
        let mut host = world.systemd.host(clock, uuids);
        change(&world, &mut host.env);
        // As `talia service protect` has it for the server.
        let own = host.proc.join(host.pid.to_string());
        std::fs::write(own.join("oom_score_adj"), "-900\n").unwrap();
        let scopes = AgentScopes::on(move || host.clone());
        listen();
        assert_eq!(start(&scopes, &world).await, as_asked(), "{name}");
        // One line says why; the other is the protected server's own.
        let said = logged();
        let why = said
            .iter()
            .filter(|line| line.contains("Agent scopes are off: "));
        assert_eq!((why.count(), said.len()), (1, 2), "{name}: {said:#?}");
        assert_eq!(start(&scopes, &world).await, as_asked(), "{name}");
        assert_eq!(logged(), Vec::<String>::new(), "{name}");
        assert_eq!(world.ends(), Vec::<Vec<String>>::new(), "{name}");
        // The agent would have had it too.
        let score = std::fs::read_to_string(own.join("oom_score_adj")).unwrap();
        assert_eq!(score, "100", "{name}");
        let on = world.systemd.state_dir().join("agent-scopes/on");
        assert!(!on.exists(), "{name}");
    }
}

/// The user's systemd ends with the last session of the user, while a server in
/// tmux goes on.
#[tokio::test]
async fn an_agent_starts_also_when_systemd_has_gone_meanwhile() {
    let world = World::new();
    let first = world.agent("a").await.unit.unwrap();
    world.systemd.fail("run").unwrap();
    listen();
    assert_eq!(start(&world.scopes, &world).await, as_asked());
    let said = logged();
    assert_eq!(said.len(), 1, "{said:#?}");
    assert!(said[0].contains("systemd made no scope"), "{said:#?}");
    // Protected, it would have the server's score.
    let own = world.systemd.proc().join("4242/oom_score_adj");
    std::fs::write(own, "-900\n").unwrap();
    let raised = start(&world.scopes, &world).await;
    let tells = "#!/bin/sh\nread -r score </proc/self/oom_score_adj\necho \"$score $*\"\n";
    world.systemd.program("agent", tells).unwrap();
    let ran = tokio::process::Command::new(&raised.command)
        .args(&raised.args)
        .output();
    let said = String::from_utf8(ran.await.unwrap().stdout).unwrap();
    // A Mac has no OOM score.
    let score = if cfg!(target_os = "linux") { "300" } else { "" };
    assert_eq!(said, format!("{score} {}\n", as_asked().args.join(" ")));
    assert_eq!(raised.unit, None);
    // The thread's agent is no longer the one in the scope.
    assert!(!world.scopes.kill("a").await);
    world.systemd.works("run").unwrap();
    let again = world.agent("a").await.unit.unwrap();
    assert_ne!(first, again);
}

/// A server that `service protect` spares hands its score to `git` and to
/// everything else that gets no scope.
#[tokio::test]
async fn what_runs_beside_a_protected_server_is_not_spared() {
    for (group, raised) in [("talia.service", "300"), ("other.service", "-900\n")] {
        let world = World::new();
        let score = |pid: u32| world.systemd.proc().join(format!("{pid}/oom_score_adj"));
        let folder = world.systemd.cgroups().join("user.slice").join(group);
        std::fs::create_dir_all(&folder).unwrap();
        let own = format!("0::/user.slice/{group}\n");
        std::fs::write(world.systemd.proc().join("self/cgroup"), own).unwrap();
        // 80 is the real server where a workflow of it started this one.
        let all = [
            (4242, "-900\n"),
            (77, "-900\n"),
            (78, "200\n"),
            (80, "-900\n"),
        ];
        for (pid, value) in all {
            let since = if pid == 80 { 99 } else { 100 };
            world.systemd.process(pid, "S", since).unwrap();
            std::fs::write(score(pid), value).unwrap();
        }
        // 79 has ended.
        std::fs::write(folder.join("cgroup.procs"), "80\n77\n4242\n79\n78\n").unwrap();
        world.scopes.start().await;
        let read = |pid| std::fs::read_to_string(score(pid)).unwrap();
        // One more each time.
        for _ in 0..2 {
            std::fs::write(score(77), "-900\n").unwrap();
            world.clock.manual.advance(Duration::from_secs(2)).await;
            assert_eq!(read(77), raised);
        }
        assert_eq!([4242, 78, 80].map(read), ["-900\n", "200\n", "-900\n"]);
        world.scopes.close().await;
    }
}

/// The whole chain with real processes: the agent has the id of the process that
/// was started, its arguments, and no switch of its own.
#[tokio::test]
async fn the_agent_replaces_what_starts_it() {
    let world = World::new();
    let agent = "#!/bin/sh\nread -r score </proc/self/oom_score_adj\n\
        printf '%s|' \"$$\" \"$XDG_RUNTIME_DIR\" \"${TALIA_AGENT_SCOPES-unset}\" \"$score\" \"$@\"\n";
    world.systemd.program("agent", agent).unwrap();
    let env = world.systemd.env();
    let args = ["a b".to_owned(), "".to_owned(), "it's $HOME".to_owned()];
    let mut launch = launch(&env, "a");
    launch.args = &args;
    let launched = world.scopes.wrap(launch).await;
    // A Mac has no OOM score.
    let score = if cfg!(target_os = "linux") { "300" } else { "" };
    // What turns scopes off stays, for a talia that the agent starts.
    for (switch, seen) in [("1", "unset"), ("0", "0"), ("", "")] {
        let child = tokio::process::Command::new(&launched.command)
            .args(&launched.args)
            .env_clear()
            .env("TALIA_AGENT_SCOPES", switch)
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id().unwrap();
        let output = child.wait_with_output().await.unwrap();
        let said = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            said,
            format!("{pid}|/run/user/1|{seen}|{score}|a b||it's $HOME|")
        );
    }
}

#[tokio::test]
async fn the_end_of_the_server_waits_for_the_last_stop() {
    use talia_agent_scope::scripted::Unit;
    let world = World::new();
    let unit = world.agent("a").await.unit.unwrap();
    let state = Unit {
        populated: Some(1),
        oom_kills: Some(0),
        ..Unit::default()
    };
    world.systemd.unit(&unit, &state).unwrap();
    let (ended, end) = tokio::sync::oneshot::channel::<()>();
    world.scopes.stop_after(unit.clone(), async {
        let _ = end.await;
    });
    tokio::task::yield_now().await;
    assert_eq!(world.verbs("stop"), Vec::<Vec<String>>::new());
    ended.send(()).unwrap();
    world.scopes.close().await;
    let stop = ["systemctl", "--user", "stop", "--no-block", &unit];
    assert_eq!(world.verbs("stop"), [stop.map(str::to_owned)]);
}

/// systemd-run would otherwise have the whole command line written into the
/// journal, and Claude's holds the settings of the user.
#[tokio::test]
async fn systemd_is_told_nothing_of_the_command() {
    let world = World::new();
    let env = world.systemd.env();
    let args = ["--settings={\"env\":{\"KEY\":\"secret\"}}".to_owned()];
    let mut launch = launch(&env, "a");
    launch.args = &args;
    let launched = world.scopes.wrap(launch).await;
    let (to_systemd, agent) = launched
        .args
        .split_at(launched.args.iter().position(|word| word == "--").unwrap());
    let program = world.systemd.bin().join("agent").display().to_string();
    assert_eq!(agent, ["--", &program, &args[0]]);
    for word in agent.iter().skip(1) {
        assert!(
            !to_systemd.iter().any(|told| told.contains(word)),
            "{to_systemd:?}"
        );
    }
    assert!(to_systemd.contains(&"--description=talia-claude".to_owned()));
    // The short scopes that only try it have one too.
    let calls = world.systemd.calls().unwrap();
    let mut runs = calls.iter().filter(|call| call[0] == "systemd-run");
    let described = "--description=talia-check".to_owned();
    assert!(runs.all(|call| call.contains(&described)), "{calls:?}");
}

/// The check for a scope runs with the server's way to the user's manager, so an
/// agent with another one gets none: its `systemd-run` could fail.
#[tokio::test]
async fn an_agent_with_another_way_to_the_manager_starts_without_a_scope() {
    let world = World::new();
    let server = |variable: &str| {
        world.server(|host| {
            host.env.insert(variable.into(), "/the/servers".into());
        })
    };
    for variable in ["XDG_RUNTIME_DIR", "DBUS_SESSION_BUS_ADDRESS"] {
        let scopes = server(variable);
        let mut env = world.systemd.env();
        env.insert(variable.into(), "/the/servers".into());
        let launched = scopes.wrap(launch(&env, "a")).await;
        assert!(launched.unit.is_some(), "{variable}, the same");
        env.insert(variable.into(), "/its/own".into());
        let launched = scopes.wrap(launch(&env, "a")).await;
        assert_eq!(
            (&*launched.command, launched.unit),
            ("agent", None),
            "{variable}"
        );
        env.remove(&OsString::from(variable));
        let launched = scopes.wrap(launch(&env, "a")).await;
        assert!(launched.unit.is_some(), "{variable}, not set");
    }
    // Set for the agent and not for the server is another way too. An empty
    // runtime directory is filled with the server's.
    let scopes = world.restarted();
    let mut env = world.systemd.env();
    env.insert("DBUS_SESSION_BUS_ADDRESS".into(), "".into());
    assert_eq!(scopes.wrap(launch(&env, "a")).await.unit, None);
    let mut env = world.systemd.env();
    env.insert("XDG_RUNTIME_DIR".into(), "".into());
    assert!(scopes.wrap(launch(&env, "a")).await.unit.is_some());
}
