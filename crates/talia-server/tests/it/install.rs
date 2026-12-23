//! `scripts/install` and `scripts/package.sh`, in a home of their own. The
//! packages hold a script in the place of the program.

// Helpers are not `#[test]` functions, where clippy allows `unwrap`.
#![allow(clippy::unwrap_used)]

use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};

use tempfile::TempDir;

/// Answers `--help` and `--version` as talia does, and otherwise runs until its
/// input ends. One from before `--version` refuses that.
const PROGRAM: &str = r#"#!/bin/sh
case "$1" in
  --help) echo "usage${NO_SERVICE-: talia service}" ;;
  --version) [ -z "$OLD" ] || exit 1; cat "$(dirname "$(readlink -f "$0")")/VERSION" ;;
  *) echo running; read -r _ || true ;;
esac
"#;

struct Home(TempDir);

impl Home {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn top(&self) -> PathBuf {
        self.0.path().canonicalize().unwrap()
    }

    fn share(&self) -> PathBuf {
        self.top().join(".local/share")
    }

    fn link(&self) -> PathBuf {
        self.share().join("talia-app")
    }

    fn version(&self, name: &str) -> PathBuf {
        self.share().join("talia-apps").join(name)
    }

    fn installed(&self) -> PathBuf {
        std::fs::read_link(self.link()).unwrap()
    }

    fn versions(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.share().join("talia-apps"))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| !name.starts_with('.'))
            .collect();
        names.sort();
        names
    }

    /// As if this version had been installed two hours ago.
    fn age(&self, name: &str) {
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
        let folder = std::fs::File::open(self.version(name)).unwrap();
        folder.set_modified(old).unwrap();
    }

    fn install(&self, package: &Path) -> Output {
        Command::new(script("install"))
            .arg(package)
            .arg("--home")
            .arg(self.top())
            .output()
            .unwrap()
    }

    /// Installs and gives what it said.
    fn installs(&self, package: &Path) -> String {
        let output = self.install(package);
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    }

    fn refuses(&self, package: &Path) -> String {
        let output = self.install(package);
        assert!(!output.status.success(), "{output:?}");
        let said = String::from_utf8(output.stderr).unwrap();
        assert!(said.starts_with("Not installed: "), "{said}");
        said
    }
}

fn script(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../scripts")
        .join(name)
}

fn program(folder: &Path, text: &str) {
    let path = folder.join("talia");
    std::fs::write(&path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn package(folder: &Path, commit: &str) -> PathBuf {
    let package = folder.join(format!("package-{commit}"));
    std::fs::create_dir_all(package.join("web")).unwrap();
    std::fs::write(package.join("web/index.html"), commit).unwrap();
    let version = format!("talia {commit}\nweb app e6cb4d2\n");
    std::fs::write(package.join("VERSION"), version).unwrap();
    program(&package, PROGRAM);
    package
}

/// A server that runs from what it is told, until dropped.
struct Running(Child);

impl Running {
    fn start(program: &Path, arguments: &[&str]) -> Self {
        let mut child = Command::new(program)
            .arg("serve")
            .args(arguments)
            .env_remove("OLD")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        assert_eq!(line, "running\n");
        Self(child)
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn versions_stand_beside_each_other_and_the_link_moves() {
    let home = Home::new();
    let [one, two, three] = ["1111111", "2222222", "3333333"].map(|id| package(&home.top(), id));
    std::fs::create_dir(one.join("web-redesign")).unwrap();

    let said = home.installs(&one);
    assert_eq!(home.installed(), Path::new("talia-apps/1111111"));
    assert!(!said.contains("To go back"), "{said}");
    let start = format!("{}/talia serve --port 4773", home.link().display());
    assert!(said.contains(&start), "{said}");
    assert!(said.contains("Nothing was restarted"), "{said}");
    assert!(said.contains("web-redesign"), "{said}");

    let said = home.installs(&two);
    assert_eq!(home.installed(), Path::new("talia-apps/2222222"));
    assert!(
        said.contains("talia 1111111, web app e6cb4d2, stays"),
        "{said}"
    );
    assert!(said.contains("has no web-redesign/"), "{said}");
    assert_eq!(home.versions(), ["1111111", "2222222"]);

    // The command that is printed goes back.
    let back = said
        .lines()
        .find_map(|line| {
            line.strip_prefix("    ")?
                .contains("scripts/install")
                .then_some(line)
        })
        .unwrap();
    let back = Command::new("sh")
        .args(["-c", back.trim()])
        .output()
        .unwrap();
    assert!(back.status.success(), "{back:?}");
    assert_eq!(home.installed(), Path::new("talia-apps/1111111"));
    assert_eq!(home.versions(), ["1111111", "2222222"]);

    // A version that something runs from is not removed.
    let running = Running::start(&home.version("2222222").join("talia"), &[]);
    home.age("2222222");
    let said = home.installs(&three);
    assert_eq!(home.versions(), ["1111111", "2222222", "3333333"]);
    assert!(
        said.contains(&format!("process {} runs", running.0.id())),
        "{said}"
    );
    drop(running);
    // Nor one that somebody may be about to use.
    let said = home.installs(&two);
    assert!(
        said.contains("1111111: it was installed or in use less"),
        "{said}"
    );
    home.age("1111111");
    home.installs(&three);
    assert_eq!(home.versions(), ["2222222", "3333333"]);
    home.installs(&two);
    assert!(home.installs(&two).contains("installed already"));
}

/// By a script or a link of their own, or in a service.
#[test]
fn a_version_that_something_of_the_user_starts_is_not_removed() {
    let home = Home::new();
    let bin = home.top().join(".local/bin");
    let units = home.top().join(".config/systemd/user/talia.service.d");
    let dotfiles = home.top().join("dotfiles");
    let keeps: [(&str, &dyn Fn()); 3] = [
        ("1111111", &|| {
            // Kept elsewhere, and only linked to.
            let text = "#!/bin/sh\nexec \"$HOME\"/.local/share/talia-apps/1111111/talia serve\n";
            std::fs::write(dotfiles.join("start"), text).unwrap();
            std::os::unix::fs::symlink(dotfiles.join("start"), bin.join("old")).unwrap();
        }),
        ("2222222", &|| {
            let program = home.version("2222222").join("talia");
            std::os::unix::fs::symlink(program, bin.join("t")).unwrap();
        }),
        ("3333333", &|| {
            let web = home.version("3333333").join("web");
            let line = format!("[Service]\nEnvironment=\"WEB={}\"\n", web.display());
            std::fs::write(units.join("web.conf"), line).unwrap();
        }),
    ];
    for folder in [&bin, &units, &dotfiles] {
        std::fs::create_dir_all(folder).unwrap();
    }
    for (name, keep) in keeps {
        home.installs(&package(&home.top(), name));
        home.age(name);
        keep();
    }
    for name in ["4444444", "5555555", "6666666"] {
        for old in home.versions() {
            home.age(&old);
        }
        home.installs(&package(&home.top(), name));
    }
    let left = ["1111111", "2222222", "3333333", "5555555", "6666666"];
    assert_eq!(home.versions(), left);
}

#[test]
fn versions_in_a_folder_of_another_name_are_kept_and_installed_over_half_a_removal() {
    let home = Home::new();
    let [one, two, three] = ["1111111", "2222222", "3333333"].map(|it| package(&home.top(), it));
    let versions = home.top().join("versions");
    std::fs::create_dir_all(home.share()).unwrap();
    // What a removal left that did not get through.
    let half = versions.join(".1111111.installing/web");
    std::fs::create_dir_all(&half).unwrap();
    std::fs::write(half.join("file"), "").unwrap();
    let mode = |mode| {
        std::fs::set_permissions(&half, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(0o555);
    std::os::unix::fs::symlink(&versions, home.share().join("talia-apps")).unwrap();
    home.installs(&one);
    let bin = home.top().join("bin");
    std::fs::create_dir(&bin).unwrap();
    std::fs::write(bin.join("old"), "exec ~/versions/1111111/talia\n").unwrap();
    home.installs(&two);
    home.age("1111111");
    let said = home.installs(&three);
    mode(0o755);
    assert!(said.contains("bin/old names it"), "{said}");
    assert_eq!(home.versions(), ["1111111", "2222222", "3333333"]);
}

#[test]
fn a_version_that_is_there_is_never_written_to() {
    let home = Home::new();
    let package = package(&home.top(), "1111111");
    home.installs(&package);
    std::fs::write(package.join("web/index.html"), "other").unwrap();
    home.installs(&package);
    assert_eq!(home.installed(), Path::new("talia-apps/1111111-2"));
    let page = |name: &str| std::fs::read_to_string(home.version(name).join("web/index.html"));
    assert_eq!(page("1111111").unwrap(), "1111111");
    assert_eq!(page("1111111-2").unwrap(), "other");
}

#[test]
fn what_is_not_a_whole_package_of_a_commit_is_refused() {
    let home = Home::new();
    let package = package(&home.top(), "1111111");
    std::fs::write(
        package.join("VERSION"),
        "talia 1111111 with uncommitted changes\n",
    )
    .unwrap();
    assert!(home.refuses(&package).contains("does not name the commit"));
    std::fs::write(package.join("VERSION"), "talia 1111111\n").unwrap();
    program(&package, "#!/bin/sh\nexit 1\n");
    assert!(home.refuses(&package).contains("does not run"));
    assert_eq!(home.versions(), [""; 0]);
    std::fs::remove_file(package.join("web/index.html")).unwrap();
    assert!(home.refuses(&package).contains("web/index.html"));
    assert!(!home.link().exists());
}

#[test]
fn an_installation_that_is_a_folder_moves_only_when_nothing_runs_from_it() {
    let home = Home::new();
    let old = package(&home.top(), "0000000");
    std::fs::create_dir_all(home.share()).unwrap();
    std::fs::rename(old, home.link()).unwrap();
    let new = package(&home.top(), "1111111");

    let running = Running::start(&home.link().join("talia"), &[]);
    let said = home.refuses(&new);
    assert!(
        said.contains(&format!("process {} runs from", running.0.id())),
        "{said}"
    );
    assert!(!home.link().is_symlink());
    drop(running);

    home.installs(&new);
    assert_eq!(home.installed(), Path::new("talia-apps/1111111"));
    assert_eq!(home.versions(), ["0000000", "1111111"]);
}

/// It would be removed with an old version.
#[test]
fn what_somebody_put_into_a_version_is_not_moved_and_not_removed() {
    let home = Home::new();
    let [one, two, three] = ["1111111", "2222222", "3333333"].map(|id| package(&home.top(), id));
    std::fs::create_dir_all(home.share()).unwrap();
    std::fs::rename(&one, home.link()).unwrap();
    let data = home.link().join("data");
    std::fs::create_dir(&data).unwrap();
    std::fs::write(data.join("statev2.sqlite"), "mine").unwrap();
    let said = home.refuses(&two);
    assert!(said.contains("talia-app/data is in the folder"), "{said}");
    assert!(!home.link().is_symlink() && data.join("statev2.sqlite").is_file());

    std::fs::rename(&data, home.link().join("web/mine")).unwrap();
    assert!(home.refuses(&two).contains("web/mine/statev2.sqlite is in"));
    // Below `scripts`, only the installer is talia's.
    let own = home.link().join("scripts/mine.sh");
    std::fs::create_dir(home.link().join("scripts")).unwrap();
    std::fs::write(&own, "mine").unwrap();
    std::fs::rename(home.link().join("web/mine"), home.top().join("aside")).unwrap();
    let said = home.refuses(&two);
    assert!(said.contains("talia-app/scripts/mine.sh is in"), "{said}");
    std::fs::remove_file(own).unwrap();
    std::fs::write(home.link().join("scripts/install"), "").unwrap();
    std::fs::rename(home.top().join("aside"), home.link().join("web/mine")).unwrap();

    // The command that is printed moves it out.
    std::fs::rename(home.link().join("web/mine"), &data).unwrap();
    let said = home.refuses(&two);
    let command = said.lines().find(|line| line.contains("mv ")).unwrap();
    let ran = Command::new("sh").args(["-c", command]).status().unwrap();
    assert!(ran.success());
    let mine = home.top().join("talia-data");
    std::fs::write(home.link().join(".DS_Store"), "").unwrap();
    home.installs(&two);

    // As a talia from before this leaves it: in the version of the link, and
    // then in the one before.
    let data = home.version("2222222").join("data");
    std::fs::rename(&mine, &data).unwrap();
    let said = home.refuses(&three);
    assert!(said.contains("2222222/data is in the folder"), "{said}");
    assert_eq!(home.installed(), Path::new("talia-apps/2222222"));
    assert_eq!(home.versions(), ["1111111", "2222222"]);
    let data = home.version("1111111").join("data");
    std::fs::rename(home.version("2222222").join("data"), &data).unwrap();
    home.age("1111111");
    let said = home.installs(&three);
    assert!(said.contains("1111111/data is no part of talia"), "{said}");
    let database = std::fs::read_to_string(data.join("statev2.sqlite"));
    assert_eq!(database.unwrap(), "mine");
    std::fs::remove_dir_all(data).unwrap();
    home.age("1111111");
    home.age("2222222");
    home.installs(&two);
    assert_eq!(home.versions(), ["2222222", "3333333"]);
}

#[test]
fn half_a_copy_is_removed_and_the_reason_said_once() {
    let home = Home::new();
    let package = package(&home.top(), "1111111");
    for name in ["one", "two"] {
        std::os::unix::fs::symlink("/nowhere", package.join("web").join(name)).unwrap();
    }
    let said = home.refuses(&package);
    assert!(said.contains("could not be copied: "), "{said}");
    assert_eq!(said.matches("No such file").count(), 1, "{said}");
    let left = std::fs::read_dir(home.share().join("talia-apps")).unwrap();
    let left: Vec<_> = left.map(|entry| entry.unwrap().file_name()).collect();
    assert_eq!(left, [".lock"]);
}

#[test]
fn a_server_that_follows_the_link_keeps_it_from_moving() {
    let home = Home::new();
    let [one, two] = ["1111111", "2222222"].map(|id| package(&home.top(), id));
    let web = home.link().join("web");
    let web = web.to_str().unwrap();
    // As the programs from before they resolved the folder.
    program(
        &one,
        &PROGRAM.replace(r#"[ -z "$OLD" ] || exit 1;"#, "exit 1;"),
    );
    home.installs(&one);
    let running = Running::start(&home.link().join("talia"), &["--static-dir", web]);
    let said = home.refuses(&two);
    assert!(said.contains("follows the talia-app link"), "{said}");
    assert_eq!(home.installed(), Path::new("talia-apps/1111111"));
    drop(running);
    home.installs(&two);

    // A newer one resolves it, so the link may move.
    let _running = Running::start(&home.link().join("talia"), &["--static-dir", web]);
    home.installs(&one);
}

/// A repository with `scripts/package.sh` that stops where it would build.
fn repository(folder: &Path) -> impl Fn(&[&str]) {
    std::fs::create_dir_all(folder.join("scripts")).unwrap();
    std::fs::copy(script("package.sh"), folder.join("scripts/package.sh")).unwrap();
    std::fs::write(folder.join("scripts/upstream-env.sh"), "exit 7\n").unwrap();
    let folder = folder.to_owned();
    move |arguments: &[&str]| {
        let status = Command::new("git")
            .args(["-c", "user.name=a", "-c", "user.email=a@example.invalid"])
            .args(["-c", "commit.gpgsign=false"])
            .args(arguments)
            .current_dir(&folder)
            .env("HOME", &folder)
            .status()
            .unwrap();
        assert!(status.success(), "{arguments:?}");
    }
}

#[test]
fn only_a_commit_is_packed_and_never_over_what_is_installed() {
    let home = Home::new();
    let folder = home.top().join("talia");
    let git = repository(&folder);
    git(&["init", "--quiet"]);
    git(&["add", "-A"]);
    git(&["commit", "--quiet", "-m", "a"]);
    let pack = |out: &Path| {
        let output = Command::new("bash")
            .arg(folder.join("scripts/package.sh"))
            .arg(out)
            .env("HOME", home.top())
            .output()
            .unwrap();
        let said = String::from_utf8(output.stderr).unwrap();
        (output.status.code(), said)
    };
    let out = home.top().join("out");

    let (code, said) = pack(&out);
    assert_eq!(code, Some(7), "{said}");
    assert!(said.contains("is not on origin/rewrite"), "{said}");
    git(&["update-ref", "refs/remotes/origin/rewrite", "HEAD"]);
    let (code, said) = pack(&out);
    assert_eq!((code, said.as_str()), (Some(7), ""));

    std::fs::write(folder.join("new"), "").unwrap();
    let (code, said) = pack(&out);
    assert_eq!(code, Some(1), "{said}");
    assert!(said.contains("uncommitted changes"), "{said}");

    std::fs::create_dir_all(home.version("1111111")).unwrap();
    std::os::unix::fs::symlink("talia-apps/1111111", home.link()).unwrap();
    for installed in [home.link(), home.version("2222222")] {
        let (code, said) = pack(&installed);
        assert_eq!(code, Some(1), "{said}");
        assert!(said.contains("is installed"), "{said}");
    }
}

#[test]
fn a_service_is_restarted_as_one() {
    let home = Home::new();
    let units = home.top().join(".config/systemd/user");
    std::fs::create_dir_all(&units).unwrap();
    std::fs::write(units.join("talia.service"), "").unwrap();
    let said = home.installs(&package(&home.top(), "1111111"));
    let restart = format!("{}/talia service restart\n", home.link().display());
    assert!(said.ends_with(&restart), "{said}");
    assert!(!said.contains("tmux"), "{said}");

    // One from before there was a service would not come back as one.
    let old = package(&home.top(), "2222222");
    program(&old, &PROGRAM.replacen('\n', "\nNO_SERVICE=\n", 1));
    let said = home.refuses(&old);
    let uninstall = format!("{}/talia service uninstall\n", home.link().display());
    assert!(said.ends_with(&uninstall), "{said}");
    assert_eq!(home.versions(), ["1111111"]);
    std::fs::remove_file(units.join("talia.service")).unwrap();
    assert!(home.installs(&old).contains("Installed talia 2222222"));
}
