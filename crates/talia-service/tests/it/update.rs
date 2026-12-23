//! `talia service update`, with the real `scripts/install`.

use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Command as Program;

use talia_service::Command;
use talia_store::{HEAD, Options, StateDir, Store, last_migration};

use crate::machine::{CTRL_C, Machine, told};
use crate::options;

/// As `scripts/package.sh` makes them, with a program that says who it is.
pub fn package(at: &Path, commit: &str) -> PathBuf {
    const PROGRAM: &str = "#!/bin/sh\ncase $1 in\n  --version) cat \"$(dirname \"$0\")/VERSION\" ;;\n  *) echo \"talia service\" ;;\nesac\n";
    std::fs::create_dir_all(at.join("web")).unwrap();
    std::fs::write(at.join("web/index.html"), commit).unwrap();
    std::fs::write(
        at.join("VERSION"),
        format!("talia {commit}\nweb app 1234567\n"),
    )
    .unwrap();
    let program = at.join("talia");
    std::fs::write(&program, PROGRAM).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    at.to_owned()
}

/// As above, of a version that brings this migration.
pub fn package_with(at: &Path, commit: &str, migration: u32) -> PathBuf {
    let made = package(at, commit);
    let program = at.join("talia");
    let says = std::fs::read_to_string(&program)
        .unwrap()
        .replace("  *)", &format!("  service) echo {migration} ;;\n  *)"));
    std::fs::write(program, says).unwrap();
    made
}

pub async fn database(state: &StateDir, migration: u32) {
    let mut options = Options::new(state.clone());
    options.migrate_through = migration;
    Store::open(options).await.unwrap().close().await;
}

pub fn state(machine: &Machine) -> StateDir {
    StateDir::new(machine.base_dir().join("userdata"))
}

pub fn app(machine: &Machine) -> PathBuf {
    machine.home().join(".local/share/talia-app")
}

/// The version that `talia-app` points to.
pub fn installed(machine: &Machine) -> String {
    let folder = app(machine).canonicalize().unwrap();
    folder.file_name().unwrap().to_str().unwrap().to_owned()
}

/// A service of version 1111111, and a package of 2222222.
async fn machine() -> (Machine, PathBuf) {
    let machine = Machine::new();
    std::fs::remove_dir_all(app(&machine)).unwrap();
    package(
        &machine.home().join(".local/share/talia-apps/1111111"),
        "1111111",
    );
    symlink("talia-apps/1111111", app(&machine)).unwrap();
    machine.run(machine.install()).await.unwrap();
    let new = package(&machine.home().join("new package"), "2222222");
    std::fs::remove_file(machine.bin().join("calls")).unwrap();
    told();
    (machine, new)
}

async fn refused(machine: &Machine, package: &Path) -> String {
    let ran = machine.run(Command::Update(package.to_owned())).await;
    ran.unwrap_err().to_string()
}

pub fn count(machine: &Machine, what: &str) -> usize {
    let calls = machine.calls();
    calls.iter().filter(|call| call.contains(what)).count()
}

#[tokio::test]
async fn a_package_is_installed_and_runs() {
    let (machine, new) = machine().await;
    let said = machine.run(Command::Update(new.clone())).await.unwrap();
    assert!(
        said.starts_with("talia is updated and runs again."),
        "{said}"
    );
    assert!(
        said.contains("Before:   talia 1111111, web app 1234567"),
        "{said}"
    );
    let back = "To go back: ~/.local/share/talia-app/talia service update \
                ~/.local/share/talia-apps/1111111\n";
    assert!(said.contains(back), "{said}");
    assert_eq!(installed(&machine), "2222222");
    assert_eq!(count(&machine, "restart talia.service"), 1);

    // Again: there is nothing to do, and nobody is disturbed.
    let said = machine.run(Command::Update(new)).await.unwrap();
    assert_eq!(
        said,
        "talia 2222222, web app 1234567 runs already. Nothing was restarted.\n"
    );
    assert_eq!(count(&machine, "restart talia.service"), 1);

    // The way back that was named.
    let old = machine.home().join(".local/share/talia-apps/1111111");
    machine.run(Command::Update(old)).await.unwrap();
    assert_eq!(installed(&machine), "1111111");
}

#[test]
fn a_failure_after_the_switch_is_not_told_as_not_installed() {
    let home = tempfile::tempdir().unwrap();
    // A version from elsewhere that can be entered but not listed.
    let old = package(&home.path().join("elsewhere"), "1111111");
    std::fs::create_dir_all(home.path().join(".local/share")).unwrap();
    symlink(&old, home.path().join(".local/share/talia-app")).unwrap();
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o111)).unwrap();
    let new = package(&home.path().join("new"), "2222222");

    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install");
    let ran = Program::new("python3")
        .arg("-I")
        .args([&script, &new])
        .arg("--home")
        .arg(home.path())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o755)).unwrap();

    let said = String::from_utf8_lossy(&ran.stdout);
    assert!(ran.status.success(), "{said}");
    assert!(
        said.contains("Note: the new version is installed, in "),
        "{said}"
    );
    let link = home.path().join(".local/share/talia-app");
    assert!(link.canonicalize().unwrap().ends_with("talia-apps/2222222"));
}

#[tokio::test]
async fn a_version_that_does_not_start_makes_room_for_the_one_before() {
    let (machine, new) = machine().await;
    machine.set("bad-version", "2222222");
    machine.set("journal", "it is broken\n");
    let refused = machine.run(Command::Update(new)).await.unwrap_err();
    let refused = refused.to_string();
    assert!(
        refused.starts_with("talia 2222222, web app 1234567 does not start:\n  it is broken\n"),
        "{refused}"
    );
    assert!(
        refused.contains("talia 1111111, web app 1234567 runs again, as before the update."),
        "{refused}"
    );
    assert_eq!(installed(&machine), "1111111");
    assert_eq!(count(&machine, "restart talia.service"), 2);
    assert!(told().contains("Going back to talia 1111111"));
}

#[tokio::test]
async fn when_neither_starts_the_new_one_stays_and_both_reasons_are_said() {
    let (machine, new) = machine().await;
    // Every version has this line.
    machine.set("bad-version", "web app");
    machine.set("journal", "the disk is full\n");
    let refused = machine.run(Command::Update(new)).await.unwrap_err();
    let refused = refused.to_string();
    assert_eq!(refused.matches("the disk is full").count(), 2, "{refused}");
    assert!(
        refused.contains("talia is stopped, and talia 2222222"),
        "{refused}"
    );
    assert_eq!(installed(&machine), "2222222");
    assert!(machine.calls().last().unwrap().contains("stop"));
}

#[tokio::test]
async fn a_version_that_fails_after_it_migrated_leaves_the_database_from_before() {
    let (machine, _) = machine().await;
    let state = state(&machine);
    database(&state, HEAD - 1).await;
    let migrated = machine.bin().join("migrated");
    std::fs::create_dir(&migrated).unwrap();
    database(&StateDir::new(&migrated), HEAD).await;
    machine.set("migrated/number", &HEAD.to_string());
    machine.set("bad-version", "2222222");
    let new = package_with(&machine.home().join("new"), "2222222", HEAD);

    // First the migration itself fails: there is a copy, and nothing has changed.
    let ready = migrated.join("statev2.sqlite");
    std::fs::rename(&ready, migrated.join("later")).unwrap();
    let told = refused(&machine, &new).await;
    assert!(told.contains("runs again, as before the update."), "{told}");
    assert!(!told.contains("database"), "{told}");
    assert_eq!(last_migration(&state).unwrap(), Some(HEAD - 1));
    std::fs::rename(migrated.join("later"), ready).unwrap();

    let refused = refused(&machine, &new).await;
    assert!(
        refused.contains("talia 1111111, web app 1234567 runs again"),
        "{refused}"
    );
    assert!(refused.contains("the one from before is back"), "{refused}");
    assert!(
        refused.contains("kept in ~/.talia/userdata/statev2.sqlite.failed-update"),
        "{refused}"
    );
    assert_eq!(last_migration(&state).unwrap(), Some(HEAD - 1));
    let status = machine.run(Command::Status).await.unwrap();
    assert!(
        status.contains("Kept: the database of an update that failed, which talia does not use, ")
            && status
                .contains("less than an hour old: ~/.talia/userdata/statev2.sqlite.failed-update"),
        "{status}"
    );

    // While another program has the database open it is not touched, and the old version, which
    // could not read it, is not started.
    let mut holder = Program::new("python3")
        .args(["-c", HOLDER])
        .arg(state.database())
        .arg(machine.bin().join("holds"))
        .spawn()
        .unwrap();
    while !machine.bin().join("holds").exists() {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let starts = count(&machine, "restart talia.service");
    let refused = self::refused(&machine, &new).await;
    holder.kill().unwrap();
    holder.wait().unwrap();
    assert!(
        refused.contains("could not be put back: Another program has")
            && refused.contains(&format!(
                "The one from before is ~/.talia/userdata/statev2.sqlite.before-{HEAD}."
            )),
        "{refused}"
    );
    assert_eq!(count(&machine, "restart talia.service"), starts + 1);
    assert_eq!(installed(&machine), "2222222");
    assert_eq!(last_migration(&state).unwrap(), Some(HEAD));
}

/// Opens the database again and again, as it is replaced meanwhile, and keeps
/// it open with a read. The scripted migration copies over the file, so a read
/// can find half of it.
const HOLDER: &str = r#"
import sqlite3, sys, time
kept = []
while True:
    database = sqlite3.connect(sys.argv[1])
    try:
        database.execute("BEGIN")
        database.execute("SELECT * FROM sqlite_master").fetchone()
    except sqlite3.DatabaseError:
        continue
    kept.append(database)
    open(sys.argv[2], "w").close()
    time.sleep(0.05)
"#;

/// It can have been used: neither the version nor the database goes back.
#[tokio::test]
async fn a_version_that_was_ready_is_not_taken_back() {
    let (machine, new) = machine().await;
    machine.set("bad-version", "2222222");
    machine.set(
        "was-ready",
        r#"{"version":1,"pid":1,"port":1,"origin":"http://127.0.0.1:1","startedAt":"2999-01-01T00:00:00.000Z"}"#,
    );
    let told = refused(&machine, &new).await;
    assert!(told.contains("nothing was put back"), "{told}");
    assert_eq!(installed(&machine), "2222222");
    assert_eq!(count(&machine, "restart talia.service"), 1);
    assert_eq!(count(&machine, "stop talia.service"), 0);
    // One that has stopped in good order leaves only this.
    std::fs::remove_file(machine.bin().join("was-ready")).unwrap();
    machine.set("last-ready", "x");
    machine.set("bad-version", "1111111");
    let old = machine.home().join(".local/share/talia-apps/1111111");
    let told = refused(&machine, &old).await;
    assert!(told.contains("nothing was put back"), "{told}");
    // One that systemd had started once more, and that was ready before it was stopped.
    machine.set("ready-at-stop", "y");
    machine.set("bad-version", "2222222");
    let told = refused(&machine, &new).await;
    assert!(told.contains("nothing was put back"), "{told}");
    assert_eq!(installed(&machine), "2222222");
    assert_eq!(count(&machine, "stop talia.service"), 1);
    assert!(machine.calls().last().unwrap().contains("restart"));
}

#[tokio::test]
async fn a_manager_that_does_not_answer_for_a_while_is_asked_again() {
    let (machine, new) = machine().await;
    machine.set("silent-after-restart", "......");
    let said = machine.run(Command::Update(new)).await.unwrap();
    assert!(said.starts_with("talia is updated"), "{said}");
    machine.set("silent-after-restart", &".".repeat(40));
    let old = machine.home().join(".local/share/talia-apps/1111111");
    let told = refused(&machine, &old).await;
    assert!(
        told.contains("Connection timed out") && told.contains("nothing goes back by itself"),
        "{told}"
    );
}

/// What `scripts/install` says of a package for this home, and whether it did it.
fn by_the_script(machine: &Machine, package: &Path) -> (bool, String) {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install");
    let ran = Program::new("python3")
        .arg("-I")
        .args([&script, &package.to_owned()])
        .arg("--home")
        .arg(machine.home())
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&ran.stderr).into_owned();
    (ran.status.success(), said)
}

#[tokio::test]
async fn a_package_whose_program_does_not_run_is_said_so_and_nothing_changes() {
    let (machine, new) = machine().await;
    // Where `scripts/install` looks for it.
    let units = machine.home().join(".config/systemd/user");
    std::fs::create_dir_all(&units).unwrap();
    std::fs::write(units.join("talia.service"), "").unwrap();
    for (program, why) in [
        (
            "#!/bin/sh\necho first >&2\necho broken >&2\nexit 1\n",
            "it ended with exit code 1, and said last: broken",
        ),
        // Not a signal that dumps core: a crash reporter would start on it, and
        // disturb the tests that look at the processes of the machine.
        ("#!/bin/sh\nkill -KILL $$\n", "it was ended by signal 9"),
        ("#!/bin/sh\n", "it printed nothing"),
        // As a program for another processor.
        ("\u{7f}ELF", "Exec format error"),
    ] {
        std::fs::write(new.join("talia"), program).unwrap();
        let told = refused(&machine, &new).await;
        let (done, script) = by_the_script(&machine, &new);
        assert!(!done, "{script}");
        for said in [&told, &script] {
            assert!(
                said.contains("talia does not run: ") && said.contains(why),
                "{said}"
            );
            assert!(!said.contains("uninstall"), "{said}");
        }
        assert!(told.ends_with("Nothing was changed."), "{told}");
    }
    assert_eq!(installed(&machine), "1111111");
    assert_eq!(count(&machine, "restart talia.service"), 0);

    // One from before services runs, and prints something else.
    std::fs::write(new.join("talia"), "#!/bin/sh\necho usage\n").unwrap();
    let told = refused(&machine, &new).await;
    assert!(
        told.contains("cannot run as one") && told.contains("service uninstall"),
        "{told}"
    );
}

#[tokio::test]
async fn ctrl_c_while_waiting_says_what_stays_and_the_way_back() {
    let (mut machine, new) = machine().await;
    // Never ready: another process than the record's.
    machine.set("next", "ActiveState=active\nSubState=running\nMainPID=1\n");
    machine.around.progress = |what| {
        if what.starts_with("Restarting") {
            CTRL_C.with(|pressed| pressed.notify_waiters());
        }
    };
    let told = refused(&machine, &new).await;
    assert_eq!(
        told,
        "Stopped waiting. talia 2222222, web app 1234567 stays installed, and nothing goes back \
         by itself. `~/.local/share/talia-app/talia service status` says how it is, \
         `~/.local/share/talia-app/talia service restart` starts it.\nTo go back: \
         ~/.local/share/talia-app/talia service update ~/.local/share/talia-apps/1111111"
    );
    assert_eq!(installed(&machine), "2222222");
}

#[tokio::test]
async fn a_web_app_beside_the_versions_of_another_upstream_is_named() {
    let (machine, new) = machine().await;
    let beside = machine.home().join(".local/share/talia-web-redesign");
    std::fs::create_dir_all(&beside).unwrap();
    std::fs::write(beside.join("index.html"), "").unwrap();
    std::fs::write(beside.join(".talia-upstream-commit"), "aaa\n").unwrap();
    std::fs::write(new.join("web/.talia-upstream-commit"), "bbb\n").unwrap();
    let mut with = options(&machine);
    with.static_dir = Some(beside);
    // The installed one does not name its own.
    let said = machine.run(Command::Install(with)).await.unwrap();
    assert!(!said.contains("Note: the web app"), "{said}");
    let said = machine.run(Command::Update(new)).await.unwrap();
    let note = "Note: the web app in ~/.local/share/talia-web-redesign was built for another";
    assert!(said.contains(note), "{said}");
}

#[tokio::test]
async fn a_version_older_than_the_data_is_refused_while_talia_runs() {
    let (machine, _) = machine().await;
    database(&state(&machine), HEAD).await;
    let old = package_with(&machine.home().join("old"), "2222222", HEAD - 1);
    let refused = refused(&machine, &old).await;
    assert!(refused.contains("is older than your data"), "{refused}");
    assert_eq!(installed(&machine), "1111111");
    assert_eq!(count(&machine, "talia.service"), 1, "only looked at");
}

#[tokio::test]
async fn what_cannot_be_updated_is_refused_and_goes_on() {
    let (mut machine, new) = machine().await;
    let none = refused(&machine, &machine.home().join("nowhere")).await;
    assert!(none.starts_with("Could not open"), "{none}");
    let no_package = refused(&machine, &machine.home().join(".talia")).await;
    assert!(
        no_package.starts_with("Not installed: ") && no_package.contains("is not a package"),
        "{no_package}"
    );
    machine.around.inside = true;
    let inside = refused(&machine, &new).await;
    assert!(inside.contains("runs inside talia"), "{inside}");
    machine.around.inside = false;

    // The redesigned web app is not part of what `scripts/package.sh` makes.
    let redesign = app(&machine).join("web-redesign");
    std::fs::create_dir(&redesign).unwrap();
    std::fs::write(redesign.join("index.html"), "").unwrap();
    let mut with = options(&machine);
    with.static_dir = Some(redesign);
    machine.run(Command::Install(with)).await.unwrap();
    let before = count(&machine, "restart talia.service");
    let no_web = refused(&machine, &new).await;
    let copy = format!(
        "cp -R ~/.local/share/talia-app/web-redesign '{}/web-redesign'",
        new.display()
    );
    assert!(no_web.contains(&copy), "{no_web}");
    assert_eq!(installed(&machine), "1111111");
    assert_eq!(count(&machine, "restart talia.service"), before);
}

/// As in older installations, and where a download was put by hand.
#[tokio::test]
async fn a_folder_in_the_place_of_the_link_becomes_the_version_to_go_back_to() {
    let (machine, new) = machine().await;
    std::fs::remove_file(app(&machine)).unwrap();
    std::fs::remove_dir_all(machine.home().join(".local/share/talia-apps")).unwrap();
    package(&app(&machine), "1111111");
    // Something else than the service uses its web app.
    let process = machine.around.root.join("proc/4242");
    std::fs::create_dir_all(&process).unwrap();
    let web = app(&machine).join("web");
    let words = format!("talia\0--static-dir\0{}", web.display());
    std::fs::write(process.join("cmdline"), words).unwrap();
    let used = refused(&machine, &new).await;
    assert!(used.contains("Process 4242 uses"), "{used}");
    assert!(app(&machine).is_dir() && !app(&machine).is_symlink());

    std::fs::remove_dir_all(process).unwrap();
    machine.set("bad-version", "2222222");
    let failed = refused(&machine, &new).await;
    assert!(
        failed.contains("talia 1111111, web app 1234567 runs again"),
        "{failed}"
    );
    assert_eq!(installed(&machine), "1111111");
    std::fs::remove_file(machine.bin().join("bad-version")).unwrap();
    machine.run(Command::Update(new)).await.unwrap();
    assert_eq!(installed(&machine), "2222222");
}

#[tokio::test]
async fn without_a_service_there_is_nothing_to_update() {
    let machine = Machine::new();
    let new = package(&machine.home().join("new"), "2222222");
    let refused = machine.run(Command::Update(new)).await.unwrap_err();
    assert!(refused.to_string().contains("not installed as a service"));
}
