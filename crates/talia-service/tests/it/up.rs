//! `talia up` and `talia status`.

use std::cell::RefCell;

use talia_service::{Answer, Command, Connect, Install, Up};
use talia_store::{OwnerLock, StateDir};

use crate::machine::{Machine, told};
use crate::options;

fn up(machine: &Machine, lan: Option<bool>, yes: bool) -> Command {
    Command::Up(Up {
        fresh: options(machine),
        lan,
        yes,
    })
}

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
    machine.around.ask = |_, usual| {
        assert!(!usual);
        Answer::Left
    };
    let said = machine.run(up(&machine, None, false)).await.unwrap();
    assert_eq!(said, "Nothing changed.\n");
    for (lan, yes) in [(Some(false), false), (None, true)] {
        let said = machine.run(up(&machine, lan, yes)).await.unwrap();
        assert!(said.starts_with("Remote access is off."), "{said}");
    }
    assert_eq!(machine.unit(), None);

    machine.around.ask = |_, _| Answer::Said(true);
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
    machine.around.ask = |question, _| Answer::Said(!question.contains("restart"));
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
        lan: Some(true),
        yes: true,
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
    machine.around.connect = |_| {
        Some(Connect {
            enabled: true,
            revoked: false,
        })
    };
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
            enabled: false,
            revoked: true,
        })
    };
    let said = machine.run(status(&machine, false)).await.unwrap();
    let row = said.lines().find(|line| line.contains("Talia Connect"));
    let row = row.unwrap();
    assert!(row.starts_with("  Talia Connect  off · link revoked. Run `"));
    assert!(row.ends_with("talia connect`."), "{row}");
}

/// A hint for data that is not in the usual folder is for that data.
#[tokio::test]
async fn hints_keep_the_data_folder_that_was_named() {
    let mut machine = Machine::new();
    machine.around.connect = |_| {
        Some(Connect {
            enabled: false,
            revoked: true,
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
        lan: Some(false),
        yes: false,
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
