use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use talia_service::{Answer, Command, Protect};

use crate::machine::{Machine, told};

const REMOVE: Command = Command::RemoveAll { yes: true };

/// A home as `scripts/install` leaves it: two versions, and `talia-app` a link.
fn machine() -> Machine {
    let machine = Machine::new();
    let share = machine.home().join(".local/share");
    std::fs::remove_dir_all(share.join("talia-app")).unwrap();
    for version in ["1111111", "2222222"] {
        program(&share.join("talia-apps").join(version).join("talia"));
        let text = format!("talia {version}\n");
        std::fs::write(share.join("talia-apps").join(version).join("VERSION"), text).unwrap();
    }
    std::fs::write(share.join("talia-apps/.lock"), "").unwrap();
    symlink("talia-apps/2222222", share.join("talia-app")).unwrap();
    machine
}

fn program(path: &Path) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "#!/bin/sh\necho \"$0 $*\"\n").unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn command(machine: &Machine) -> PathBuf {
    machine.home().join(".local/bin/talia")
}

#[tokio::test]
async fn the_command_starts_what_is_installed() {
    let mut machine = machine();
    let said = machine.run(Command::AddCommand).await.unwrap();
    let line = r#"printf '\n%s\n' 'export PATH="$PATH:$HOME/.local/bin"' >> ~/.bashrc"#;
    assert!(said.contains(line), "{said}");
    let app = machine.home().join(".local/share/talia-app/talia");
    let ran = std::process::Command::new(command(&machine))
        .args(["a b", "c"])
        .output();
    let ran = String::from_utf8(ran.unwrap().stdout).unwrap();
    assert_eq!(ran, format!("{} a b c\n", app.display()));

    // Again, with it on the PATH.
    let bin = machine.bin();
    let both = |first: &Path, second: &Path| Some(std::env::join_paths([first, second]).unwrap());
    let own = command(&machine).parent().unwrap().to_owned();
    machine.around.path = both(&bin, &own);
    let said = machine.run(Command::AddCommand).await.unwrap();
    assert!(said.contains("Run `talia --help`"), "{said}");
    program(&bin.join("talia"));
    let said = machine.run(Command::AddCommand).await.unwrap();
    assert!(said.contains("comes first on your PATH"), "{said}");

    // A shell whose files nobody can name, and one with a folder of its own.
    machine.around.path = Some(machine.home().into());
    machine.around.shell = Some("/bin/tcsh".into());
    let said = machine.run(Command::AddCommand).await.unwrap();
    assert!(said.contains("is not on your PATH yet: add it"), "{said}");
    machine.around.shell = Some("/usr/bin/fish".into());
    machine.around.config_home = Some("/cfg".into());
    let said = machine.run(Command::AddCommand).await.unwrap();
    assert!(said.contains("mkdir -p /cfg/fish && printf"), "{said}");
}

#[tokio::test]
async fn a_command_of_somebody_else_stays() {
    let machine = machine();
    program(&command(&machine));
    let refused = machine.run(Command::AddCommand).await.unwrap_err();
    assert!(refused.to_string().contains("Another talia"), "{refused}");
    machine.run(REMOVE).await.unwrap();
    assert!(command(&machine).exists());
    // A link into nowhere is somebody's too, and one to talia.
    std::fs::remove_file(command(&machine)).unwrap();
    symlink("/nowhere/talia", command(&machine)).unwrap();
    let machine = self::machine();
    std::fs::create_dir_all(command(&machine).parent().unwrap()).unwrap();
    symlink("/nowhere/talia", command(&machine)).unwrap();
    machine.run(Command::AddCommand).await.unwrap_err();
    assert!(!Path::new("/nowhere").exists());
    std::fs::remove_file(command(&machine)).unwrap();
    symlink("../share/talia-app/talia", command(&machine)).unwrap();
    let said = machine.run(Command::AddCommand).await.unwrap();
    assert!(said.contains("Nothing was changed"), "{said}");
    let said = machine.run(REMOVE).await.unwrap();
    assert!(said.contains("leads nowhere now"), "{said}");
    assert!(std::fs::symlink_metadata(command(&machine)).is_ok());

    let without = Machine::new();
    let refused = without.run(Command::AddCommand).await.unwrap_err();
    assert!(refused.to_string().contains("scripts/install"), "{refused}");
}

#[tokio::test]
async fn all_of_it_goes_and_the_data_stays() {
    let mut machine = machine();
    machine.run(machine.install()).await.unwrap();
    machine.run(Command::AddCommand).await.unwrap();
    let data = machine.base_dir().join("userdata/statev2.sqlite");
    std::fs::write(&data, "x").unwrap();
    let apps = machine.home().join(".local/share/talia-apps");

    let ask = Command::RemoveAll { yes: false };
    let refused = machine.run(ask.clone()).await.unwrap_err();
    assert!(refused.to_string().contains("no terminal"), "{refused}");
    machine.around.ask = |_, _| Answer::Said(false);
    assert_eq!(machine.run(ask).await.unwrap(), "Nothing was changed.\n");
    machine.around.inside = true;
    machine.run(REMOVE).await.unwrap_err();
    machine.around.inside = false;
    let drop_in = machine
        .units()
        .join("talia.service.d/90-talia-protect.conf");
    std::fs::create_dir_all(drop_in.parent().unwrap()).unwrap();
    std::fs::write(&drop_in, "").unwrap();
    let refused = machine.run(REMOVE).await.unwrap_err();
    assert!(refused.to_string().contains("protect --undo"), "{refused}");
    let undo = Command::Protect(Protect {
        undo: true,
        yes: true,
    });
    machine.run(undo).await.unwrap();
    assert!(machine.unit().is_some() && apps.join("1111111/talia").exists());

    told();
    let said = machine.run(REMOVE).await.unwrap();
    assert!(said.contains("talia is removed."), "{said}");
    let told = told();
    for part in [
        "the service",
        ".local/bin/talia\n",
        "1111111\n",
        "2222222\n",
        "stay in",
    ] {
        assert!(told.contains(part), "{part}: {told}");
    }
    assert_eq!(machine.unit(), None);
    let left = std::fs::read_dir(machine.home().join(".local/share")).unwrap();
    assert_eq!(left.count(), 0);
    assert!(std::fs::symlink_metadata(command(&machine)).is_err());
    assert_eq!(std::fs::read_to_string(data).unwrap(), "x");
    let said = machine.run(REMOVE).await.unwrap();
    assert!(said.contains("not installed"), "{said}");
}

#[tokio::test]
async fn what_talia_did_not_install_stays() {
    let machine = machine();
    let share = machine.home().join(".local/share");
    let apps = share.join("talia-apps");
    let put = |path: &str| {
        let path = apps.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "talia 3\n").unwrap();
    };
    // A folder of somebody, half a version, one with a note in it, and one
    // whose web app somebody took for a data folder.
    put("mine/file");
    put(".3333333.installing/web/file");
    for version in ["4444444", "5555555"] {
        put(&format!("{version}/VERSION"));
    }
    put("4444444/notes");
    put("5555555/web/userdata/statev2.sqlite");
    // Where a version leads to is never followed.
    let elsewhere = machine.home().join("elsewhere");
    std::fs::create_dir(&elsewhere).unwrap();
    std::fs::write(elsewhere.join("file"), "x").unwrap();
    symlink(&elsewhere, apps.join("1111111/web")).unwrap();
    symlink(&elsewhere, apps.join("6666666")).unwrap();
    let left = || {
        let entries = std::fs::read_dir(&apps).unwrap();
        let mut names: Vec<_> = entries.map(|entry| entry.unwrap().file_name()).collect();
        names.sort();
        names
    };

    // One that was started by hand, for other data.
    let process = machine.around.root.join("proc/77");
    std::fs::create_dir_all(&process).unwrap();
    symlink(
        apps.canonicalize().unwrap().join("1111111/talia"),
        process.join("exe"),
    )
    .unwrap();
    let refused = machine.run(REMOVE).await.unwrap_err();
    assert!(refused.to_string().contains("Process 77 runs"), "{refused}");
    assert_eq!(left().len(), 8);
    std::fs::remove_dir_all(process).unwrap();

    machine.run(REMOVE).await.unwrap();
    let told = told();
    assert!(told.contains("talia-apps/4444444 stays too"), "{told}");
    assert_eq!(left(), [".lock", "4444444", "5555555", "6666666", "mine"]);
    assert!(elsewhere.join("file").exists());
    assert!(!share.join("talia-app").exists());

    // `talia-app` leads to a folder of somebody else.
    symlink(&elsewhere, share.join("talia-app")).unwrap();
    std::fs::write(elsewhere.join("VERSION"), "talia 7\n").unwrap();
    let said = machine.run(REMOVE).await.unwrap();
    assert!(said.contains("not installed"), "{said}");
    assert!(share.join("talia-app").exists() && elsewhere.join("VERSION").exists());
}
