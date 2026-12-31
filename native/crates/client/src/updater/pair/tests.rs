//! The app and the server beside it, as scripts that stand for both.

use std::os::unix::fs::symlink;
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::super::swap::tests::{
    BROKEN, GOOD, NEW, OLD, Script, Tried, program, put, readme, starting,
};
use super::super::swap::{
    self, Here, Outcome, Start, Step, has_its_server, not_applied, prepare, runs,
};
use super::super::{LINUX, MAC, unpack};
use super::*;

const DATA: &str = "66";

/// A server of `version` whose data are at `data`.
fn stands_in(version: &str, data: &str) -> String {
    let head = String::from_utf8_lossy(STAND_IN);
    format!("{head}[ \"$1 $2\" = 'service last-migration' ] && echo {data} && exit\n# {version}\n")
}

/// The app with `now` beside it, and a new version of it with the server `next`.
fn tried_with(new: &str, now: Option<&str>, next: Option<&str>) -> Tried {
    let mut tried = Tried::new(new);
    let folder = tried.folder();
    let pair = pair(&tried);
    if let Some(now) = now {
        put(&pair.installed, now);
    }
    if let Some(next) = next {
        put(&pair.staged, next);
    }
    tried.ready.seal = unpack::seal(&folder.next()).unwrap();
    drop(folder);
    tried
}

fn tried(then: &str) -> Tried {
    let (now, next) = (stands_in(OLD, DATA), stands_in(NEW, DATA));
    tried_with(&program(NEW, then), Some(&now), Some(&next))
}

fn pair(tried: &Tried) -> Pair {
    let next = tried.home.path().join(".talia-desktop.update/next");
    Pair::of(LINUX, &tried.app, &next.join(LINUX.top).join(LINUX.app)).unwrap()
}

/// The version of the server beside the app.
fn server_of(tried: &Tried) -> String {
    let text = std::fs::read_to_string(pair(tried).installed).unwrap();
    text.trim_end().rsplit("# ").next().unwrap().to_owned()
}

fn both(tried: &Tried) -> (String, String) {
    (tried.version(), server_of(tried))
}

fn both_are(version: &str) -> (String, String) {
    (version.to_owned(), version.to_owned())
}

/// The starts of the app by a person, after the watcher was cut off, until a version stays: each
/// that goes on has its own server beside it.
fn settled(tried: &Tried, new_shows_itself: bool) -> String {
    for _ in 1..6 {
        let version = tried.version();
        let start = starting(LINUX, &tried.app, &version);
        assert_eq!(server_of(tried), tried.version(), "{start:?}");
        assert!(has_its_server(LINUX, &tried.app, &tried.version()));
        match start {
            Start::Before => assert_eq!(tried.version(), OLD),
            Start::Tell if !new_shows_itself => {}
            Start::Tell => {
                assert!(runs(LINUX, &tried.app));
                return version;
            }
            Start::GoOn => return version,
        }
    }
    panic!("no version stays");
}

fn nothing_is_left(tried: &Tried) {
    let folder = tried.folder();
    assert!(!folder.next().exists());
    assert!(!folder.path().join("trying.json").exists());
}

#[test]
fn the_app_and_its_server_are_replaced_together() {
    let tried = tried(GOOD);
    std::fs::write(tried.home.path().join("README.md"), readme(OLD)).unwrap();
    assert_eq!(tried.finish(&Script::default()), Outcome::Runs);
    assert_eq!(both(&tried), both_are(NEW));
    nothing_is_left(&tried);
    // The papers came along, so the folder of the new version was gone through.
    let words = std::fs::read_to_string(tried.home.path().join("README.md"));
    assert_eq!(words.unwrap(), readme(NEW));
}

#[test]
fn a_version_that_does_not_start_takes_its_server_with_it() {
    let tried = tried(BROKEN);
    assert!(matches!(
        tried.finish(&Script::default()),
        Outcome::Before(Failure::DoesNotStart(_))
    ));
    assert_eq!(both(&tried), both_are(OLD));
    assert_eq!(tried.starts(), [NEW, OLD]);
    nothing_is_left(&tried);
}

#[test]
fn cut_off_anywhere_the_next_start_has_the_app_and_the_server_of_one_version() {
    let steps = [
        Step::Checked,
        Step::Noted,
        Step::ServerSwapped,
        Step::Swapped,
        Step::Started,
        Step::Runs,
        Step::SwappedBack,
        Step::Settled,
    ];
    for is_good in [true, false] {
        for step in steps {
            let tried = tried(if is_good { GOOD } else { BROKEN });
            let world = Script::cut_at(step);
            let _ = catch_unwind(AssertUnwindSafe(|| tried.finish(&world)));
            // There is one state between the two, and in it the app is the one before.
            let half = (OLD.to_owned(), NEW.to_owned());
            let between = matches!(
                (step, is_good),
                (Step::ServerSwapped, _) | (Step::SwappedBack, false)
            );
            assert_eq!(both(&tried) == half, between, "{step:?} {is_good}");
            assert!(between || both(&tried).0 == both(&tried).1);
            let knows = has_its_server(LINUX, &tried.app, &tried.version());
            assert_eq!(knows, !between, "{step:?} {is_good}");
            let swapped = !matches!(step, Step::Checked | Step::Noted | Step::ServerSwapped);
            let stays = if is_good && swapped { NEW } else { OLD };
            assert_eq!(settled(&tried, is_good), stays, "{step:?} {is_good}");
            assert_eq!(both(&tried), both_are(stays), "{step:?} {is_good}");
            assert_eq!(settled(&tried, is_good), stays);
            // Before the note nothing had begun: the download is looked at again when it is wanted.
            if step != Step::Checked {
                nothing_is_left(&tried);
            }
        }
    }
}

#[test]
fn a_swap_that_fails_leaves_the_pair_before() {
    for stuck in [(|swap| swap == 1) as fn(usize) -> bool, |swap| swap == 2] {
        let tried = tried(GOOD);
        let world = Script::stuck(stuck);
        let done = tried.finish(&world);
        assert!(
            matches!(done, Outcome::Before(Failure::Folder(_))),
            "{done:?}"
        );
        assert_eq!(both(&tried), both_are(OLD));
        assert_eq!(tried.starts(), [OLD]);
        assert!(not_applied(&tried.app, OLD).is_some());
        nothing_is_left(&tried);
    }
}

#[test]
fn a_server_that_cannot_be_put_back_is_not_started_and_the_next_start_puts_it_back() {
    for (stuck, new) in [
        // The app stays, and its server does not come back; and both were there, and only the app
        // came back.
        ((|swap| swap >= 2) as fn(usize) -> bool, GOOD),
        (|swap| swap >= 4, BROKEN),
    ] {
        let tried = tried(new);
        let world = Script::stuck(stuck);
        assert!(matches!(tried.finish(&world), Outcome::Before(_)));
        assert_eq!(both(&tried), (OLD.to_owned(), NEW.to_owned()));
        assert!(!has_its_server(LINUX, &tried.app, OLD));
        // The one before is still there, and no download is begun over it.
        let kept = std::fs::read_to_string(pair(&tried).staged).unwrap();
        assert_eq!(kept, stands_in(OLD, DATA));
        assert_eq!(settled(&tried, false), OLD);
        assert_eq!(both(&tried), both_are(OLD));
        nothing_is_left(&tried);
    }
}

/// Its window came in the last moment before it was ended for having shown none.
#[test]
fn a_version_that_shows_itself_as_it_is_ended_stays_and_is_started_again() {
    let late = "[ -e \"$folder/first-start\" ] || exit 0\n\
                trap 'rm \"$folder/first-start\"; exit 1' TERM\n\
                while :; do sleep 0.02; done";
    let tried = tried(late);
    assert_eq!(tried.finish(&Script::default()), Outcome::Runs);
    assert_eq!(both(&tried), both_are(NEW));
    assert_eq!(not_applied(&tried.app, OLD), None);
    nothing_is_left(&tried);
    // Nobody waits for the second start.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while tried.starts() != [NEW, NEW] {
        assert!(std::time::Instant::now() < until, "{:?}", tried.starts());
        std::thread::yield_now();
    }
}

/// Its server may have taken up the data: whatever is wrong with the files, the one before does not
/// come back.
#[test]
fn a_version_that_has_shown_itself_never_goes_back() {
    for has_its_own in [true, false] {
        let tried = tried(GOOD);
        let world = Script::cut_at(Step::Runs);
        let _ = catch_unwind(AssertUnwindSafe(|| tried.finish(&world)));
        let pair = pair(&tried);
        super::super::place::exchange(&pair.installed, &pair.staged).unwrap();
        if !has_its_own {
            std::fs::write(&pair.staged, "half").unwrap();
        }
        for _ in 0..3 {
            assert_eq!(starting(LINUX, &tried.app, NEW), Start::GoOn);
            assert_eq!(tried.version(), NEW);
            // Where its own cannot be had, the other one is not started.
            assert_eq!(has_its_server(LINUX, &tried.app, NEW), has_its_own);
        }
        assert_eq!(server_of(&tried) == NEW, has_its_own);
    }
}

/// The folder of the update cannot be written to any more, and the new version cannot say that it
/// runs.
#[test]
fn a_version_that_cannot_say_that_it_runs_gives_way_to_the_one_before() {
    use std::os::unix::fs::PermissionsExt as _;

    let tried = tried(GOOD);
    let world = Script::cut_at(Step::Swapped);
    let _ = catch_unwind(AssertUnwindSafe(|| tried.finish(&world)));
    let folder = tried.home.path().join(".talia-desktop.update");
    let rights = |mode| {
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    rights(0o500);
    // So its server is not started.
    assert!(!runs(LINUX, &tried.app));
    // The next start is not the same again, or there would never be a server.
    assert_eq!(starting(LINUX, &tried.app, NEW), Start::Before);
    for _ in 0..2 {
        assert_eq!(both(&tried), both_are(OLD));
        assert_eq!(starting(LINUX, &tried.app, OLD), Start::GoOn);
        assert!(has_its_server(LINUX, &tried.app, OLD));
    }
    rights(0o700);
    assert_eq!(settled(&tried, true), OLD);
    nothing_is_left(&tried);
}

/// A disk may keep the two steps in the other order when the power goes.
#[test]
fn a_new_app_beside_the_server_before_gets_its_own() {
    let cut = || {
        let tried = tried(GOOD);
        let world = Script::cut_at(Step::Swapped);
        let _ = catch_unwind(AssertUnwindSafe(|| tried.finish(&world)));
        let pair = pair(&tried);
        super::super::place::exchange(&pair.installed, &pair.staged).unwrap();
        assert_eq!(both(&tried), (NEW.to_owned(), OLD.to_owned()));
        assert!(!has_its_server(LINUX, &tried.app, NEW));
        tried
    };
    let tried = cut();
    assert_eq!(settled(&tried, true), NEW);
    assert_eq!(both(&tried), both_are(NEW));
    // Where its own is gone, the app goes back to the one that is there.
    let tried = cut();
    std::fs::write(pair(&tried).staged, "half").unwrap();
    assert_eq!(starting(LINUX, &tried.app, NEW), Start::Before);
    assert_eq!(both(&tried), both_are(OLD));
    nothing_is_left(&tried);
}

#[test]
fn a_server_that_did_not_change_is_no_half_done_update() {
    let same = stands_in("either", DATA);
    for step in [Step::ServerSwapped, Step::Swapped] {
        let tried = tried_with(&program(NEW, GOOD), Some(&same), Some(&same));
        let world = Script::cut_at(step);
        let _ = catch_unwind(AssertUnwindSafe(|| tried.finish(&world)));
        let version = tried.version();
        assert!(has_its_server(LINUX, &tried.app, &version));
        assert_ne!(starting(LINUX, &tried.app, &version), Start::Before);
        assert_eq!(server_of(&tried), "either");
    }
}

#[test]
fn what_the_person_put_there_since_is_left_alone() {
    let tried = tried(GOOD);
    let world = Script::cut_at(Step::ServerSwapped);
    let _ = catch_unwind(AssertUnwindSafe(|| tried.finish(&world)));
    put(&pair(&tried).installed, &stands_in("theirs", DATA));
    assert_eq!(starting(LINUX, &tried.app, OLD), Start::GoOn);
    assert_eq!(both(&tried), (OLD.to_owned(), "theirs".to_owned()));
}

#[test]
fn an_app_without_a_server_gets_none_and_what_only_has_the_name_stays() {
    let next = stands_in(NEW, DATA);
    let update = |tried: &Tried| {
        // Its papers are the download's, and are renewed.
        std::fs::write(tried.home.path().join("README.md"), readme(OLD)).unwrap();
        // Also where the archive has a server and this app does not take it.
        assert_eq!(tried.finish(&Script::default()), Outcome::Runs);
        assert_eq!(tried.version(), NEW);
        nothing_is_left(tried);
    };
    let tried = tried_with(&program(NEW, GOOD), None, Some(&next));
    update(&tried);
    assert!(!pair(&tried).installed.exists());

    // The launcher of `talia install`, or a person's own script.
    let launcher = "#!/bin/sh\nexec '/x/talia-app/talia' \"$@\"\n";
    let tried = tried_with(&program(NEW, GOOD), Some(launcher), Some(&next));
    update(&tried);
    let kept = std::fs::read_to_string(pair(&tried).installed).unwrap();
    assert_eq!(kept, launcher);

    // The terminal's command.
    let tried = tried_with(&program(NEW, GOOD), None, Some(&next));
    let elsewhere = tried.home.path().join("elsewhere/talia");
    put(&elsewhere, &stands_in(OLD, DATA));
    symlink(&elsewhere, pair(&tried).installed).unwrap();
    update(&tried);
    assert_eq!(
        std::fs::read_link(pair(&tried).installed).unwrap(),
        elsewhere
    );
    assert_eq!(server_of(&tried), OLD);

    // A download of the server, which has its web app beside it.
    let tried = tried_with(
        &program(NEW, GOOD),
        Some(&stands_in(OLD, DATA)),
        Some(&next),
    );
    put(&tried.home.path().join("web/index.html"), "");
    update(&tried);
    assert_eq!(server_of(&tried), OLD);
}

#[test]
fn a_server_that_does_not_fit_leaves_both_as_they_are() {
    let (now, next) = (stands_in(OLD, DATA), stands_in(NEW, DATA));
    let silent = String::from_utf8_lossy(STAND_IN).into_owned() + "exit 1\n# 0.1.0\n";
    let older = stands_in(NEW, "65");
    for (now, next, why) in [
        (&now, None, "holds no server"),
        (&now, Some(&silent), "does not start"),
        (&now, Some(&older), "newer than the one of version 0.2.0"),
        (&silent, Some(&next), "does not answer as talia's server"),
    ] {
        let next = next.map(String::as_str);
        let tried = tried_with(&program(NEW, GOOD), Some(now), next);
        let refused = prepare(LINUX, &tried.app, OLD, &tried.ready, &Script::default());
        let refused = refused.unwrap_err().to_string();
        assert!(refused.contains(why), "{refused}");
        let Outcome::Before(refused) = tried.finish(&Script::default()) else {
            panic!("{why}");
        };
        assert!(refused.to_string().contains(why), "{refused}");
        assert_eq!(both(&tried), both_are(OLD), "{why}");
        assert_eq!(tried.starts(), [OLD]);
        nothing_is_left(&tried);
    }
}

#[test]
fn a_server_that_cannot_be_read_is_not_taken_for_none() {
    use std::os::unix::fs::PermissionsExt as _;

    let tried = tried(GOOD);
    let server = pair(&tried).installed;
    let rights = |mode| {
        std::fs::set_permissions(&server, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    rights(0o100);
    let refused = prepare(LINUX, &tried.app, OLD, &tried.ready, &Script::default());
    let refused = refused.unwrap_err().to_string();
    assert!(
        refused.contains("`talia` beside it cannot be read"),
        "{refused}"
    );
    assert!(matches!(
        tried.finish(&Script::default()),
        Outcome::Before(Failure::Place(_))
    ));
    rights(0o755);
    assert_eq!(both(&tried), both_are(OLD));
}

#[test]
fn a_server_of_somebody_else_keeps_its_program() {
    let served = Script::served(|_| true);
    let tried = tried(GOOD);
    let refused = prepare(LINUX, &tried.app, OLD, &tried.ready, &served);
    assert_eq!(refused.unwrap_err(), Failure::Served);
    // What was fetched is still there for the next press.
    assert!(tried.folder().next().exists());
    // It was started after the press.
    assert_eq!(tried.finish(&served), Outcome::Before(Failure::Served));
    assert_eq!(both(&tried), both_are(OLD));
    // One beside an app that has no server of its own is nobody's business.
    let tried = tried_with(&program(NEW, GOOD), None, None);
    assert_eq!(tried.finish(&served), Outcome::Runs);
}

/// The person starts `talia` from the new file while the version before is to come back.
#[test]
fn going_back_leaves_the_file_of_somebodys_server_until_it_has_ended() {
    let tried = tried(BROKEN);
    let world = Script::served(|swaps| swaps >= 2);
    assert!(matches!(tried.finish(&world), Outcome::Before(_)));
    // The next start finds it running as well.
    for _ in 0..2 {
        assert_eq!(both(&tried), (OLD.to_owned(), NEW.to_owned()));
        // And the app starts none beside it.
        assert!(!has_its_server(LINUX, &tried.app, OLD));
        let served = Script::served(|_| true);
        let start = swap::starting(LINUX, &tried.app, OLD, &served);
        assert_eq!(start, Start::GoOn);
    }
    // It has ended.
    assert_eq!(settled(&tried, false), OLD);
    assert_eq!(both(&tried), both_are(OLD));
    nothing_is_left(&tried);
}

/// With real processes, as only their files tell whose they are.
#[cfg(target_os = "linux")]
#[test]
fn a_server_is_found_by_the_file_it_runs_from() {
    use std::io::Write as _;
    use std::process::{Command, Stdio};

    let home = tempfile::tempdir().unwrap();
    let start = |name: &str, given: &[&str]| {
        let program = home.path().join(name);
        std::fs::copy("/bin/cat", &program).unwrap();
        let mut child = loop {
            let mut one = Command::new(&program);
            let one = one.args(given).stdin(Stdio::piped()).stdout(Stdio::piped());
            match one.stderr(Stdio::null()).spawn() {
                // Another test starts a program at this moment.
                Err(error) if error.kind() == io::ErrorKind::ExecutableFileBusy => {}
                done => break done.unwrap(),
            }
        };
        // It is started when `spawn` returns, but the system may not tell yet with what words. Once it
        // gives back what it is given, it does.
        child.stdin.as_mut().unwrap().write_all(b"!").unwrap();
        child.stdout.as_mut().unwrap().read_exact(&mut [0]).unwrap();
        (program, child)
    };
    let (server, mut serving) = start("talia", &[]);
    // The program finds no file of the first name, and then waits.
    for (first, is_server) in [
        (".", true),
        ("/some/folder", true),
        ("projects", true),
        ("serve", true),
        ("start", true),
        ("thread", false),
        ("status", false),
        ("__document-text", false),
        ("acp-mcp-bridge", false),
    ] {
        let (program, mut child) = start("other", &[first, "-"]);
        assert_eq!(is_served(&program, None), is_server, "{first}");
        child.kill().unwrap();
        child.wait().unwrap();
        std::fs::remove_file(program).unwrap();
    }
    let ends = home.path().join("other");
    std::fs::copy("/bin/cat", &ends).unwrap();
    assert!(is_served(&server, None));
    assert!(!is_served(&server, Some(serving.id())));
    // One that an app started which is gone runs on, and does not keep the version before away.
    let store = crate::Store::new(home.path().join("store"));
    let here = Here::new(LINUX).store(store.clone());
    let mut gone = Command::new("/bin/true").spawn().unwrap();
    gone.wait().unwrap();
    for (by, is_somebodys) in [
        (None, true),
        (Some(std::process::id()), true),
        (Some(gone.id()), false),
    ] {
        let marker = crate::first_run::Marker {
            pid: Some(serving.id()),
            by,
            ..Default::default()
        };
        marker.write(&store).unwrap();
        assert_eq!(here.is_somebodys(&server), is_somebodys, "{by:?}");
        assert!(here.is_served(&server));
    }
    // The same bytes in another file.
    assert!(!is_served(&ends, None));
    serving.kill().unwrap();
    serving.wait().unwrap();
    assert!(!is_served(&server, None));
}

/// Who gives the server a new command has to name it in [`COMMANDS`]: else a terminal in which it runs
/// counts as somebody's server and keeps the update away.
#[test]
fn every_command_of_the_server_is_known() {
    let options = include_str!("../../../../../../crates/talia-server/src/options.rs");
    let main = include_str!("../../../../../../crates/talia-server/src/main.rs");
    let cli = include_str!("../../../../../../crates/talia-cli/src/lib.rs");
    let helpers = [
        include_str!("../../../../../../crates/talia-documents/src/child.rs"),
        include_str!("../../../../../../crates/talia-sign-ins/src/chatgpt/token.rs"),
        include_str!("../../../../../../crates/talia-pages/src/child.rs"),
        include_str!("../../../../../../crates/talia-acp-bridge/src/lib.rs"),
    ];
    let quoted = |text: &str, before: &str| -> Vec<String> {
        { text.split(before).skip(1) }
            .map(|rest| rest.split('"').next().unwrap().to_owned())
            .collect()
    };
    // One of the four is the bridge's two.
    assert_eq!(main.matches("Some(first) if ").count(), helpers.len());
    let (_, cli) = cli.split_once("\nasync fn command(").unwrap();
    let mut all = quoted(options, "first == \"");
    all.extend(quoted(cli, "Some(\""));
    for (helper, names) in helpers.iter().zip([
        &["COMMAND"][..],
        &["COMMAND"],
        &["COMMAND"],
        &["BRIDGE", "CALL"],
    ]) {
        for name in names {
            all.extend(quoted(helper, &format!("pub const {name}: &str = \"")));
        }
    }
    all.sort();
    all.dedup();
    let mut known = COMMANDS.map(str::to_owned);
    known.sort();
    assert_eq!(all, known);
}

#[test]
fn a_mac_has_no_second_file() {
    let home = tempfile::tempdir().unwrap();
    let app = home.path().join("talia.app");
    put(&home.path().join("talia"), &stands_in(OLD, DATA));
    assert!(Pair::of(MAC, &app, &app).is_none());
    assert_eq!(server(MAC, &app).unwrap(), None);
    let inside = Some(app.join("Contents/MacOS/talia"));
    assert_eq!(MAC.server(&app), inside);
    let beside = home.path().join("talia-desktop");
    assert_eq!(LINUX.server(&beside), Some(home.path().join("talia")));
    // An app of the server's name is not its own server.
    assert_eq!(LINUX.server(&home.path().join("talia")), None);
}
