//! `talia up` and `talia status`.

use talia_service::{Answer, Command, Install, Up};

use crate::machine::Machine;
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
    assert!(refused.contains("one service for each user"), "{refused}");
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
}
