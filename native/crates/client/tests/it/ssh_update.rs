//! The server that this app started on another machine is replaced there by a newer release. The
//! other machine is a folder with two of them; `talia update` alone is a stand-in, which reaches
//! no network. What stops the server, starts the next one and goes back is talia's own.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::json;
use talia_native_client::http;
use talia_native_client::ssh::{Link, SshError, Target, Updating};
use talia_native_testing::PATIENCE;
use talia_native_testing::over_ssh::{NEW, OLD, TwoReleases};

use crate::ssh::{PHRASE, Scripted, Sshd, connect};

const APP: &str = "0123456789abcdef";

fn until<T>(what: &str, mut there: impl FnMut() -> Option<T>) -> T {
    let started = Instant::now();
    loop {
        if let Some(it) = there() {
            return it;
        }
        assert!(started.elapsed() < PATIENCE, "{what}: never");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn devbox() -> Target {
    Target::typed("devbox", "", "").expect("a target")
}

/// Signed in, with the older server started by this app.
fn started(scripted: &Scripted) -> (Link, TwoReleases, u32) {
    let there = TwoReleases::new(&scripted.there());
    let link = connect(&scripted.options(), &devbox(), |_, _| String::new()).expect("connected");
    link.server(APP, false).expect("a server");
    assert!(link.owns());
    let (pid, release) = there.serving().expect("it runs");
    assert_eq!(release, OLD);
    (link, there, pid)
}

/// How the update ended.
fn end(link: &Link, id: &str) -> Updating {
    until("the end", || {
        let how = link.look(APP, id, NEW).expect("an answer");
        (how != Updating::Runs).then_some(how)
    })
}

/// This app's record is of the server that runs, which answers and is stopped with the machine.
fn is_this_apps(link: &Link, home: &Path, there: &TwoReleases) {
    let port = link.server(APP, false).expect("its port");
    assert!(link.owns());
    let door = link.door(port).expect("a door");
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let asked = runtime.block_on(http::environment(&door.origin()));
    asked.expect("the server, through the door");
    let (pid, _) = there.serving().expect("it runs");
    let note = home.join(".talia/ssh-launch").join(APP).join("server.pid");
    let noted = std::fs::read_to_string(note).expect("the note");
    assert_eq!(noted.trim(), pid.to_string());
    link.stop_server(APP).expect("stopped");
    until("its end", || there.serving().is_none().then_some(()));
}

#[test]
fn its_machine_brings_the_server_to_the_newer_release() {
    let scripted = Scripted::new(json!({}));
    let (link, there, old) = started(&scripted);
    let port = link.server(APP, false).expect("its port");
    link.update(APP, "one", NEW).expect("taken on");
    // The answer was lost, and it is asked again: nothing is begun twice.
    link.update(APP, "one", NEW).expect("known");
    assert_eq!(end(&link, "one"), Updating::Done);
    link.update(APP, "one", NEW).expect("known still");
    let base = scripted.there().join(".talia");
    let ran = format!("update --yes --base-dir {}", base.display());
    assert_eq!(there.updates(), [ran]);
    let (new, release) = there.serving().expect("it runs");
    assert_eq!(release, NEW);
    assert_ne!(new, old);
    // Of an update that it has not heard of it says so.
    assert_eq!(link.look(APP, "two", NEW), Ok(Updating::Lost));
    // It is where its clients know it, although nobody chose the port.
    assert_eq!(link.server(APP, false), Ok(port));
    is_this_apps(&link, &scripted.there(), &there);
}

#[test]
fn a_new_version_that_does_not_start_leaves_the_old_one_and_can_be_tried_again() {
    let scripted = Scripted::new(json!({}));
    let (link, there, _) = started(&scripted);
    there.new_one_starts(false);
    link.update(APP, "one", NEW).expect("taken on");
    let Updating::Failed(why) = end(&link, "one") else {
        panic!("it did not fail");
    };
    assert!(why.contains("The version before runs again."), "{why}");
    assert!(why.contains("This version does not start."), "{why}");
    assert_eq!(there.serving().expect("it runs").1, OLD);
    assert_eq!(there.installed(), Some(OLD));

    there.new_one_starts(true);
    link.update(APP, "two", NEW).expect("taken on");
    assert_eq!(end(&link, "two"), Updating::Done);
    assert_eq!(there.serving().expect("it runs").1, NEW);
    is_this_apps(&link, &scripted.there(), &there);
}

#[test]
fn a_download_that_fails_restarts_nothing_and_says_why() {
    let scripted = Scripted::new(json!({}));
    let (link, there, old) = started(&scripted);
    there.set("no-network", true);
    link.update(APP, "one", NEW).expect("taken on");
    let why = Updating::Failed("Could not reach the list of releases.".to_owned());
    assert_eq!(end(&link, "one"), why);
    there.set("no-network", false);

    there.set("no-news", true);
    link.update(APP, "two", NEW).expect("taken on");
    let why = format!(
        "talia {NEW} is not among the releases for that machine yet. Try again in a while."
    );
    assert_eq!(end(&link, "two"), Updating::Failed(why));
    there.set("no-news", false);

    // What is installed is older than what this app goes to: it is not started either.
    link.update(APP, "three", "0.1.0-rehearsal.41")
        .expect("taken on");
    let how = until("the end", || {
        let how = link.look(APP, "three", "0.1.0-rehearsal.41");
        how.ok().filter(|how| *how != Updating::Runs)
    });
    let Updating::Failed(why) = how else {
        panic!("{how:?}");
    };
    assert!(why.contains("Nothing was changed."), "{why}");
    assert_eq!(there.installed(), Some(OLD));
    assert_eq!(there.serving(), Some((old, OLD)));
}

/// The real `ssh` and `sshd`: whatever the end of a connection does to what it started.
#[test]
fn the_update_goes_on_when_the_connection_is_lost() {
    let Some(sshd) = Sshd::start() else {
        return;
    };
    let target = Target::typed("testbox", "", "").expect("a target");
    let sign_in = || {
        connect(&sshd.options(), &target, |_, words| {
            let yes = words.contains("(yes/no");
            if yes { "yes" } else { PHRASE }.to_owned()
        })
        .expect("connected")
    };
    let there = TwoReleases::new(&sshd.there());
    let link = sign_in();
    link.server(APP, false).expect("a server");
    let (old, _) = there.serving().expect("it runs");
    there.set("slow", true);
    link.update(APP, "one", NEW).expect("taken on");
    until("the download", || {
        (!there.updates().is_empty()).then_some(())
    });
    drop(link);
    there.set("slow", false);
    let new = until("the new server", || {
        there.serving().filter(|(_, release)| *release == NEW)
    });
    assert_ne!(new.0, old);
    let link = sign_in();
    link.server(APP, false).expect("its port");
    assert_eq!(end(&link, "one"), Updating::Done);
    is_this_apps(&link, &sshd.there(), &there);
}

#[test]
fn no_server_is_started_beside_one_that_is_being_replaced() {
    let scripted = Scripted::new(json!({}));
    let there = TwoReleases::new(&scripted.there());
    let link = connect(&scripted.options(), &devbox(), |_, _| String::new()).expect("connected");
    // What is at it is told by its number and its words.
    let mut other = std::process::Command::new("sh")
        .args(["-c", "sleep 3; :", "talia", "service", "finish-by-hand"])
        .spawn()
        .expect("a program");
    let state = scripted.there().join(".talia/userdata");
    std::fs::create_dir_all(&state).expect("a folder");
    let mark = state.join("self-update.pid");
    std::fs::write(&mark, format!("{}\n", other.id())).expect("the mark");
    let waits = std::thread::spawn(move || {
        let ended = other.wait().expect("it ends");
        (ended.success(), Instant::now())
    });
    link.server(APP, false).expect("a server");
    let now = Instant::now();
    let (well, ended) = waits.join().expect("waited");
    assert!(well && ended <= now, "it was started before the end");
    // The mark of one that has ended holds nobody up.
    assert!(mark.exists());
    assert_eq!(there.serving().expect("it runs").1, OLD);
}

/// Nothing on that machine would go on by itself.
#[test]
fn an_update_whose_program_is_killed_is_finished_at_the_next_connection() {
    let scripted = Scripted::new(json!({}));
    let (link, there, old) = started(&scripted);
    there.set("stuck", true);
    link.update(APP, "one", NEW).expect("taken on");
    // The old server is stopped and the new one started, which is not ready.
    let new = until("the new server", || {
        there.noted_server(APP).filter(|pid| *pid != old)
    });
    let updater = there.updater().expect("it looks after it");
    let killed = std::process::Command::new("kill")
        .args(["-9", &updater.to_string()])
        .status();
    assert!(killed.expect("kill").success());
    until("its end", || there.updater().is_none().then_some(()));
    // Nobody hears that this one does not start.
    there.new_one_starts(false);
    there.set("stuck", false);
    until("the end of the new server", || {
        (there.noted_server(APP) != Some(new)).then_some(())
    });
    assert_eq!((there.serving(), there.installed()), (None, Some(NEW)));

    until("the server", || match link.server(APP, false) {
        Err(SshError::Updating(_)) => None,
        reached => Some(reached.expect("its port")),
    });
    assert_eq!(there.serving().expect("it runs").1, OLD);
    assert_eq!(there.installed(), Some(OLD));
    is_this_apps(&link, &scripted.there(), &there);
}

/// It ends with the test, however that ends.
struct Ends(std::process::Child);

impl Drop for Ends {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// What is on record is this app's server no more: its number is that of a talia with other data,
/// whose folder's name begins the same.
#[test]
fn another_talia_is_neither_stopped_nor_asked_for_its_port() {
    let scripted = Scripted::new(json!({}));
    let there = TwoReleases::new(&scripted.there());
    let base = scripted.there().join(".talia");
    let own = base.join("ssh-launch").join(APP);
    std::fs::create_dir_all(&own).expect("a folder");
    std::fs::create_dir_all(base.join("userdata")).expect("a folder");
    let other = std::process::Command::new("sh")
        .args(["-c", "while :; do sleep 0.1; done", "serve", "--base-dir"])
        .arg(scripted.there().join(".talia-2"))
        .args(["--host", "127.0.0.1"])
        .spawn()
        .expect("a program");
    let mut other = Ends(other);
    let pid = other.0.id();
    std::fs::write(own.join("server.pid"), format!("{pid}\n")).expect("the note");
    let record = format!("{{\"version\":1,\"pid\":{pid},\"port\":1}}");
    std::fs::write(base.join("userdata/server-runtime.json"), record).expect("the record");
    let journal = base.join("userdata/self-update.json");
    std::fs::write(journal, "{\"status\":\"begun\"}").expect("the journal");
    let link = connect(&scripted.options(), &devbox(), |_, _| String::new()).expect("connected");
    assert!(link.stop_server(APP).is_err());
    // As after the port on record did not answer, and with an update that was cut off.
    assert_ne!(link.server(APP, true).expect("a server"), 1);
    assert_eq!(there.serving().expect("it runs").1, OLD);
    is_this_apps(&link, &scripted.there(), &there);
    assert!(other.0.try_wait().expect("asked").is_none(), "it was ended");
}

/// The script and the program that puts the newer server there write its folder in two ways then.
#[test]
fn a_home_that_ends_in_a_slash_changes_nothing() {
    let scripted = Scripted::new(json!({ "ends": "/" }));
    let (link, there, _) = started(&scripted);
    link.update(APP, "one", NEW).expect("taken on");
    assert_eq!(end(&link, "one"), Updating::Done);
    assert_eq!(there.serving().expect("it runs").1, NEW);
    is_this_apps(&link, &scripted.there(), &there);
}

/// The number of a program that ended is another one's by now, and nothing says so but `/proc`.
#[test]
fn an_old_mark_holds_nobody_up_where_there_is_no_ps() {
    if !Path::new("/proc/self/cmdline").exists() {
        return;
    }
    let scripted = Scripted::new(json!({ "absent": ["ps"] }));
    let there = TwoReleases::new(&scripted.there());
    let state = scripted.there().join(".talia/userdata");
    std::fs::create_dir_all(&state).expect("a folder");
    let mark = format!("{}\n", std::process::id());
    std::fs::write(state.join("self-update.pid"), mark).expect("the mark");
    let link = connect(&scripted.options(), &devbox(), |_, _| String::new()).expect("connected");
    link.server(APP, false).expect("a server");
    assert_eq!(there.serving().expect("it runs").1, OLD);
}

/// Why the machine does not do it. Nothing is fetched then.
fn refused(link: &Link, there: &TwoReleases, app: &str) -> String {
    let Err(SshError::Refused(why)) = link.update(app, "no", NEW) else {
        panic!("not refused");
    };
    assert!(there.updates().is_empty(), "{:?}", there.updates());
    why
}

#[test]
fn a_server_that_something_else_looks_after_is_left() {
    let scripted = Scripted::new(json!({}));
    let (link, there, old) = started(&scripted);
    // Of another app.
    let why = refused(&link, &there, "ffff");
    assert_eq!(
        why,
        "The talia that runs there was not started by this app."
    );
    link.server("ffff", false).expect("its port");
    assert!(!link.owns());

    let unit = scripted.there().join(".config/systemd/user/talia.service");
    std::fs::create_dir_all(unit.parent().expect("a folder")).expect("a folder");
    std::fs::write(&unit, "").expect("a unit");
    let why = refused(&link, &there, APP);
    assert!(why.contains("its background service is installed"), "{why}");
    std::fs::remove_file(unit).expect("removed");

    // Its version is not among the installed ones any more.
    let apps = scripted.there().join(".local/share/talia-apps");
    std::fs::rename(&apps, scripted.there().join("elsewhere")).expect("moved");
    let there = TwoReleases::new(&scripted.there());
    let why = refused(&link, &there, APP);
    assert!(why.contains("is not the installed one"), "{why}");
    assert_eq!(there.serving(), Some((old, OLD)));
}

#[test]
fn a_machine_that_an_organization_manages_is_left() {
    let root = tempfile::tempdir().expect("a folder");
    let scripted = Scripted::new(json!({ "root": root.path() }));
    let (link, there, old) = started(&scripted);
    let folder = root.path().join("etc/t3code");
    std::fs::create_dir_all(&folder).expect("a folder");
    std::fs::write(folder.join("policy.json"), "{}").expect("a policy");
    let why = refused(&link, &there, APP);
    assert!(
        why.starts_with("An organization manages that machine"),
        "{why}"
    );
    assert_eq!(there.serving(), Some((old, OLD)));
}

#[test]
fn nothing_but_a_release_gets_into_a_command() {
    let scripted = Scripted::new(json!({}));
    let link = connect(&scripted.options(), &devbox(), |_, _| String::new()).expect("connected");
    let runs = scripted.runs().len();
    for (id, goal) in [
        ("one", "0.1.0; touch it"),
        ("one", "$(touch it)"),
        ("one", "--channel"),
        ("one", ""),
        ("o'ne", NEW),
        ("", NEW),
    ] {
        let asked = link.update(APP, id, goal);
        assert!(matches!(asked, Err(SshError::Refused(_))), "{id} {goal}");
        assert!(link.look(APP, id, goal).is_err(), "{id} {goal}");
    }
    assert_eq!(scripted.runs().len(), runs);
}
