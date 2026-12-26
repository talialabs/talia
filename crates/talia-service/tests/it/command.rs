use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};

use talia_service::{Answer, Called, Command, Protect};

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

/// What a text names starts this talia, with the data that is meant.
#[tokio::test]
async fn a_text_names_a_command_that_works_as_it_stands() {
    let machine = machine();
    let home = machine.home();
    let app = home.join(".local/share/talia-app/talia");
    let this = app.canonicalize().unwrap();
    let bin = home.join("bin");
    let path = |folders: &[&Path]| std::env::join_paths(folders).unwrap();
    let own = command(&machine).parent().unwrap().to_owned();
    let usual = home.join(".talia");
    let says = |path: &std::ffi::OsStr, program: &Path, base_dir: &Path, text: &str| {
        Called::new(home, path, Some(program), base_dir).put(text)
    };
    let text = "Run `talia connect status`, then `talia service restart`. `talia` alone stays.";
    let full = "Run `~/.local/share/talia-app/talia connect status`, then \
                `~/.local/share/talia-app/talia service restart`. `talia` alone stays.";
    assert_eq!(says(&path(&[&bin, &own]), &this, &usual, text), full);

    machine.run(Command::AddCommand).await.unwrap();
    assert_eq!(says(&path(&[&bin, &own]), &this, &usual, text), text);
    // A server that runs from the version before an update.
    let before = home.join(".local/share/talia-apps/1111111/talia");
    let before = before.canonicalize().unwrap();
    assert_eq!(says(&path(&[&own]), &before, &usual, text), text);
    // Where it is found depends on the folder somebody is in.
    assert_eq!(
        says(&path(&[Path::new(""), &own]), &this, &usual, text),
        full
    );
    // Another one comes first, and is what is called when it asks itself.
    program(&bin.join("talia"));
    assert_eq!(says(&path(&[&bin, &own]), &this, &usual, text), full);
    let other = bin.join("talia").canonicalize().unwrap();
    assert_eq!(says(&path(&[&bin, &own]), &other, &usual, text), text);
    let shown = says(&path(&[&own]), &other, &usual, "`talia pair`");
    assert!(shown.ends_with("/bin/talia pair`"), "{shown}");

    // The folder goes with each command that takes one, once.
    let data = home.join("my data");
    let at = format!("--base-dir '{}'", data.display());
    let called = Called::new(home, &path(&[&own]), Some(&this), &data);
    for (words, whole) in [
        (
            "connect --for <email>",
            format!("connect --for <email> {at}"),
        ),
        ("service install", format!("service install {at}")),
        ("up --base-dir x", "up --base-dir x".to_owned()),
        ("service restart", "service restart".to_owned()),
        ("import", "import".to_owned()),
        ("--help", "--help".to_owned()),
    ] {
        assert_eq!(called.command(words), format!("talia {whole}"));
    }
    let quoted = home.join("a\"b");
    let called = Called::new(home, &path(&[&own]), Some(&this), &quoted);
    let json = called.put_json(r#"{"why":"Run `talia connect`."}"#);
    let json: serde_json::Value = serde_json::from_str(&json).unwrap();
    let why = format!("Run `talia connect --base-dir '{}'`.", quoted.display());
    assert_eq!(json["why"], why.as_str());
}

/// The service's own words, too.
#[tokio::test]
async fn the_service_names_the_short_command_when_there_is_one() {
    let mut machine = machine();
    let said = machine.run(machine.install()).await.unwrap();
    assert!(
        said.contains("~/.local/share/talia-app/talia pair"),
        "{said}"
    );
    machine.run(Command::AddCommand).await.unwrap();
    let own = command(&machine).parent().unwrap().to_owned();
    machine.around.path = Some(std::env::join_paths([machine.bin(), own]).unwrap());
    let said = machine.run(machine.install()).await.unwrap();
    assert!(said.contains("Sign in a browser:   talia pair"), "{said}");
    assert!(
        said.contains("How it is:           talia service status\n"),
        "{said}"
    );
}

/// An unpacked package that nobody installed, or the program inside an app.
#[tokio::test]
async fn without_an_installed_one_this_program_is_named() {
    let mut machine = machine();
    std::fs::remove_file(machine.home().join(".local/share/talia-app")).unwrap();
    let folder = machine.home().join("talia-linux-x64");
    program(&folder.join("talia"));
    machine.around.program_file = Some(folder.join("talia").canonicalize().unwrap());
    let refused = |refused: talia_service::Refused| refused.to_string();
    let said = machine.run(Command::Restart).await.map_err(refused);
    let said = said.unwrap_err();
    assert!(
        said.contains("`~/talia-linux-x64/talia service install`"),
        "{said}"
    );
    machine.around.path = Some(std::env::join_paths([machine.bin(), folder]).unwrap());
    let said = machine.run(Command::Restart).await.map_err(refused);
    let said = said.unwrap_err();
    assert!(said.contains("`talia service install`"), "{said}");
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
    machine.run(undo.clone()).await.unwrap();
    // What is root's is still there, because sudo failed half way.
    let of_root = machine.around.root.join("etc/systemd/system");
    let of_root = of_root.join("user-1000.slice.d/90-talia-protect.conf");
    std::fs::create_dir_all(of_root.parent().unwrap()).unwrap();
    std::fs::write(&of_root, "").unwrap();
    let refused = machine.run(REMOVE).await.unwrap_err();
    assert!(refused.to_string().contains("protect --undo"), "{refused}");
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
    // A folder of somebody, half a version, one with a note in it, one with a
    // script of somebody beside the installer, and one whose web app somebody
    // took for a data folder.
    put("mine/file");
    put(".3333333.installing/web/file");
    for version in ["4444444", "5555555"] {
        put(&format!("{version}/VERSION"));
    }
    put("4444444/notes");
    put("1111111/scripts/install");
    put("7777777/VERSION");
    put("7777777/scripts/install");
    put("7777777/scripts/mine.sh");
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
    assert!(refused.to_string().contains("Process 77 uses"), "{refused}");
    assert_eq!(left().len(), 9);
    std::fs::remove_dir_all(process).unwrap();

    machine.run(REMOVE).await.unwrap();
    let told = told();
    assert!(told.contains("talia-apps/4444444 stays too"), "{told}");
    assert_eq!(
        left(),
        [".lock", "4444444", "5555555", "6666666", "7777777", "mine"]
    );
    assert!(elsewhere.join("file").exists());
    assert!(!share.join("talia-app").exists());

    // `talia-app` leads to a folder of somebody else.
    symlink(&elsewhere, share.join("talia-app")).unwrap();
    std::fs::write(elsewhere.join("VERSION"), "talia 7\n").unwrap();
    let said = machine.run(REMOVE).await.unwrap();
    assert!(said.contains("not installed"), "{said}");
    assert!(share.join("talia-app").exists() && elsewhere.join("VERSION").exists());
}

/// A process that somebody started.
fn process(machine: &Machine, pid: u32, exe: &Path, arguments: &str) -> PathBuf {
    let folder = machine.around.root.join(format!("proc/{pid}"));
    std::fs::create_dir_all(&folder).unwrap();
    symlink(exe, folder.join("exe")).unwrap();
    symlink(machine.home(), folder.join("cwd")).unwrap();
    std::fs::write(folder.join("cmdline"), arguments.replace(' ', "\0")).unwrap();
    folder
}

#[tokio::test]
async fn a_version_that_is_used_stays() {
    let machine = machine();
    machine.run(machine.install()).await.unwrap();
    let apps = machine.home().canonicalize().unwrap();
    let apps = apps.join(".local/share/talia-apps");
    let all_there = || {
        assert!(machine.unit().is_some());
        assert!(apps.join("1111111/talia").exists() && apps.join("2222222/talia").exists());
    };
    // Another talia that shows the web app of a version.
    std::fs::create_dir(apps.join("1111111/web")).unwrap();
    for arguments in [
        "talia serve --static-dir .local/share/talia-app/../1111111/web",
        "talia serve --static-dir=.local/share/talia-apps/1111111/web --port 1",
    ] {
        let other = process(&machine, 77, Path::new("/bin/true"), arguments);
        let refused = machine.run(REMOVE).await.unwrap_err().to_string();
        assert!(refused.contains("Process 77 uses"), "{refused}");
        assert!(refused.contains("1111111/web"), "{refused}");
        all_there();
        std::fs::remove_dir_all(other).unwrap();
    }
    // While `scripts/install` works.
    let lock = std::fs::File::open(apps.join(".lock")).unwrap();
    rustix::fs::flock(&lock, rustix::fs::FlockOperation::LockExclusive).unwrap();
    let refused = machine.run(REMOVE).await.unwrap_err().to_string();
    assert!(
        refused.contains("install, update or uninstall of talia is at work"),
        "{refused}"
    );
    all_there();
    drop(lock);
    // One of the service ends with it. This one does not.
    let own = process(&machine, 78, &apps.join("2222222/talia"), "talia serve");
    let group = "0::/user.slice/user-1000.slice/user@1000.service/app.slice/talia.service\n";
    std::fs::write(own.join("cgroup"), group).unwrap();
    let refused = machine.run(REMOVE).await.unwrap_err().to_string();
    assert!(
        refused.starts_with("The service is removed, and your data stays in")
            && refused.contains("not removed yet: Process 78 uses"),
        "{refused}"
    );
    assert!(machine.unit().is_none() && apps.join("2222222/talia").exists());
    std::fs::remove_dir_all(own).unwrap();
    machine.run(REMOVE).await.unwrap();
    assert!(!apps.exists());
}

thread_local! {
    static COMES: std::cell::RefCell<PathBuf> = const { std::cell::RefCell::new(PathBuf::new()) };
}

#[tokio::test]
async fn only_what_was_shown_goes() {
    let mut machine = machine();
    machine.run(machine.install()).await.unwrap();
    let version = machine.home().join(".local/share/talia-apps/1111111");
    COMES.set(version.join("notes"));
    machine.around.ask = |_, _| {
        COMES.with_borrow(|path| std::fs::write(path, "x")).unwrap();
        Answer::Said(true)
    };
    let ask = Command::RemoveAll { yes: false };
    let refused = machine.run(ask).await.unwrap_err().to_string();
    assert!(refused.contains("has changed meanwhile"), "{refused}");
    assert!(machine.unit().is_some() && version.join("talia").exists());
    std::fs::remove_file(version.join("notes")).unwrap();

    // The data lies in a version, through a link.
    std::fs::create_dir_all(version.join("web/data")).unwrap();
    std::fs::rename(machine.base_dir(), machine.home().join("before")).unwrap();
    symlink(version.join("web/data"), machine.base_dir()).unwrap();
    let refused = machine.run(REMOVE).await.unwrap_err().to_string();
    assert!(refused.contains("Move it first"), "{refused}");
    assert!(machine.unit().is_some() && version.join("web/data").exists());
}

/// To stop talia can take minutes.
#[tokio::test]
async fn what_changes_while_the_service_stops_stays() {
    for (what, change) in [
        ("1111111", "mkdir 1/web; echo x > 1/web/statev2.sqlite"),
        ("talia-app", "rm app; ln -s /somebody app"),
        (".local/bin/talia", "echo '#!/bin/sh' > command"),
    ] {
        let machine = machine();
        machine.run(machine.install()).await.unwrap();
        machine.run(Command::AddCommand).await.unwrap();
        let share = machine.home().join(".local/share");
        let change = change
            .replace(
                "1/web",
                &format!("{}/talia-apps/1111111/web", share.display()),
            )
            .replace(" app", &format!(" {}/talia-app", share.display()))
            .replace("> command", &format!("> {}", command(&machine).display()));
        machine.set("at-stop", &change);
        let refused = machine.run(REMOVE).await.unwrap_err().to_string();
        assert!(refused.starts_with("The service is removed"), "{refused}");
        assert!(
            refused.contains(&format!("{what} has changed")),
            "{refused}"
        );
        match what {
            "1111111" => {
                assert!(share.join("talia-apps/1111111/web/statev2.sqlite").exists());
                assert!(share.join("talia-app").exists() && command(&machine).exists());
            }
            "talia-app" => {
                let to = std::fs::read_link(share.join("talia-app")).unwrap();
                assert_eq!(to, Path::new("/somebody"));
            }
            _ => assert!(command(&machine).exists()),
        }
    }
}

#[tokio::test]
async fn the_rest_of_an_earlier_removal_is_not_in_the_way() {
    let machine = machine();
    let apps = machine.home().join(".local/share/talia-apps");
    std::fs::create_dir(apps.join(".1111111.installing")).unwrap();
    std::fs::write(apps.join(".1111111.installing/notes"), "x").unwrap();
    machine.run(REMOVE).await.unwrap();
    let left = std::fs::read_dir(&apps).unwrap();
    let mut left: Vec<_> = left.map(|entry| entry.unwrap().file_name()).collect();
    left.sort();
    assert_eq!(left, [".1111111.installing", ".lock"]);
}

#[tokio::test]
async fn an_older_installation_goes_too() {
    let machine = Machine::new();
    let share = machine.home().join(".local/share");
    let app = share.join("talia-app");
    std::fs::write(app.join("VERSION"), "talia 1111111\n").unwrap();
    // Somebody's repository in it.
    std::fs::create_dir_all(app.join("web/.git")).unwrap();
    machine.run(REMOVE).await.unwrap();
    assert!(app.join("talia").exists());
    std::fs::remove_dir(app.join("web/.git")).unwrap();
    machine.run(REMOVE).await.unwrap();
    assert_eq!(std::fs::read_dir(share).unwrap().count(), 0);
}

#[tokio::test]
async fn the_service_of_another_home_stays() {
    let machine = machine();
    machine.run(machine.install()).await.unwrap();
    let own = machine.unit().unwrap();
    // The same home by another name is this one.
    let link = machine.bin().with_file_name("linked");
    symlink(machine.home(), &link).unwrap();
    let home = machine.home().display().to_string();
    machine.write_unit(&own.replace(&home, &link.display().to_string()));
    machine.run(Command::Status).await.unwrap();

    let other = own.replace(&home, "/somebody");
    machine.write_unit(&other);
    for command in [
        Command::Status,
        Command::Stop,
        Command::Restart,
        Command::Uninstall,
        machine.install(),
        Command::Protect(Protect {
            undo: true,
            yes: true,
        }),
    ] {
        let refused = machine.run(command).await.unwrap_err().to_string();
        assert!(refused.contains("belongs to another home"), "{refused}");
        let way_out = "`HOME='/somebody' '";
        assert!(refused.contains(way_out), "{refused}");
    }
    // What runs here is said all the same.
    let json = Command::Overview {
        base_dir: machine.base_dir(),
        json: true,
    };
    let said = machine.run(json).await.unwrap();
    assert!(said.contains("\"installed\": false"), "{said}");
    let words = Command::Overview {
        base_dir: machine.base_dir(),
        json: false,
    };
    let said = machine.run(words).await.unwrap();
    assert!(said.contains("belongs to another home"), "{said}");
    told();
    std::fs::remove_file(machine.base_dir().join("userdata/server-runtime.json")).unwrap();
    machine.run(REMOVE).await.unwrap();
    let told = told();
    assert!(
        told.contains("stays: it is of another home, and runs /somebody/"),
        "{told}"
    );
    assert_eq!(machine.unit(), Some(other));
    assert!(!machine.home().join(".local/share/talia-apps").exists());
}

#[tokio::test]
async fn lines_of_the_user_that_go_are_named() {
    let machine = machine();
    machine.run(machine.install()).await.unwrap();
    let own = machine.unit().unwrap();
    machine.write_unit(&own.replace("[Service]\n", "[Service]\nNice=5\n"));
    told();
    machine.run(Command::Uninstall).await.unwrap();
    let told = told();
    assert!(told.contains("go with the unit file: Nice=5"), "{told}");
}

/// `scripts/install` goes through a link for the folder of the versions.
#[tokio::test]
async fn versions_behind_a_link_go_too() {
    let machine = machine();
    let share = machine.home().join(".local/share");
    let big = machine.home().join("big");
    std::fs::rename(share.join("talia-apps"), &big).unwrap();
    symlink(&big, share.join("talia-apps")).unwrap();
    std::fs::remove_file(share.join("talia-app")).unwrap();
    symlink("../../big/2222222", share.join("talia-app")).unwrap();
    machine.run(REMOVE).await.unwrap();
    assert!(std::fs::symlink_metadata(share.join("talia-app")).is_err());
    assert_eq!(std::fs::read_dir(big).unwrap().count(), 0);
}
