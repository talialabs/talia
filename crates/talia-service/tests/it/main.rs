//! The commands against a scripted `systemctl`, `loginctl` and `launchctl`, in a
//! temporary home. The real systemd is tried by hand (`docs/design/as-built/talia-service.md`).

// Helpers are not `#[test]` functions, where clippy allows `unwrap`.
#![allow(clippy::unwrap_used)]
#![cfg(target_os = "linux")]

mod by_hand;
mod command;
mod fetch;
mod guide;
mod mac;
mod machine;
mod press;
mod protect;
mod up;
mod update;

use std::net::TcpListener;

use talia_service::{Command, Install};
use talia_store::{OwnerLock, StateDir};

use crate::machine::{Machine, told};

#[tokio::test]
async fn install_writes_enables_and_starts() {
    let machine = Machine::new();
    let said = machine.run(machine.install()).await.unwrap();

    let unit = machine.unit().unwrap();
    let home = machine.home().display().to_string();
    let expected = include_str!("talia.service")
        .replace("HOME", &home)
        .replace("PORT", &machine.port.to_string());
    assert_eq!(unit, expected);
    let calls = machine.calls();
    let order: Vec<&str> = calls
        .iter()
        .map(String::as_str)
        .filter(|call| !call.contains("show"))
        .collect();
    assert_eq!(
        order,
        [
            "--user daemon-reload",
            "--user enable talia.service",
            "--user reset-failed talia.service",
            "--user restart talia.service",
        ]
    );
    assert!(said.contains("runs as a service now"), "{said}");
    let origin = format!("http://127.0.0.1:{}", machine.port);
    assert!(said.contains(&origin), "{said}");
    assert!(said.contains("talia-app/talia pair"), "{said}");
    assert!(!said.contains("Note:"), "{said}");
    assert!(!said.contains("Warning"), "{said}");
    assert!(!said.contains("Here:"), "{said}");
}

#[tokio::test]
async fn install_lets_the_services_run_without_the_user() {
    let machine = Machine::new();
    machine.set("linger", "no");
    let refused = machine.run(machine.install()).await.unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("(Could not enable linger: Access denied)"),
        "{refused}"
    );
    assert_eq!(machine.unit(), None);
    machine.set("may-linger", "");
    machine.run(machine.install()).await.unwrap();
    assert!(told().contains("Turned lingering on"));
    // Somebody who is not signed in: no manager runs before that.
    let machine = Machine::new();
    for (name, text) in [("linger", "no"), ("may-linger", ""), ("no-bus", "")] {
        machine.set(name, text);
    }
    machine.run(machine.install()).await.unwrap();
}

pub fn options(machine: &Machine) -> Install {
    let Command::Install(options) = machine.install() else {
        unreachable!()
    };
    options
}

#[tokio::test]
async fn another_address_is_tried_before_a_service_that_runs_is_replaced() {
    let machine = Machine::new();
    machine.run(machine.install()).await.unwrap();
    let state = StateDir::new(machine.base_dir().join("userdata"));
    let _lock = OwnerLock::acquire(&state).unwrap();
    let _taken = TcpListener::bind(("127.0.0.1", machine.port)).unwrap();
    let on = |host: &str| Install {
        host: host.to_owned(),
        ..options(&machine)
    };
    let (unit, calls) = (machine.unit(), machine.calls().len());
    // The first is reserved for documentation: no machine has it.
    for (host, reason) in [
        ("192.0.2.1", "does not have the address 192.0.2.1"),
        ("no.such.name.invalid", "could not listen on no.such.name"),
    ] {
        let refused = machine.run(Command::Install(on(host))).await.unwrap_err();
        assert!(refused.to_string().contains(reason), "{refused}");
        assert_eq!(machine.unit(), unit);
        let mut since = machine.calls().into_iter().skip(calls);
        assert!(since.all(|call| call.contains("show")));
    }

    let said = machine.run(Command::Install(on("0.0.0.0"))).await.unwrap();
    let port = machine.port;
    let addresses =
        format!("  Address:  http://this-machine:{port}\n  Here:     http://127.0.0.1:{port}\n");
    assert!(said.contains(&addresses), "{said}");
    assert!(said.contains("\nWarning: open\n"), "{said}");
    let said = machine.run(Command::Status).await.unwrap();
    assert!(said.contains(&addresses), "{said}");
}

#[tokio::test]
async fn options_that_do_not_work_leave_the_ones_before() {
    let machine = Machine::new();
    machine.run(machine.install()).await.unwrap();
    let mut unit = machine.unit().unwrap();
    unit.push_str("# mine\n");
    machine.write_unit(&unit);
    machine.set("bad", "debug");
    let debug = Command::Install(Install {
        log_level: Some("debug".to_owned()),
        ..options(&machine)
    });
    let refused = machine.run(debug.clone()).await.unwrap_err().to_string();
    assert!(
        refused.contains("with these options:") && refused.ends_with("from before again."),
        "{refused}"
    );
    assert_eq!(machine.unit().as_ref(), Some(&unit));
    let calls = machine.calls();
    let last = calls.iter().rfind(|call| !call.contains("show"));
    assert_eq!(last.unwrap(), "--user restart talia.service");

    // The line of somebody else is lost, but not silently.
    std::fs::remove_file(machine.bin().join("bad")).unwrap();
    let changed = unit
        .replace("# mine", "MemoryMax=16G")
        .replace("KillMode=mixed\n", "");
    machine.write_unit(&changed);
    told();
    machine.run(debug.clone()).await.unwrap();
    let said = told();
    let note = "Lines that go: MemoryMax=16G. Lines that come: KillMode=mixed. Lines of your own";
    let at = said.find(note).unwrap_or_else(|| panic!("{said}"));
    assert!(at < said.find("Restarting talia").unwrap(), "{said}");
    machine.run(debug).await.unwrap();
    assert!(!told().contains("systemctl --user edit"));
}

/// Otherwise the file says what no server does, and the next look believes it.
#[tokio::test]
async fn a_unit_that_systemd_does_not_take_is_put_back() {
    let machine = Machine::new();
    for step in ["daemon-reload", "enable"] {
        let failing = format!("fail-{step}");
        machine.set(&failing, "");
        let refused = machine.run(machine.install()).await.unwrap_err();
        assert!(refused.to_string().contains("too busy"), "{refused}");
        assert!(
            refused.to_string().contains("Nothing was changed"),
            "{refused}"
        );
        assert_eq!(machine.unit(), None, "{step}");
        std::fs::remove_file(machine.bin().join(&failing)).unwrap();
    }
    machine.run(machine.install()).await.unwrap();
    let unit = machine.unit();
    for step in ["daemon-reload", "enable"] {
        machine.set(&format!("fail-{step}"), "");
        let other = Command::Install(Install {
            log_level: Some("debug".to_owned()),
            ..options(&machine)
        });
        machine.run(other).await.unwrap_err();
        assert_eq!(machine.unit(), unit, "{step}");
        std::fs::remove_file(machine.bin().join(format!("fail-{step}"))).unwrap();
    }
}

#[tokio::test]
async fn commands_name_a_data_folder_that_is_not_the_usual_one() {
    let machine = Machine::new();
    let data = machine.home().join("my data");
    std::fs::create_dir_all(data.join("userdata")).unwrap();
    machine.set(
        "record-at",
        &data
            .join("userdata/server-runtime.json")
            .display()
            .to_string(),
    );
    let install = Command::Install(Install {
        base_dir: data.clone(),
        ..options(&machine)
    });
    let taken = TcpListener::bind(("127.0.0.1", machine.port)).unwrap();
    let refused = machine.run(install.clone()).await.unwrap_err().to_string();
    let folder = format!("--base-dir '{}'", data.display());
    let again = format!("service install --port {} {folder}`", machine.port + 1);
    assert!(refused.contains(&again), "{refused}");
    drop(taken);
    let pair = format!("~/.local/share/talia-app/talia pair {folder}\n");
    for command in [install, Command::Status] {
        let said = machine.run(command).await.unwrap();
        assert!(said.contains(&pair), "{said}");
    }
}

#[tokio::test]
async fn what_cannot_work_is_refused_before_anything_changes() {
    type Break = fn(&mut Machine) -> Option<Box<dyn std::any::Any>>;
    let cases: [(&str, Break); 9] = [
        ("This machine has no systemd", |machine| {
            std::fs::remove_file(machine.bin().join("systemctl")).unwrap();
            None
        }),
        ("No medium found", |machine| {
            machine.set("no-bus", "");
            None
        }),
        ("sudo loginctl enable-linger", |machine| {
            machine.set("linger", "no");
            None
        }),
        ("without sudo", |machine| {
            machine.around.sudo = true;
            None
        }),
        ("Install a package first", |machine| {
            let program = machine.home().join(".local/share/talia-app/talia");
            std::fs::remove_file(program).unwrap();
            None
        }),
        ("was not written by this version", |machine| {
            machine.write_unit("[Service]\nExecStart=/usr/bin/talia\n");
            None
        }),
        ("Another talia already uses", |machine| {
            let state = StateDir::new(machine.base_dir().join("userdata"));
            Some(Box::new(OwnerLock::acquire(&state).unwrap()))
        }),
        // Also when something else than the service left its record.
        ("Another talia (process 1,", |machine| {
            let state = StateDir::new(machine.base_dir().join("userdata"));
            let lock = OwnerLock::acquire(&state).unwrap();
            machine.leave_record(1);
            Some(Box::new(lock))
        }),
        ("is taken by another program", |machine| {
            let taken = TcpListener::bind(("127.0.0.1", machine.port)).unwrap();
            Some(Box::new(taken))
        }),
    ];
    for (reason, spoil) in cases {
        let mut machine = Machine::new();
        let _held = spoil(&mut machine);
        let before = machine.unit();
        let refused = machine.run(machine.install()).await.unwrap_err();
        let refused = refused.to_string();
        assert!(refused.contains(reason), "{reason}: {refused}");
        assert_eq!(machine.unit(), before, "{reason}");
        let changed = |call: &String| !call.contains("show");
        assert_eq!(
            machine.calls().iter().find(|call| changed(call)),
            None,
            "{reason}"
        );
    }
}

#[tokio::test]
async fn installing_again_changes_the_options_and_says_so() {
    let machine = Machine::new();
    machine.run(machine.install()).await.unwrap();

    // Its own server has the port and the folder: no reason to refuse.
    let state = StateDir::new(machine.base_dir().join("userdata"));
    let _lock = OwnerLock::acquire(&state).unwrap();
    let _taken = TcpListener::bind(("127.0.0.1", machine.port)).unwrap();
    let look = machine.home().join("web-redesign");
    std::fs::create_dir(&look).unwrap();
    let options = Install {
        tailscale_serve: None,
        static_dir: Some(look.clone()),
        ..options(&machine)
    };
    let refused = machine.run(Command::Install(options.clone())).await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("has no web app"), "{refused}");

    std::fs::write(look.join("index.html"), "").unwrap();
    let said = machine
        .run(Command::Install(options.clone()))
        .await
        .unwrap();
    let changed = format!(
        "Changed web app: {} (was the one of the package).",
        look.display()
    );
    assert!(said.contains(&changed), "{said}");
    assert!(machine.unit().unwrap().contains("\"--static-dir\""));

    // The new version has no such folder: the server that runs is left alone.
    std::fs::remove_dir_all(&look).unwrap();
    let calls = machine.calls().len();
    let refused = machine.run(Command::Restart).await.unwrap_err().to_string();
    assert!(refused.contains("has no web app"), "{refused}");
    assert!(
        machine.calls()[calls..]
            .iter()
            .all(|call| call.contains("show"))
    );

    let elsewhere = Install {
        base_dir: machine.home().join("other"),
        tailscale_serve: None,
        static_dir: None,
        ..options
    };
    let refused = machine.run(Command::Install(elsewhere)).await.unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("talia service install`. There is one service"),
        "{refused}"
    );
}

#[tokio::test]
async fn a_server_that_does_not_start_is_stopped_and_its_error_shown() {
    let machine = Machine::new();
    machine.set(
        "next",
        "ActiveState=activating\nSubState=auto-restart\nMainPID=0\n",
    );
    machine.set("record", "");
    machine.log(&[
        "2000-01-01T00:00:00.000000Z ERROR talia: an old trouble",
        "9000-01-01T00:00:00.000000Z  INFO talia: fine",
        "9000-01-01T00:00:00.000000Z ERROR talia: This build is too old",
        "9000-01-01T00:00:05.000000Z ERROR talia: This build is too old",
    ]);
    let refused = machine
        .run(machine.install())
        .await
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("does not start:\n  talia: This build is too old\nIt was stopped."),
        "{refused}"
    );
    assert_eq!(machine.calls().last().unwrap(), "--user stop talia.service");
}

#[tokio::test]
async fn the_status_says_in_words_how_it_is() {
    let machine = Machine::new();
    let said = machine.run(Command::Status).await.unwrap();
    assert!(said.contains("not installed as a service"), "{said}");

    machine.run(machine.install()).await.unwrap();
    let server = TcpListener::bind(("127.0.0.1", machine.port)).unwrap();
    let said = machine.run(Command::Status).await.unwrap();
    assert!(
        said.starts_with("talia runs since Tue 2026-12-22 19:00:00 UTC.\n"),
        "{said}"
    );
    assert!(
        said.contains("Version:  what the tests are, line two"),
        "{said}"
    );
    assert!(said.contains(".talia/userdata/logs/talia.log"), "{said}");
    // What runs is this test, and what is installed another program.
    assert!(
        said.contains("Another version is installed: talia 1111111"),
        "{said}"
    );
    drop(server);
    let said = machine.run(Command::Status).await.unwrap();
    assert!(said.contains("does not answer at its address"), "{said}");

    std::fs::remove_file(machine.base_dir().join("userdata/server-runtime.json")).unwrap();
    machine.log(&["2026-12-22T19:00:00.000000Z ERROR talia: no luck"]);
    for (state, words) in [
        ("ActiveState=active\nMainPID=1\n", "talia is starting"),
        (
            "ActiveState=activating\nSubState=auto-restart\n",
            "started again in a few seconds. The last errors:\n  talia: no luck",
        ),
        (
            "ActiveState=failed\nResult=exit-code\nExecMainStatus=1\n",
            "systemd has given up starting it. The last errors:\n  talia: no luck",
        ),
        (
            "ActiveState=failed\nResult=exit-code\nExecMainStatus=78\n",
            "another talia had the data folder",
        ),
        (
            "ActiveState=inactive\nUnitFileState=enabled\n",
            "talia is stopped.",
        ),
        ("ActiveState=inactive\n", "somebody has disabled it"),
    ] {
        machine.set("state", state);
        let said = machine.run(Command::Status).await.unwrap();
        assert!(said.contains(words), "{words}: {said}");
    }
    // It ended before it had a log: the error there is of another day.
    machine.set(
        "journal",
        "--port: x is not a port\n\nUsage: talia\n  --port\n",
    );
    machine.set(
        "state",
        "ActiveState=failed\nExecMainStatus=1\nExecMainStartTimestampMonotonic=99000000\n",
    );
    machine.log(&["2000-01-01T00:00:00.000000Z ERROR talia: no luck"]);
    let said = machine.run(Command::Status).await.unwrap();
    assert!(
        said.contains("The last errors:\n  --port: x is not a port\nWhen"),
        "{said}"
    );

    machine.set("state", "ActiveState=inactive\nUnitFileState=enabled\n");
    machine.set("linger", "no");
    let said = machine.run(Command::Status).await.unwrap();
    assert!(said.contains("lingering is off"), "{said}");
}

#[tokio::test]
async fn stop_and_uninstall() {
    let mut machine = Machine::new();
    for command in [Command::Stop, Command::Restart] {
        let refused = machine.run(command).await.unwrap_err().to_string();
        assert!(refused.contains("not installed as a service"), "{refused}");
    }
    machine.run(machine.install()).await.unwrap();
    let said = machine.run(Command::Stop).await.unwrap();
    assert!(said.starts_with("talia is stopped."), "{said}");
    let said = machine.run(Command::Restart).await.unwrap();
    assert!(said.starts_with("talia runs again."), "{said}");

    machine.around.inside = true;
    let refused = machine.run(Command::Uninstall).await.unwrap_err();
    assert!(
        refused.to_string().contains("runs inside talia"),
        "{refused}"
    );
    assert!(machine.unit().is_some());

    machine.around.inside = false;
    let said = machine.run(Command::Uninstall).await.unwrap();
    assert!(
        said.contains(&format!("talia serve --port {}\n", machine.port)),
        "{said}"
    );
    assert_eq!(machine.unit(), None);
    let calls = machine.calls();
    assert!(calls.contains(&"--user disable --now talia.service".to_owned()));
    let left: Vec<_> = std::fs::read_dir(machine.units()).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
    let said = machine.run(Command::Uninstall).await.unwrap();
    assert!(said.contains("Nothing was changed"), "{said}");
}

#[tokio::test]
async fn variables_of_the_shell_that_the_service_lacks_are_named() {
    let mut machine = Machine::new();
    machine.around.variables = ["PATH", "CLAUDE_CONFIG_DIR", "GH_TOKEN"]
        .map(str::to_owned)
        .to_vec();
    std::fs::create_dir_all(machine.base_dir()).unwrap();
    let file = machine.base_dir().join("service.env");
    std::fs::write(file, "CLAUDE_CONFIG_DIR=/x\n").unwrap();
    let said = machine.run(machine.install()).await.unwrap();
    assert!(
        said.contains("Note: this shell sets GH_TOKEN, and"),
        "{said}"
    );
    machine.around.proxy_by_option = true;
    let said = machine.run(machine.install()).await.unwrap();
    assert!(
        said.contains("GH_TOKEN, NODE_USE_ENV_PROXY=1, and"),
        "{said}"
    );
}
