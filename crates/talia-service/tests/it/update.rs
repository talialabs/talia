//! `talia service update`, with the real `scripts/install`.

use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use talia_service::Command;

use crate::machine::{Machine, told};
use crate::options;

/// As `scripts/package.sh` makes them, with a program that says who it is.
fn package(at: &Path, commit: &str) -> PathBuf {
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

fn app(machine: &Machine) -> PathBuf {
    machine.home().join(".local/share/talia-app")
}

/// The version that `talia-app` points to.
fn installed(machine: &Machine) -> String {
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

fn count(machine: &Machine, what: &str) -> usize {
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

    // Older installations.
    std::fs::remove_file(app(&machine)).unwrap();
    package(&app(&machine), "1111111");
    let folder = refused(&machine, &new).await;
    assert!(folder.contains("is a folder"), "{folder}");
}

#[tokio::test]
async fn without_a_service_there_is_nothing_to_update() {
    let machine = Machine::new();
    let new = package(&machine.home().join("new"), "2222222");
    let refused = machine.run(Command::Update(new)).await.unwrap_err();
    assert!(refused.to_string().contains("not installed as a service"));
}
