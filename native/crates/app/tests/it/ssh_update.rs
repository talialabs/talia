//! One press of "Update" and a machine whose server this app started over SSH: the window, the
//! scripted `ssh` and two real releases of the server there. Only its `talia update` is a stand-in.

use std::cell::RefCell;
use std::net::TcpListener;
use std::time::{Duration, Instant};

use rune::Runtime;
use serde_json::json;
use talia_native::app::everything::{Part, What};
use talia_native::app::{App, Main};
use talia_native_client::Store;
use talia_native_client::updates::{Method, Stage, Way};
use talia_native_testing::PATIENCE;
use talia_native_testing::over_ssh::{NEW, OLD, TwoReleases, lives};

use crate::server::until;
use crate::settle;
use crate::ssh::{Machines, added, connected};
use crate::updates::{press, says};

/// What a server says of itself that cannot be replaced from outside. The one of this checkout can already be
/// asked, so the test puts this in its place.
const BY_HAND: &str = "talia was started by hand there, not as its background service. Stop it, \
                       run `talia update` on that machine, and start it again.";

struct Setup {
    // The first to end: its servers are stopped by what is on record there.
    machines: Machines,
    there: TwoReleases,
}

impl Setup {
    /// With a server that is too old to be asked.
    fn new() -> (Self, Runtime<App>) {
        let (it, mut runtime) = Self::as_it_is();
        it.is_old(&mut runtime);
        (it, runtime)
    }

    fn as_it_is() -> (Self, Runtime<App>) {
        let machines = Machines::new();
        let there = TwoReleases::new(&machines.there());
        let store = Store::new(machines.there().join("../store"));
        let mut runtime = machines.open(&store);
        runtime.update(|app, _| {
            app.releases.this = Some(NEW.to_owned());
            app.releases.download = None;
        });
        added(&mut runtime);
        // Signed in without a question from here on.
        machines.asks(&[]);
        (Self { machines, there }, runtime)
    }

    fn is_old(&self, runtime: &mut Runtime<App>) {
        until(runtime, "what the server says of itself", |runtime| {
            let main = runtime.state.main().expect("the machine");
            main.server_config().value()["environment"]["capabilities"].is_object()
        });
        runtime.update(|app, _| {
            let main = app.main_mut().expect("the machine");
            let mut config = main.server_config().value().clone();
            config["environment"]["capabilities"]["serverInstallation"] =
                json!({"kind": "talia", "release": OLD, "cannotUpdate": BY_HAND});
            main.set_config(&config);
        });
        settle(runtime);
    }

    fn port(&self) -> u16 {
        let base = self.machines.there().join(".talia");
        let record = talia_native_client::first_run::record(&base);
        record.expect("a server").port
    }

    fn release(&self) -> Option<&'static str> {
        self.there.serving().map(|(_, release)| release)
    }
}

/// Where the machine stands in the run.
fn itself(runtime: &Runtime<App>) -> Option<Part> {
    let run = runtime.state.everything.run()?;
    Some(run.steps.first()?.itself.clone())
}

/// Whether the machine is offered to be asked over SSH.
fn offered(runtime: &Runtime<App>) -> bool {
    let offer = runtime.state.main().and_then(Main::server_offer);
    let by_ssh = offer.is_some_and(|offer| {
        let way = matches!(offer.way, Way::Run { method, .. } if method == Method::Ssh);
        way && offer.to == NEW
    });
    let plan = runtime.state.everything();
    by_ssh && plan.rows.iter().any(|row| row.what == Some(What::Server))
}

fn wait_for_offer(there: &Setup, runtime: &mut Runtime<App>) {
    let start = Instant::now();
    while !offered(runtime) {
        let plan = runtime.state.everything();
        assert!(start.elapsed() < PATIENCE, "no offer: {plan:?}");
        std::thread::sleep(Duration::from_millis(50));
        // Its server may have said again what it is.
        there.is_old(runtime);
    }
}

/// Presses the arrow and "Update".
fn update(there: &Setup, runtime: &mut Runtime<App>) {
    wait_for_offer(there, runtime);
    press(runtime, "release");
    press(runtime, "updates-go");
}

fn is_done(runtime: &mut Runtime<App>, there: &Setup) {
    until(runtime, "the end of the update", |runtime| {
        assert!(
            !matches!(itself(runtime), Some(Part::Failed(_))),
            "{:?}",
            itself(runtime)
        );
        itself(runtime) == Some(Part::Done)
    });
    assert_eq!(there.release(), Some(NEW));
    until(runtime, "the connection", connected);
    assert!(says(runtime, "Everything is updated"));
}

#[test]
fn one_press_brings_the_server_that_this_app_started_there_to_its_release() {
    let (there, mut runtime) = Setup::new();
    there.there.set("slow", true);
    update(&there, &mut runtime);
    until(&mut runtime, "the machine to take it on", |runtime| {
        let run = runtime.state.everything.run().expect("a run");
        run.steps[0].handed.is_some()
    });
    // It goes on there without this app, which can restart now and asks the machine again.
    let kept = runtime.state.kept_run().expect("a run");
    let handed = kept.steps[0].handed.clone().expect("handed over");
    assert!(handed.ssh && handed.update_id.is_some(), "{handed:?}");
    let run = runtime.state.everything.run().expect("a run");
    assert_eq!(run.steps[0].stage, Some(Stage::Downloading));
    // The server serves on while its machine fetches the new version.
    assert!(connected(&runtime));
    assert!(says(&runtime, "Downloading…"));
    there.there.set("slow", false);
    is_done(&mut runtime, &there);
    assert_eq!(there.there.updates().len(), 1);

    // It is still the one that goes with the machine.
    let id = runtime.state.machines.current.clone().expect("shown");
    runtime.update(|app, tx| app.remove_machine(&id, tx));
    until(&mut runtime, "the server there stopped", |_| {
        there.release().is_none()
    });
}

#[test]
fn one_that_does_not_start_says_why_and_is_tried_again() {
    let (there, mut runtime) = Setup::new();
    there.there.new_one_starts(false);
    update(&there, &mut runtime);
    // Somebody else has the port as soon as its server stops, so it comes back on another one.
    let port = there.port();
    let taken = RefCell::new(None);
    until(&mut runtime, "the failure", |runtime| {
        let mut taken = taken.borrow_mut();
        if taken.is_none() {
            *taken = TcpListener::bind(("127.0.0.1", port)).ok();
        }
        matches!(itself(runtime), Some(Part::Failed(_)))
    });
    assert_ne!(there.port(), port);
    let Some(Part::Failed(why)) = itself(&runtime) else {
        panic!("no failure");
    };
    assert!(why.contains("The version before runs again."), "{why}");
    assert_eq!(there.release(), Some(OLD));
    until(&mut runtime, "the connection", connected);

    there.there.new_one_starts(true);
    // The one that came back is a new process, which says again what it is.
    wait_for_offer(&there, &mut runtime);
    press(&mut runtime, "updates-go");
    is_done(&mut runtime, &there);
}

/// The way of every later release: the server is asked, and its own program does the rest, here from
/// the press to the end. The newer release is installed there already, so nothing is fetched.
#[test]
fn a_server_there_that_can_replace_itself_does() {
    let (there, mut runtime) = Setup::as_it_is();
    let (old, _) = there.there.serving().expect("it runs");
    let port = there.port();
    there.there.install_the_new_one();
    there.there.set("stuck", true);
    until(&mut runtime, "the offer", |runtime| {
        let offer = runtime.state.main().and_then(Main::server_offer);
        let is_asked = offer.is_some_and(|offer| {
            let asked = matches!(offer.way, Way::Run { method, .. } if method != Method::Ssh);
            asked && offer.to == NEW
        });
        let plan = runtime.state.everything();
        is_asked && plan.rows.iter().any(|row| row.what == Some(What::Server))
    });
    press(&mut runtime, "release");
    press(&mut runtime, "updates-go");

    // The program that does it outlives the server that has started it.
    until(&mut runtime, "the end of the old server", |_| !lives(old));
    let updater = there.there.updater().expect("it goes on");
    let group = std::process::Command::new("ps")
        .args(["-o", "pgid=", "-p", &updater.to_string()])
        .output()
        .expect("ps");
    let group = String::from_utf8(group.stdout).expect("text");
    assert_eq!(group.trim(), updater.to_string(), "a session of its own");
    // It got the lock from the server and never took it itself.
    assert!(there.there.update_is_locked());
    let input = format!("/proc/{updater}/fd/0");
    if let Ok(input) = std::fs::read_link(input) {
        assert!(input.ends_with("self-update.lock"), "{}", input.display());
    }

    there.there.set("stuck", false);
    is_done(&mut runtime, &there);
    assert_eq!(there.port(), port);
    // Nobody asked its `talia update`.
    assert!(there.there.updates().is_empty());
    until(&mut runtime, "the end of the program", |_| {
        there.there.updater().is_none() && !there.there.update_is_locked()
    });
}

#[test]
fn a_connection_that_breaks_meanwhile_loses_nothing() {
    let (there, mut runtime) = Setup::new();
    there.there.set("slow", true);
    update(&there, &mut runtime);
    until(&mut runtime, "the download there", |_| {
        !there.there.updates().is_empty()
    });
    there.machines.break_off();
    until(&mut runtime, "the screen to notice", |runtime| {
        !connected(runtime)
    });
    there.there.set("slow", false);
    is_done(&mut runtime, &there);
    assert_eq!(there.there.updates().len(), 1);
}

#[test]
fn a_server_that_this_app_did_not_start_stays_and_says_why() {
    let (there, mut runtime) = Setup::new();
    let launches = there.machines.there().join(".talia/ssh-launch");
    for app in std::fs::read_dir(launches).expect("the notes").flatten() {
        std::fs::remove_file(app.path().join("server.pid")).expect("removed");
    }
    there.machines.break_off();
    until(&mut runtime, "the screen to notice", |runtime| {
        !connected(runtime)
    });
    until(&mut runtime, "the connection", connected);
    there.is_old(&mut runtime);
    let plan = runtime.state.everything();
    assert_eq!(plan.updating().count(), 0);
    let skipped: Vec<&str> = plan.skipped().map(|(_, why)| why).collect();
    assert_eq!(skipped, [BY_HAND]);
    assert_eq!(there.release(), Some(OLD));
    // Nothing would stop it with the machine.
    let (pid, _) = there.there.serving().expect("it runs");
    let ended = std::process::Command::new("kill")
        .arg(pid.to_string())
        .status()
        .expect("kill");
    assert!(ended.success());
}
