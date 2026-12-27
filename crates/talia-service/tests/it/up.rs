//! `talia up` and `talia status`.

use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use talia_service::{
    Answer, Command, Connect, Ensured, Install, Picked, Up, before_tailscale, ensure,
};
use talia_store::{OwnerLock, StateDir};

use crate::machine::{Account, Machine, told, wish};
use crate::options;

fn up(machine: &Machine, lan: Option<bool>, yes: bool) -> Command {
    Command::Up(Up {
        fresh: options(machine),
        connect: None,
        lan,
        yes,
        headless: false,
    })
}

fn up_connect(machine: &Machine, connect: bool) -> Command {
    Command::Up(Up {
        fresh: options(machine),
        connect: Some(connect),
        lan: None,
        yes: false,
        headless: false,
    })
}

const NEVER: Connect = Connect {
    enabled: false,
    revoked: false,
    wished: false,
    asks: false,
};
const OFF: Option<Connect> = Some(NEVER);
const ON: Option<Connect> = Some(Connect {
    enabled: true,
    wished: true,
    ..NEVER
});

fn status(machine: &Machine, json: bool) -> Command {
    Command::Overview {
        base_dir: machine.base_dir(),
        json,
    }
}

/// What is installed is also what runs, unlike in the other tests.
fn same_version(machine: &mut Machine) {
    machine.around.version_of = |_| "talia 1111111".to_owned();
}

fn restarts(machine: &Machine) -> usize {
    let calls = machine.calls();
    calls.iter().filter(|call| call.contains("restart")).count()
}

#[tokio::test]
async fn a_new_machine_gets_a_service_only_for_other_devices() {
    let mut machine = Machine::new();
    let refused = machine.run(up(&machine, None, false)).await.unwrap_err();
    assert!(refused.to_string().starts_with("No terminal."), "{refused}");
    assert!(
        refused.to_string().contains("access with --lan, or"),
        "{refused}"
    );
    machine.around.choose = |question, choices| {
        assert_eq!(question, "Allow connections through:");
        assert_eq!((choices.len(), choices[0].chosen), (1, false));
        Picked::Left
    };
    let said = machine.run(up(&machine, None, false)).await.unwrap();
    assert_eq!(said, "Nothing changed.\n");
    for (lan, yes) in [(Some(false), false), (None, true)] {
        let said = machine.run(up(&machine, lan, yes)).await.unwrap();
        assert!(said.starts_with("Remote access is off."), "{said}");
        // Two ways to use it all the same.
        for way in ["talia start`", "talia service install`"] {
            assert!(said.contains(way), "{said}");
        }
    }
    assert_eq!(machine.unit(), None);

    machine.around.choose = |_, _| Picked::These(vec![true]);
    let said = machine.run(up(&machine, None, false)).await.unwrap();
    assert!(said.contains("runs as a service now"), "{said}");
    assert!(said.contains("Warning: open"), "{said}");
    assert!(machine.unit().unwrap().contains("\"--lan=true\""));
}

#[tokio::test]
async fn up_changes_only_who_can_reach_it() {
    let mut machine = Machine::new();
    same_version(&mut machine);
    let before = Install {
        log_level: Some("debug".to_owned()),
        ..options(&machine)
    };
    machine.run(Command::Install(before)).await.unwrap();
    let unit = machine.unit().unwrap();

    // Asked twice, and no to the second.
    machine.around.choose = |_, _| Picked::These(vec![true]);
    machine.around.ask = |_, _| Answer::Said(false);
    let said = machine.run(up(&machine, None, false)).await.unwrap();
    assert_eq!(said, "Nothing changed.\n");
    assert_eq!(machine.unit().as_ref(), Some(&unit));

    machine.around.ask = |_, _| Answer::Said(true);
    machine.run(up(&machine, None, false)).await.unwrap();
    let open = machine.unit().unwrap();
    let expected = unit.replace("\"--host\" \"127.0.0.1\"", "\"--lan=true\"");
    assert_eq!(open, expected);

    // Nothing to change: nothing is restarted.
    let count = restarts(&machine);
    let said = machine.run(up(&machine, None, true)).await.unwrap();
    assert!(said.starts_with("Nothing changed."), "{said}");
    assert!(said.contains("Local network  on · pairing"), "{said}");
    assert_eq!(restarts(&machine), count);

    machine.run(up(&machine, Some(false), true)).await.unwrap();
    assert_eq!(machine.unit().unwrap(), unit);
    // One that is down is started, also when nothing is to change.
    machine.run(Command::Stop).await.unwrap();
    let count = restarts(&machine);
    machine.run(up(&machine, None, true)).await.unwrap();
    assert_eq!(restarts(&machine), count + 1);
}

#[tokio::test]
async fn the_overview_has_the_keys_of_upstream() {
    let machine = Machine::new();
    let said = machine.run(status(&machine, false)).await.unwrap();
    assert!(said.contains("Service        not installed\n"), "{said}");
    machine
        .run(Command::Install(Install {
            host: "0.0.0.0".to_owned(),
            ..options(&machine)
        }))
        .await
        .unwrap();
    let said = machine.run(status(&machine, false)).await.unwrap();
    assert!(
        said.contains("Service        installed · talia 1111111\n"),
        "{said}"
    );
    assert!(said.contains("overridden · --host 0.0.0.0\n"), "{said}");
    let said = machine.run(up(&machine, Some(false), true)).await.unwrap();
    let close = format!("talia service install --port {}`", machine.port);
    assert!(said.contains("Other devices can still connect"), "{said}");
    assert!(said.contains(&close), "{said}");
    let said = machine.run(status(&machine, true)).await.unwrap();
    assert_eq!(said, include_str!("status.json"));

    let elsewhere = Command::Overview {
        base_dir: "/elsewhere".into(),
        json: false,
    };
    let said = machine.run(elsewhere).await.unwrap();
    assert!(said.contains("installed for another data folder"), "{said}");
    let mut other = options(&machine);
    other.base_dir = "/elsewhere".into();
    let other = Command::Up(Up {
        fresh: other,
        connect: None,
        lan: Some(true),
        yes: true,
        headless: false,
    });
    let refused = machine.run(other).await.unwrap_err().to_string();
    // First how to change the one there is.
    let first = refused
        .find("talia up --lan`")
        .unwrap_or_else(|| panic!("{refused}"));
    assert!(
        first < refused.find("service uninstall").unwrap(),
        "{refused}"
    );
}

#[tokio::test]
async fn without_systemd_up_says_what_to_run_instead() {
    let machine = Machine::new();
    std::fs::remove_file(machine.bin().join("systemctl")).unwrap();
    let said = machine.run(status(&machine, false)).await.unwrap();
    assert!(said.contains("Service        unavailable\n"), "{said}");
    let said = machine.run(up(&machine, Some(true), false)).await.unwrap();
    assert!(said.contains("no systemd"), "{said}");
    assert!(said.ends_with("talia serve --lan\n"), "{said}");
    let _lock = by_hand(&machine, "0.0.0.0", true);
    let refused = machine.run(up(&machine, Some(false), false)).await;
    assert!(refused.unwrap_err().to_string().contains(LAN_BY_HAND));
}

const LAN_BY_HAND: &str =
    "Other devices on your local network and tailnet can connect to it (--lan).";

/// A server that nobody installed has the folder.
fn by_hand(machine: &Machine, host: &str, lan: bool) -> OwnerLock {
    machine.leave_record_on(std::process::id(), host, lan);
    let state = StateDir::new(machine.base_dir().join("userdata"));
    OwnerLock::acquire(&state).unwrap()
}

#[tokio::test]
async fn a_server_by_hand_is_named_with_who_can_reach_it() {
    let machine = Machine::new();
    let who = format!(
        "process {}, http://127.0.0.1:{}",
        std::process::id(),
        machine.port
    );
    {
        let _lock = by_hand(&machine, "0.0.0.0", true);
        let said = machine.run(status(&machine, false)).await.unwrap();
        assert!(said.contains("Service        not installed\n"), "{said}");
        assert!(said.contains("Local network  on"), "{said}");
        assert!(said.contains(&who) && said.contains(LAN_BY_HAND), "{said}");
        let said = machine.run(status(&machine, true)).await.unwrap();
        assert!(said.contains("\"enabled\": true"), "{said}");
        let said = machine.run(Command::Status).await.unwrap();
        assert!(said.contains(LAN_BY_HAND), "{said}");
        let refused = machine.run(up(&machine, Some(false), false)).await;
        let refused = refused.unwrap_err().to_string();
        assert!(
            refused.contains(&who) && refused.contains("without --lan"),
            "{refused}"
        );
        // Asked for nothing, it says how it is.
        let said = machine.run(up(&machine, None, true)).await.unwrap();
        assert!(said.contains(LAN_BY_HAND), "{said}");
    }
    let lock = by_hand(&machine, "10.0.0.2", false);
    let refused = machine.run(up(&machine, Some(false), true)).await;
    assert!(
        refused
            .unwrap_err()
            .to_string()
            .contains("(--host 10.0.0.2)")
    );
    drop(lock);
    let _lock = by_hand(&machine, "127.0.0.1", false);
    let said = machine.run(up(&machine, Some(false), true)).await.unwrap();
    assert!(said.contains("Only this machine can connect"), "{said}");
    assert_eq!(machine.unit(), None);
}

/// `connect` of `t3 status --json`, and its row.
#[tokio::test]
async fn it_says_whether_the_account_reaches_this_machine() {
    let mut machine = Machine::new();
    let said = machine.run(status(&machine, false)).await.unwrap();
    assert!(!said.contains("Talia Connect"), "{said}");
    machine.around.connect = |_| ON;
    let said = machine.run(status(&machine, false)).await.unwrap();
    assert!(
        said.contains("  Talia Connect  on · your account\n"),
        "{said}"
    );
    let said = machine.run(status(&machine, true)).await.unwrap();
    let json = "\"connect\": {\n    \"enabled\": true,\n    \"revoked\": false\n  }";
    assert!(said.contains(json), "{said}");
    machine.around.connect = |_| {
        Some(Connect {
            revoked: true,
            ..NEVER
        })
    };
    let said = machine.run(status(&machine, false)).await.unwrap();
    let row = said.lines().find(|line| line.contains("Talia Connect"));
    let row = row.unwrap();
    assert!(row.starts_with("  Talia Connect  off · link revoked. Run `"));
    assert!(row.ends_with("talia connect`."), "{row}");
}

/// Where nothing is yet: signed in first, then a service for this machine only,
/// and then the wait for it.
#[tokio::test]
async fn a_new_machine_gets_talia_connect_and_a_service() {
    let mut machine = Machine::new();
    machine.around.connect = |_| OFF;
    let refused = machine.run(up(&machine, None, false)).await.unwrap_err();
    let refused = refused.to_string();
    assert!(
        refused.starts_with("No terminal. Choose access with --connect or --lan, or use --yes"),
        "{refused}"
    );
    assert!(refused.ends_with("talia up --help`."), "{refused}");
    machine.around.choose = |_, choices| {
        let marks: Vec<_> = choices.iter().map(|it| (it.title, it.chosen)).collect();
        assert_eq!(marks, [("Talia Connect", true), ("Local network", false)]);
        Picked::These(marks.into_iter().map(|(_, chosen)| chosen).collect())
    };
    // Another program has the port, and nobody named it.
    let _taken = std::net::TcpListener::bind(("127.0.0.1", machine.port)).unwrap();
    told();
    let said = machine.run(up(&machine, None, false)).await.unwrap();
    assert!(said.starts_with("talia runs as a service now."), "{said}");
    assert!(said.ends_with("\nIt can be reached.\n"), "{said}");
    let unit = machine.unit().unwrap();
    assert!(!unit.contains("--lan"), "{unit}");
    assert!(!unit.contains(&machine.port.to_string()), "{unit}");
    let told = told();
    let places = ["want, headless false", "Starting talia", "arrive"]
        .map(|step| told.find(step).unwrap_or_else(|| panic!("{step}: {told}")));
    assert!(places.is_sorted(), "{told}");
}

/// The server sees by itself what is wanted of Talia Connect.
#[tokio::test]
async fn talia_connect_is_turned_on_and_off_without_a_restart() {
    // As with another version installed than the one that runs, too.
    for same in [true, false] {
        let mut machine = Machine::new();
        if same {
            same_version(&mut machine);
        }
        machine.around.connect = |_| OFF;
        machine.around.ask = |question, _| panic!("{question}");
        machine.run(machine.install()).await.unwrap();
        let (unit, count) = (machine.unit(), restarts(&machine));
        let said = machine.run(up_connect(&machine, true)).await.unwrap();
        assert_eq!(said, "It can be reached.\n");
        machine.around.connect = |_| ON;
        // On already: nothing to do, unless another version waits for its restart.
        if same {
            told();
            let said = machine.run(up_connect(&machine, true)).await.unwrap();
            assert!(said.starts_with("Nothing changed.\n"), "{said}");
            assert!(!told().contains("account:"), "{said}");
        }
        let said = machine.run(up_connect(&machine, false)).await;
        let said = said.unwrap();
        assert!(said.starts_with("It is no longer linked.\n"), "{said}");
        assert_eq!((machine.unit(), restarts(&machine)), (unit, count));
    }
}

/// Nobody signs in for a service that cannot start.
#[tokio::test]
async fn what_can_be_refused_is_refused_before_the_sign_in() {
    let mut machine = Machine::new();
    machine.around.connect = |_| OFF;
    machine.run(machine.install()).await.unwrap();
    machine.run(Command::Stop).await.unwrap();
    told();
    let taken = std::net::TcpListener::bind(("127.0.0.1", machine.port)).unwrap();
    let refused = machine.run(up_connect(&machine, true)).await.unwrap_err();
    assert!(refused.to_string().starts_with("Port "), "{refused}");
    assert!(!told().contains("account:"));
    // A no is followed all the same.
    machine.around.connect = |_| ON;
    let refused = machine.run(up_connect(&machine, false)).await.unwrap_err();
    let refused = refused.to_string();
    assert!(
        refused.starts_with("It is no longer linked.\nPort "),
        "{refused}"
    );
    assert!(told().contains("account: end"));
    machine.around.connect = |_| OFF;
    drop(taken);
    std::fs::remove_file(machine.home().join(".local/share/talia-app/talia")).unwrap();
    let refused = machine.run(up_connect(&machine, true)).await.unwrap_err();
    assert!(
        refused.to_string().contains("Install a package first"),
        "{refused}"
    );
    assert!(!told().contains("account:"));
}

fn both(machine: &Machine, connect: Option<bool>, lan: Option<bool>) -> Command {
    Command::Up(Up {
        fresh: options(machine),
        connect,
        lan,
        yes: true,
        headless: false,
    })
}

/// After an error nobody expects a machine that can be reached.
#[tokio::test]
async fn when_talia_does_not_start_only_this_links_wish_is_taken_back() {
    let fails = async |connect: fn(&std::path::Path) -> Option<Connect>, wants, holds| {
        let mut machine = Machine::new();
        machine.around.connect = connect;
        machine.around.link = std::sync::Arc::new(Account { holds });
        machine.set("bad", "lan=true");
        told();
        let failed = machine.run(both(&machine, wants, Some(true))).await;
        let failed = failed.unwrap_err().to_string();
        assert!(failed.contains("talia does not start"), "{failed}");
        let asked: Vec<_> = told()
            .lines()
            .filter_map(|line| line.strip_prefix("account: "))
            .map(str::to_owned)
            .collect();
        (failed, asked.join("; "))
    };
    let (said, asked) = fails(|_| OFF, Some(true), None).await;
    assert_eq!(asked, "want, headless false; end");
    assert!(said.contains("is off again"), "{said}");
    assert!(said.ends_with("\nIt is no longer linked."), "{said}");

    let kept = |base_dir: &std::path::Path| match wish(base_dir).exists() {
        true => ON,
        false => OFF,
    };
    let (said, _) = fails(kept, Some(true), Some(("Restart talia.", true))).await;
    assert!(said.ends_with("\n\nRestart talia."), "{said}");
    assert!(!said.contains("Talia Connect is on"), "{said}");
    let (said, _) = fails(kept, Some(true), Some(("It is held.", false))).await;
    assert!(said.contains("Talia Connect is on, so"), "{said}");
    assert!(said.contains("It is held.\nTo turn it off: `"), "{said}");
    assert!(said.ends_with("talia connect unlink`."), "{said}");

    // It was on before.
    let (said, asked) = fails(|_| ON, Some(true), None).await;
    assert_eq!(
        (asked.as_str(), said.contains("Connect")),
        ("", false),
        "{said}"
    );
    let by_app = |_: &std::path::Path| {
        Some(Connect {
            wished: true,
            ..NEVER
        })
    };
    let (said, asked) = fails(by_app, Some(true), None).await;
    assert_eq!(asked, "want, headless false");
    assert!(
        said.contains("An app had linked this machine before."),
        "{said}"
    );

    // What was turned off is said all the same.
    let (said, asked) = fails(|_| ON, Some(false), None).await;
    assert_eq!(asked, "end");
    assert!(said.starts_with("It is no longer linked.\n"), "{said}");
}

/// Somebody could still approve it, and the machine would be linked after a no.
#[tokio::test]
async fn a_no_ends_a_request_and_what_is_not_named_leaves_it() {
    for installed in [false, true] {
        let mut machine = Machine::new();
        same_version(&mut machine);
        machine.around.connect = |_| {
            Some(Connect {
                asks: true,
                ..NEVER
            })
        };
        if installed {
            machine.run(machine.install()).await.unwrap();
        }
        told();
        let said = machine.run(up_connect(&machine, false)).await.unwrap();
        assert!(said.starts_with("It is no longer linked.\n"), "{said}");
        assert!(told().contains("account: end"));
        machine.around.choose = |_, choices| {
            let says = choices[0].description;
            assert!(says.contains("also ends the request"), "{says}");
            Picked::These(vec![false, false])
        };
        let said = machine.run(up(&machine, None, false)).await.unwrap();
        assert!(said.starts_with("It is no longer linked.\n"), "{said}");
        assert!(told().contains("account: end"));
        machine.run(up(&machine, Some(true), true)).await.unwrap();
        machine.run(up(&machine, Some(false), true)).await.unwrap();
        assert!(!told().contains("account:"));
    }
}

#[tokio::test]
async fn without_a_service_talia_connect_waits_for_a_server() {
    let mut machine = Machine::new();
    machine.around.connect = |_| OFF;
    std::fs::remove_file(machine.bin().join("systemctl")).unwrap();
    told();
    let said = machine.run(up_connect(&machine, true)).await.unwrap();
    assert!(said.contains("linked when talia starts"), "{said}");
    assert!(said.ends_with("talia serve --no-lan\n"), "{said}");
    assert!(told().contains("account: want"));
    // One that runs is enough.
    let _lock = by_hand(&machine, "127.0.0.1", false);
    let said = machine.run(up_connect(&machine, true)).await.unwrap();
    assert!(said.ends_with("\nIt can be reached.\n"), "{said}");
}

/// For `talia connect`: a server, and nothing that somebody set up is changed.
#[tokio::test]
async fn a_server_in_the_background_is_there_for_whoever_needs_one() {
    let machine = Machine::new();
    let fresh = options(&machine);
    let taken = std::net::TcpListener::bind(("127.0.0.1", machine.port)).unwrap();
    let installed = match ensure(&fresh, &machine.around).await {
        Ensured::Runs(how) => how,
        other => panic!("{other:?}"),
    };
    assert!(
        installed.starts_with("Service installed · talia 1111111 · Log: "),
        "{installed}"
    );
    assert_eq!(installed.lines().count(), 1);
    // Another program has the port.
    let unit = machine.unit().unwrap();
    assert!(!unit.contains(&machine.port.to_string()), "{unit}");
    drop(taken);

    let own = machine.unit().unwrap() + "MemoryMax=16G\n";
    machine.write_unit(&own);
    machine.run(Command::Stop).await.unwrap();
    let count = restarts(&machine);
    let other = Install {
        port: 1,
        ..fresh.clone()
    };
    let started = ensure(&other, &machine.around).await;
    assert_eq!(
        started,
        Ensured::Runs("Background service started.".to_owned())
    );
    assert_eq!(restarts(&machine), count + 1);
    assert_eq!(machine.unit().as_ref(), Some(&own));

    let elsewhere = Install {
        base_dir: "/elsewhere".into(),
        ..fresh.clone()
    };
    let refused = ensure(&elsewhere, &machine.around).await;
    assert!(
        matches!(&refused, Ensured::Failed(why) if why.contains("one for each user")),
        "{refused:?}"
    );
    assert_eq!(restarts(&machine), count + 1);
    std::fs::remove_file(machine.bin().join("systemctl")).unwrap();
    let none = ensure(&fresh, &machine.around).await;
    assert_eq!(none, Ensured::Unavailable);
}

/// systemd goes on with it, or an update does: nothing should run beside it.
#[tokio::test]
async fn a_service_that_is_there_and_does_not_start_is_told_from_none() {
    let machine = Machine::new();
    machine.set("bad", "port");
    let fresh = options(&machine);
    let stuck = ensure(&fresh, &machine.around).await;
    assert!(
        matches!(&stuck, Ensured::Stuck(why) if why.contains("talia does not start")),
        "{stuck:?}"
    );
    assert!(machine.unit().is_some());
    std::fs::remove_file(machine.home().join(".local/share/talia-app/talia")).unwrap();
    let stuck = ensure(&fresh, &machine.around).await;
    assert!(matches!(stuck, Ensured::Stuck(_)), "{stuck:?}");
    std::fs::remove_file(machine.units().join("talia.service")).unwrap();
    let failed = ensure(&fresh, &machine.around).await;
    assert!(matches!(failed, Ensured::Failed(_)), "{failed:?}");
}

/// A hint for data that is not in the usual folder is for that data.
#[tokio::test]
async fn hints_keep_the_data_folder_that_was_named() {
    let mut machine = Machine::new();
    machine.around.connect = |_| {
        Some(Connect {
            revoked: true,
            ..NEVER
        })
    };
    let base_dir = machine.home().join("data");
    let said = machine.run(Command::Overview {
        base_dir: base_dir.clone(),
        json: false,
    });
    let said = said.await.unwrap();
    assert!(said.contains("talia connect --base-dir ~/data`."), "{said}");
    let said = machine.run(Command::Up(Up {
        fresh: Install {
            base_dir,
            ..options(&machine)
        },
        connect: None,
        lan: Some(false),
        yes: false,
        headless: false,
    }));
    let said = said.await.unwrap();
    assert!(
        said.ends_with("talia service install --base-dir ~/data`.\n"),
        "{said}"
    );
}

/// As after a change that systemd took and the server did not.
#[tokio::test]
async fn what_runs_counts_not_only_what_the_unit_says() {
    let mut machine = Machine::new();
    same_version(&mut machine);
    machine.run(machine.install()).await.unwrap();
    machine.leave_record_on(std::process::id(), "0.0.0.0", true);
    let said = machine.run(status(&machine, false)).await.unwrap();
    assert!(said.contains("Local network  on"), "{said}");
    assert!(said.contains("set to something else"), "{said}");
    let count = restarts(&machine);
    machine.run(up(&machine, Some(false), true)).await.unwrap();
    assert_eq!(restarts(&machine), count + 1);
    let said = machine.run(status(&machine, false)).await.unwrap();
    assert!(said.contains("Local network  off"), "{said}");
}

thread_local! {
    static ASKED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// What runs is "what the tests are" and what is installed 1111111.
#[tokio::test]
async fn another_version_is_named_and_not_taken_unasked() {
    const FROM_TO: &str = "from what the tests are, line two to talia 1111111";
    let mut machine = Machine::new();
    machine.run(machine.install()).await.unwrap();
    let count = restarts(&machine);
    for yes in [false, true] {
        let said = machine.run(up(&machine, None, yes)).await.unwrap();
        assert!(said.starts_with("Nothing changed."), "{said}");
        assert!(said.contains("Another version is installed"), "{said}");
    }
    assert_eq!(restarts(&machine), count);

    machine.around.ask = |question, _| {
        ASKED.with_borrow_mut(|asked| asked.push(question.to_owned()));
        Answer::Said(false)
    };
    machine.write_unit(&(machine.unit().unwrap() + "MemoryMax=16G\n"));
    machine.run(up(&machine, Some(true), false)).await.unwrap();
    machine.run(up(&machine, Some(false), false)).await.unwrap();
    let asked = ASKED.take();
    assert_eq!(asked.len(), 2);
    for question in &asked {
        assert!(question.contains(FROM_TO), "{question}");
        assert!(
            question.contains("Lines that go: MemoryMax=16G."),
            "{question}"
        );
    }
    assert_eq!(restarts(&machine), count);

    // It has to restart for what was asked, and says first what comes with it.
    told();
    machine.run(up(&machine, Some(true), true)).await.unwrap();
    let said = told();
    let at = said.find(FROM_TO).unwrap_or_else(|| panic!("{said}"));
    assert!(at < said.find("Restarting talia").unwrap(), "{said}");
    assert_eq!(said.matches("Lines that go").count(), 1, "{said}");

    // Neither start works: the version is to blame, and is said to be.
    machine.set("bad", "ExecStart");
    let refused = machine.run(up(&machine, Some(false), true)).await;
    let refused = refused.unwrap_err().to_string();
    assert!(
        refused.contains("not the options") && refused.contains("ran before"),
        "{refused}"
    );
}

#[tokio::test]
async fn a_service_whose_systemd_does_not_answer_is_not_called_absent() {
    let machine = Machine::new();
    machine.run(machine.install()).await.unwrap();
    let unit = machine.unit().unwrap();
    machine.set("no-bus", "");
    let said = machine.run(status(&machine, false)).await.unwrap();
    assert!(said.contains("No medium found"), "{said}");
    machine.run(up(&machine, Some(true), true)).await.unwrap();

    let usual = machine.home().join(".config/systemd/user");
    std::fs::create_dir_all(&usual).unwrap();
    let open = unit.replace("\"--host\" \"127.0.0.1\"", "\"--lan=true\"");
    std::fs::write(usual.join("talia.service"), open).unwrap();
    std::fs::remove_file(machine.base_dir().join("userdata/server-runtime.json")).unwrap();
    let said = machine.run(status(&machine, false)).await.unwrap();
    assert!(said.contains("Service        installed\n"), "{said}");
    assert!(said.contains("Local network  on"), "{said}");
    told();
    let said = machine.run(status(&machine, true)).await.unwrap();
    assert!(said.contains("\"installed\": true"), "{said}");
    assert!(told().contains("No medium found"));
    let refused = machine.run(up(&machine, Some(false), true)).await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("nothing was changed"), "{refused}");
}

/// `talia service tailscale`, which the app's switch runs.
#[tokio::test]
async fn tailscale_https_is_switched_and_the_rest_stays() {
    let mut machine = Machine::new();
    same_version(&mut machine);
    let publish = |port| Command::Tailscale {
        base_dir: options(&machine).base_dir,
        port,
    };
    let refused = machine.run(publish(Some(443))).await.unwrap_err();
    let refused = refused.to_string();
    assert!(refused.contains("not installed as a service"), "{refused}");

    machine
        .run(Command::Install(options(&machine)))
        .await
        .unwrap();
    let unit = machine.unit().unwrap();
    let count = restarts(&machine);
    // One that the app did not bring, from before there was a watch on Funnel.
    let base = options(&machine).base_dir;
    let before = async |publishes| before_tailscale(&base, publishes, &machine.around).await;
    for old in ["echo 'talia service'", "echo 'unknown command' >&2; exit 1"] {
        program(&machine, old);
        let refused = machine.run(publish(Some(8443))).await.unwrap_err();
        let first = "Update the server first. The service runs talia 1111111, ";
        assert!(refused.to_string().starts_with(first), "{refused}");
        assert_eq!(before(true).await, Err(refused));
        assert_eq!(before(false).await, Ok(None));
    }
    // One that crashes says nothing about its version.
    for broken in ["exit 101", "kill -9 $$"] {
        program(&machine, broken);
        let refused = before(true).await.unwrap_err().to_string();
        assert!(refused.contains("did not answer"), "{refused}");
        assert!(!refused.contains("Update the server"), "{refused}");
    }
    assert_eq!(machine.unit().unwrap(), unit);
    // Off is always possible.
    machine.run(publish(None)).await.unwrap();
    program(&machine, "[ \"$*\" = 'service tailscale' ] && echo '{}'");
    assert_eq!(before(true).await, Ok(None));
    let count = count.max(restarts(&machine));

    let said = machine.run(publish(Some(8443))).await.unwrap();
    let changed = "Changed Tailscale HTTPS: on, port 8443 (was off).";
    assert!(said.contains(changed), "{said}");
    let on = machine.unit().unwrap();
    let words = "\"--tailscale-serve=true\" \"--tailscale-serve-port\" \"8443\"";
    assert!(on.contains(words), "{on}");
    assert_eq!(on.replace(&format!(" {words}"), ""), unit);
    assert!(restarts(&machine) > count);
    // What else is changed leaves it as it is.
    machine.run(up(&machine, Some(true), true)).await.unwrap();
    assert!(machine.unit().unwrap().contains(words));
    machine.run(up(&machine, Some(false), true)).await.unwrap();

    machine.run(publish(None)).await.unwrap();
    assert_eq!(machine.unit().unwrap(), unit);
    let elsewhere = Command::Tailscale {
        base_dir: "/elsewhere".into(),
        port: Some(443),
    };
    let refused = machine.run(elsewhere).await.unwrap_err().to_string();
    assert!(refused.contains("The service has its data in"), "{refused}");
    assert_eq!(machine.unit().unwrap(), unit);

    // Lines of somebody's own go, which is said before.
    machine.write_unit(&unit.replace("[Service]\n", "[Service]\nNice=5\n"));
    let base = options(&machine).base_dir;
    let told = before_tailscale(&base, false, &machine.around).await;
    let told = told.unwrap().unwrap_or_default();
    assert!(told.contains("Lines that go: Nice=5."), "{told}");
    let elsewhere = before_tailscale(Path::new("/elsewhere"), true, &machine.around).await;
    assert_eq!(elsewhere, Ok(None));
}

/// Makes this script the installed program.
fn program(machine: &Machine, script: &str) {
    let file = machine.home().join(".local/share/talia-app/talia");
    std::fs::write(&file, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
}
