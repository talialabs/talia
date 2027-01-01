//! `scripts/get`, the line that installs talia on a new computer, against a
//! GitHub on this machine (`get_server.py`) and in a home of its own.
//!
//! The script is run as it is, over real https: the `curl` on its `PATH` is the
//! machine's, told a certificate made for the test and where GitHub's names lead.

// Helpers are not `#[test]` functions, where clippy allows `unwrap`.
#![allow(clippy::unwrap_used)]

use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::os::unix::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Output, Stdio};

use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use tempfile::TempDir;

const RELEASES: &str = "api.github.com/repos/talialabs/talia/releases";

/// What the script and the installer may run. `curl` is made for each world.
const TOOLS: [&str; 17] = [
    "sh", "bash", "uname", "id", "tar", "gzip", "python3", "mktemp", "df", "awk", "grep", "chmod",
    "rm", "cat", "mkdir", "dirname", "readlink",
];

/// Answers `--help`, `--version` and `install` much as talia does.
const PROGRAM: &str = r#"#!/bin/sh
case "$1" in
  --help) echo "usage: talia service" ;;
  --version) cat "$(dirname "$(readlink -f "$0")")/VERSION" ;;
  install)
    if [ -e "$HOME/.local/bin/talia" ]; then echo "Another talia is there." >&2; exit 1; fi
    mkdir -p "$HOME/.local/bin"
    echo '#!/bin/sh' > "$HOME/.local/bin/talia"
    chmod 755 "$HOME/.local/bin/talia"
    echo "This adds it to your PATH: ..." ;;
esac
"#;

const PLATFORM: &str = if cfg!(target_os = "macos") {
    "macos-arm64"
} else if cfg!(target_arch = "aarch64") {
    "linux-arm64"
} else {
    "linux-x64"
};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn found(program: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|folder| folder.join(program))
        .find(|path| path.is_file())
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn script(path: &Path, text: &str) {
    let _ = std::fs::remove_file(path);
    write(path, text);
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn succeeds(command: &mut Command) {
    let output = command.output().unwrap();
    assert!(output.status.success(), "{output:?}");
}

fn digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// The archive of a release of `version`, as `scripts/release/assemble` makes it.
fn archive(version: &str) -> Vec<u8> {
    spoiled(version, |_| {})
}

/// The same, with something done to the package before it is packed.
fn spoiled(version: &str, spoil: impl Fn(&Path)) -> Vec<u8> {
    let folder = tempfile::tempdir().unwrap();
    let top = format!("talia-{PLATFORM}");
    let package = folder.path().join(&top);
    write(&package.join("web/index.html"), "talia");
    let text = format!("talia 2222222\nweb app e6cb4d2\nrelease {version}\n");
    write(&package.join("VERSION"), &text);
    script(&package.join("talia"), PROGRAM);
    let installer = std::fs::read_to_string(repository().join("scripts/install")).unwrap();
    script(&package.join("scripts/install"), &installer);
    spoil(&package);
    let file = folder.path().join("archive.tar.gz");
    succeeds(
        Command::new("tar")
            .arg("-czf")
            .arg(&file)
            .arg("-C")
            .arg(folder.path())
            .arg(top),
    );
    std::fs::read(file).unwrap()
}

/// An archive with one entry more than a folder and a file, whatever its name.
fn archive_with(name: &str, link: bool) -> Vec<u8> {
    let make = r#"
import io, sys, tarfile
top, name, link = sys.argv[1], sys.argv[2], sys.argv[3] == "true"
with tarfile.open(fileobj=sys.stdout.buffer, mode="w:gz") as archive:
    folder = tarfile.TarInfo(top)
    folder.type = tarfile.DIRTYPE
    archive.addfile(folder)
    entry = tarfile.TarInfo(name)
    if link:
        entry.type, entry.linkname = tarfile.SYMTYPE, "/etc"
        archive.addfile(entry)
    else:
        entry.size = 1
        archive.addfile(entry, io.BytesIO(b"x"))
"#;
    let top = format!("talia-{PLATFORM}");
    let output = Command::new("python3")
        .args(["-I", "-c", make, &top, name, &link.to_string()])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    output.stdout
}

struct World {
    folder: TempDir,
    server: Child,
    said: BufReader<ChildStdout>,
    routes: Map<String, Value>,
    /// The number of the next file of a release.
    next: u64,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = self.server.kill();
        let _ = self.server.wait();
    }
}

impl World {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let top = folder.path().canonicalize().unwrap();
        for name in ["home", "tools", "github"] {
            std::fs::create_dir(top.join(name)).unwrap();
        }
        let github = top.join("github");
        write(&github.join("routes.json"), "{}");
        succeeds(
            Command::new("openssl")
                .args([
                    "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
                ])
                .args(["-subj", "/CN=talia test", "-addext"])
                .arg("subjectAltName=DNS:api.github.com,DNS:files.test")
                .arg("-keyout")
                .arg(github.join("key.pem"))
                .arg("-out")
                .arg(github.join("cert.pem")),
        );
        let mut server = Command::new("python3")
            .arg("-I")
            .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/it/get_server.py"))
            .arg(&github)
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = BufReader::new(server.stdout.take().unwrap());
        let mut port = String::new();
        said.read_line(&mut port).unwrap();
        let port: u16 = port.trim().parse().unwrap();

        for name in TOOLS {
            if let Some(program) = found(name) {
                symlink(program, top.join("tools").join(name)).unwrap();
            }
        }
        // Macs have `shasum` and not all of them `sha256sum`.
        let sum = ["sha256sum", "shasum"]
            .into_iter()
            .find_map(|name| Some((name, found(name)?)))
            .unwrap();
        symlink(sum.1, top.join("tools").join(sum.0)).unwrap();
        let curl = format!(
            "#!/bin/sh\nexec '{}' -q --cacert '{}' --noproxy '*' \
             --connect-to api.github.com:443:127.0.0.1:{port} \
             --connect-to files.test:443:127.0.0.1:{port} \"$@\"\n",
            found("curl").unwrap().display(),
            github.join("cert.pem").display(),
        );
        script(&top.join("tools/curl"), &curl);
        Self {
            folder,
            server,
            said,
            routes: Map::new(),
            next: 1,
        }
    }

    fn top(&self) -> PathBuf {
        self.folder.path().canonicalize().unwrap()
    }

    fn home(&self) -> PathBuf {
        self.top().join("home")
    }

    fn tool(&self, name: &str) -> PathBuf {
        self.top().join("tools").join(name)
    }

    fn route(&mut self, at: &str, answer: Value) {
        self.routes.insert(at.to_owned(), answer);
        let text = Value::from(self.routes.clone()).to_string();
        write(&self.top().join("github/routes.json"), &text);
    }

    /// Puts a file of a release where GitHub has it, and gives its entry.
    fn file(&mut self, name: &str, bytes: &[u8]) -> Value {
        let id = self.next;
        self.next += 1;
        std::fs::write(self.top().join(format!("github/{id}")), bytes).unwrap();
        let asked = format!("{RELEASES}/assets/{id}");
        let location = format!("https://files.test/{id}");
        self.route(&asked, json!({"status": 302, "location": location}));
        self.route(&format!("files.test/{id}"), json!({"file": id.to_string()}));
        json!({"id": id, "name": name, "size": bytes.len(), "state": "uploaded",
               "digest": format!("sha256:{}", digest(bytes))})
    }

    /// A release with these two files.
    fn release_of(&mut self, version: &str, archive: &[u8], sums: &str) -> Value {
        let name = format!("talia-{PLATFORM}.tar.gz");
        let archive = self.file(&name, archive);
        let sums = self.file("SHA256SUMS", sums.as_bytes());
        json!({"tag_name": format!("v{version}"), "draft": false, "prerelease": true,
               "assets": [archive, sums]})
    }

    fn release(&mut self, version: &str) -> Value {
        let archive = archive(version);
        self.release_with(version, &archive)
    }

    /// A release with this archive and the sums that fit it.
    fn release_with(&mut self, version: &str, archive: &[u8]) -> Value {
        self.release_of(version, archive, &sums(archive))
    }

    fn list(&mut self, query: &str, releases: Value) {
        let file = format!("list-{}", self.next);
        self.next += 1;
        write(
            &self.top().join("github").join(&file),
            &releases.to_string(),
        );
        self.route(&format!("{RELEASES}{query}"), json!({"file": file}));
    }

    /// The first page of the list, as it is asked for without a version.
    fn newest(&mut self, releases: Value) {
        self.list("?per_page=20&page=1", releases);
    }

    fn command(&self, shell: &[&str], arguments: &[&str]) -> Command {
        let mut command = Command::new(self.tool(shell[0]));
        command
            .args(&shell[1..])
            .arg(repository().join("scripts/get"))
            .args(arguments)
            .env_clear()
            .env("PATH", self.top().join("tools"))
            .env("HOME", self.home())
            .current_dir(self.top());
        command
    }

    fn get(&self, arguments: &[&str]) -> Output {
        self.command(&["sh"], arguments).output().unwrap()
    }

    /// What it said when it refused, having left nothing behind.
    fn refuses(&self, arguments: &[&str]) -> String {
        let output = self.get(arguments);
        assert!(!output.status.success(), "{output:?}");
        assert_eq!(self.in_home(), [] as [&str; 0], "{output:?}");
        String::from_utf8(output.stderr).unwrap()
    }

    fn in_home(&self) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(self.home())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn asked(&self) -> String {
        std::fs::read_to_string(self.top().join("github/asked")).unwrap_or_default()
    }

    fn installed(&self) -> String {
        let version = self.home().join(".local/share/talia-app/VERSION");
        std::fs::read_to_string(version).unwrap()
    }
}

fn sums(archive: &[u8]) -> String {
    format!(
        "{}  talia-other.tar.gz\n{}  talia-{PLATFORM}.tar.gz\n",
        digest(b"other"),
        digest(archive)
    )
}

#[test]
fn installs_the_newest_release_of_the_channel_and_says_how_to_start_it() {
    let shells: [&[&str]; 2] = [&["sh"], &["bash", "--posix"]];
    for shell in shells {
        let mut world = World::new();
        let mut draft = world.release("0.4.0");
        draft["draft"] = json!(true);
        let nightly = world.release("0.3.0-nightly.20261223.1");
        let stable = world.release("0.2.0");
        let older = world.release("0.1.0");
        world.newest(json!([draft, nightly, stable, older]));

        let mut command = world.command(shell, &[]);
        command.env("TAR_OPTIONS", "--exclude=web");
        let output = command.output().unwrap();
        assert!(output.status.success(), "{output:?}");
        assert!(!String::from_utf8_lossy(&output.stderr).contains("preview"));
        let said = String::from_utf8(output.stdout).unwrap();
        assert!(world.installed().ends_with("release 0.2.0\n"));
        // Its own folder is gone.
        assert_eq!(world.in_home(), [".local"]);
        for words in [
            "Installed talia 2222222",
            "~/.local/share/talia-app/talia serve\n",
            "~/.local/share/talia-app/talia service install\n",
            "~/.local/share/talia-app/talia connect\n",
            "Your data:     ~/.talia ",
            "This adds it to your PATH: ...",
        ] {
            assert!(said.contains(words), "{words}: {said}");
        }
        assert!(!said.contains("Nothing was restarted"), "{said}");

        // Also the installed one is left alone, and nothing is asked.
        let asked = world.asked();
        let again = world.get(&["--channel", "nightly"]);
        assert!(!again.status.success(), "{again:?}");
        let said = String::from_utf8(again.stderr).unwrap();
        assert!(said.contains("installed here already"), "{said}");
        assert!(said.contains("talia update --channel nightly"), "{said}");
        assert_eq!(world.asked(), asked);
        assert!(world.installed().ends_with("release 0.2.0\n"));
    }
}

/// What it says to run works as it stands.
#[test]
fn it_makes_the_command_unless_something_is_there() {
    let with_command = |world: &mut World| {
        let release = world.release("0.2.0");
        world.newest(json!([release]));
        let tools = world.top().join("tools");
        let path = std::env::join_paths([tools, world.home().join(".local/bin")]).unwrap();
        let output = world.command(&["sh"], &[]).env("PATH", path).output();
        let output = output.unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout).unwrap()
    };
    let said = with_command(&mut World::new());
    assert!(said.contains("Start it:      talia serve\n"), "{said}");
    assert!(said.contains("Newer ones:    talia update\n"), "{said}");

    let mut world = World::new();
    let file = world.home().join(".local/bin/talia");
    script(&file, "of somebody");
    let said = with_command(&mut world);
    assert_eq!(std::fs::read_to_string(file).unwrap(), "of somebody");
    let full = "Start it:      ~/.local/share/talia-app/talia serve\n";
    assert!(said.contains(full), "{said}");
    assert!(said.contains("Another talia is there."), "{said}");
    let later = "makes it later: ~/.local/share/talia-app/talia install\n";
    assert!(said.ends_with(later), "{said}");
}

#[test]
fn a_channel_and_a_version_can_be_named() {
    let mut world = World::new();
    let stable = world.release("0.2.0");
    let nightly = world.release("0.3.0-nightly.20261223.1");
    // Not on the short page at the start: the list is read on.
    world.list("?per_page=5&page=1", json!([stable.clone()]));
    world.list("?per_page=100&page=1", json!([nightly]));
    let output = world.get(&["--channel=nightly"]);
    assert!(output.status.success(), "{output:?}");
    assert!(
        world
            .installed()
            .ends_with("release 0.3.0-nightly.20261223.1\n")
    );

    for arguments in [["--version", "0.2.0"].as_slice(), &["--version=v0.2.0"]] {
        let mut world = World::new();
        let release = world.release("0.2.0");
        world.list("/tags/v0.2.0", release);
        let output = world.get(arguments);
        assert!(output.status.success(), "{output:?}");
        assert!(world.installed().ends_with("release 0.2.0\n"));
    }

    let mut world = World::new();
    let preview = "0.3.0-preview.20261223.1";
    let release = world.release(preview);
    world.list(&format!("/tags/v{preview}"), release);
    let output = world.get(&["--version", preview]);
    assert!(output.status.success(), "{output:?}");
    let said = String::from_utf8(output.stderr).unwrap();
    assert!(said.contains("is a preview"), "{said}");

    // GitHub answers with another release than the one that was asked for.
    let mut world = World::new();
    let other = world.release("0.1.0");
    world.list("/tags/v0.2.0", other);
    let said = world.refuses(&["--version", "0.2.0"]);
    assert!(said.contains("there is no release 0.2.0"), "{said}");

    let mut world = World::new();
    let said = world.refuses(&["--version", "0.9.0"]);
    assert!(said.contains("there is no release 0.9.0"), "{said}");
    let nightly = world.release("0.3.0-nightly.20261223.1");
    world.newest(json!([nightly]));
    world.list("?per_page=100&page=1", json!([]));
    let said = world.refuses(&[]);
    assert!(said.contains("no published stable release"), "{said}");
    for (arguments, words) in [
        (["--version", "1;rm"].as_slice(), "is not a version"),
        (&["--version="], "is not a version"),
        (&["--channel", "preview"], "stable or nightly"),
        (&["--channel"], "needs a value"),
        (
            &["--version", "0.2.0", "--channel", "stable"],
            "leave out --channel",
        ),
        (&["--yes"], "does not take --yes"),
    ] {
        let said = world.refuses(arguments);
        assert!(said.contains(words), "{words}: {said}");
    }
}

#[test]
fn what_is_not_the_release_installs_nothing() {
    type Spoil = fn(&mut World);
    let cases: &[(&str, Spoil)] = &[
        ("there is no release of talia yet", |world| {
            world.newest(json!([]));
        }),
        ("it is not public (yet)", |_| {}),
        ("no more requests", |world| {
            world.route(
                &format!("{RELEASES}?per_page=20&page=1"),
                json!({"status": 403}),
            );
        }),
        ("could not be read", |world| {
            world.newest(json!({"message": "no list"}));
        }),
        ("is not the file of the release", |world| {
            let good = archive("0.2.0");
            let mut changed = good.clone();
            changed[good.len() / 2] ^= 1;
            let release = world.release_of("0.2.0", &changed, &sums(&good));
            world.newest(json!([release]));
        }),
        ("is not the file of the release", |world| {
            let release = world.release_of("0.2.0", &archive("0.2.0"), &sums(b"another"));
            world.newest(json!([release]));
        }),
        ("SHA256SUMS is not the file", |world| {
            let mut release = world.release("0.2.0");
            release["assets"][1]["digest"] = json!(format!("sha256:{}", digest(b"another")));
            world.newest(json!([release]));
        }),
        ("is not all there", |world| {
            let mut release = world.release("0.2.0");
            release["assets"][0]["state"] = json!("new");
            world.newest(json!([release]));
        }),
        ("is not all there", |world| {
            let mut release = world.release("0.2.0");
            release["assets"][0]["size"] = json!((1_u64 << 30) + 1);
            world.newest(json!([release]));
        }),
        ("is not the file that GitHub lists", |world| {
            let mut release = world.release("0.2.0");
            release["assets"][0]["digest"] = json!(format!("sha256:{}", digest(b"another")));
            world.newest(json!([release]));
        }),
        ("does not name", |world| {
            let archive = archive("0.2.0");
            let twice = format!("{}{}", sums(&archive), sums(&archive));
            let release = world.release_of("0.2.0", &archive, &twice);
            world.newest(json!([release]));
        }),
        ("does not name", |world| {
            let release = world.release_of("0.2.0", &archive("0.2.0"), "nothing\n");
            world.newest(json!([release]));
        }),
        (
            "does not have one SHA256SUMS. Its files may still be on their way: try again in a few minutes",
            |world| {
                let mut release = world.release("0.2.0");
                release["assets"].as_array_mut().unwrap().pop();
                world.newest(json!([release]));
            },
        ),
        ("does not have one talia-", |world| {
            let mut release = world.release("0.2.0");
            let archive = release["assets"][0].clone();
            release["assets"].as_array_mut().unwrap().push(archive);
            world.newest(json!([release]));
        }),
        ("does not say that it is of release 0.2.0", |world| {
            let archive = archive("0.1.0");
            let release = world.release_of("0.2.0", &archive, &sums(&archive));
            world.newest(json!([release]));
        }),
        ("does not say that it is of release 0.2.0", |world| {
            let archive = spoiled("0.2.0", |package| {
                let text = "talia 2222222\nrelease 0.2.0\nrelease 0.1.0\n";
                write(&package.join("VERSION"), text);
            });
            let release = world.release_with("0.2.0", &archive);
            world.newest(json!([release]));
        }),
        ("does not say that it is of release 0.2.0", |world| {
            let archive = spoiled("0.2.0", |package| {
                write(&package.join("VERSION"), "talia 2222222\n");
            });
            let release = world.release_with("0.2.0", &archive);
            world.newest(json!([release]));
        }),
        ("has no installer in its download", |world| {
            let archive = spoiled("0.2.0", |package| {
                std::fs::remove_dir_all(package.join("scripts")).unwrap();
            });
            let release = world.release_with("0.2.0", &archive);
            world.newest(json!([release]));
        }),
        ("broke off", |world| {
            let release = world.release("0.2.0");
            let number = release["assets"][0]["id"].to_string();
            world.route(
                &format!("files.test/{number}"),
                json!({"file": number, "cut": true}),
            );
            world.newest(json!([release]));
        }),
        ("curl ended with 1)", |world| {
            // Sent on to plain http.
            let release = world.release("0.2.0");
            let number = release["assets"][0]["id"].to_string();
            let location = format!("http://files.test/{number}");
            world.route(
                &format!("{RELEASES}/assets/{number}"),
                json!({"status": 302, "location": location}),
            );
            world.newest(json!([release]));
        }),
        ("outside of", |world| {
            let archive = archive_with(&format!("talia-{PLATFORM}/../escaped"), false);
            let release = world.release_of("0.2.0", &archive, &sums(&archive));
            world.newest(json!([release]));
        }),
        ("outside of", |world| {
            let archive = archive_with("escaped", false);
            let release = world.release_of("0.2.0", &archive, &sums(&archive));
            world.newest(json!([release]));
        }),
        ("no file or folder", |world| {
            let archive = archive_with(&format!("talia-{PLATFORM}/web"), true);
            let release = world.release_of("0.2.0", &archive, &sums(&archive));
            world.newest(json!([release]));
        }),
    ];
    for &(words, spoil) in cases {
        let mut world = World::new();
        spoil(&mut world);
        let said = world.refuses(&[]);
        assert!(said.contains(words), "{words}: {said}");
        assert!(!world.top().join("escaped").exists(), "{words}");
    }
}

#[test]
fn what_the_computer_lacks_is_said_before_anything_is_fetched() {
    let mut world = World::new();
    let release = world.release("0.2.0");
    world.newest(json!([release]));
    let refused = |name: &str, stand_in: Option<&str>, words: &str| {
        let tool = world.tool(name);
        let kept = world.top().join("kept");
        std::fs::rename(&tool, &kept).unwrap();
        if let Some(text) = stand_in {
            script(&tool, text);
        }
        let said = world.refuses(&[]);
        assert!(said.contains(words), "{words}: {said}");
        // The disk is asked for room once the size is known, and before the download.
        let downloads = |asked: &str| asked.contains("/assets/");
        match name {
            "df" => assert!(!downloads(&world.asked()), "{words}"),
            _ => assert_eq!(world.asked(), "", "{words}"),
        }
        let _ = std::fs::remove_file(&tool);
        std::fs::rename(kept, tool).unwrap();
    };
    for name in ["curl", "tar", "python3"] {
        refused(name, None, &format!("{name} is missing"));
    }
    let sum = ["sha256sum", "shasum"]
        .into_iter()
        .find(|name| world.tool(name).exists())
        .unwrap();
    refused(sum, None, "sha256sum (or shasum) is missing");
    // As the stub of a Mac without Apple's command line tools.
    refused("python3", Some("#!/bin/sh\nexit 1\n"), "does not run here");
    refused(
        "uname",
        Some("#!/bin/sh\n[ \"$1\" = -s ] && echo FreeBSD || echo amd64\n"),
        "no download of talia for this computer (FreeBSD amd64)",
    );
    refused(
        "df",
        Some("#!/bin/sh\necho head\necho disk 100 99 1 99% /\n"),
        "the disk is full",
    );
}

#[test]
fn not_without_a_home_and_not_for_root_through_sudo() {
    let mut world = World::new();
    let release = world.release("0.2.0");
    world.newest(json!([release]));
    let refused = |mut command: Command, words: &str| {
        let output = command.output().unwrap();
        assert!(!output.status.success(), "{output:?}");
        let said = String::from_utf8(output.stderr).unwrap();
        assert!(said.contains(words), "{words}: {said}");
        assert_eq!(world.asked(), "", "{words}");
        assert_eq!(world.in_home(), [] as [&str; 0], "{words}");
    };
    // `home` is the home folder, seen from where the script runs.
    for home in [None, Some(""), Some("home")] {
        let mut command = world.command(&["sh"], &[]);
        match home {
            Some(home) => command.env("HOME", home),
            None => command.env_remove("HOME"),
        };
        refused(command, "HOME does not name");
    }
    // As `sudo` leaves it.
    script(&world.tool("id"), "#!/bin/sh\necho 0\n");
    let mut command = world.command(&["sh"], &[]);
    command.env("SUDO_USER", "somebody");
    refused(command, "without sudo");
}

/// As after a `talia update` that was killed: versions, and no `talia-app`.
#[test]
fn what_the_installer_did_with_older_versions_is_said() {
    let mut world = World::new();
    let release = world.release("0.2.0");
    world.newest(json!([release]));
    let apps = world.home().join(".local/share/talia-apps");
    for name in ["0000000", "1111111"] {
        write(&apps.join(name).join("VERSION"), &format!("talia {name}\n"));
    }
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
    let folder = std::fs::File::open(apps.join("0000000")).unwrap();
    folder.set_modified(old).unwrap();

    let output = world.get(&[]);
    assert!(output.status.success(), "{output:?}");
    let said = String::from_utf8(output.stdout).unwrap();
    for (word, name) in [("Removed", "0000000"), ("Kept", "1111111")] {
        let told = |line: &str| line.starts_with(word) && line.contains(name);
        assert!(said.lines().any(told), "{word} {name}: {said}");
    }
}

#[test]
fn a_signal_leaves_nothing_behind() {
    use rustix::process::Signal;
    // Ctrl+C, a closed terminal, Ctrl+\\ and `kill`.
    let signals = [
        (Signal::INT, 130),
        (Signal::HUP, 129),
        (Signal::QUIT, 131),
        (Signal::TERM, 143),
    ];
    for (signal, code) in signals {
        let mut world = World::new();
        let release = world.release("0.2.0");
        let number = release["assets"][0]["id"].to_string();
        world.route(
            &format!("files.test/{number}"),
            json!({"file": number, "hangs": true}),
        );
        world.newest(json!([release]));
        let mut child = world
            .command(&["sh"], &[])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .process_group(0)
            .spawn()
            .unwrap();
        let mut line = String::new();
        world.said.read_line(&mut line).unwrap();
        assert_eq!(line, "hanging\n");
        assert_eq!(world.in_home().len(), 1, "its folder");
        let folder = world.home().join(&world.in_home()[0]);
        let mode = std::fs::metadata(folder).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);

        let group = rustix::process::Pid::from_child(&child);
        rustix::process::kill_process_group(group, signal).unwrap();
        let status = child.wait().unwrap();
        let mut said = String::new();
        child
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut said)
            .unwrap();
        assert_eq!(status.code(), Some(code), "{signal:?}: {said}");
        assert!(said.contains("talia is not installed"), "{said}");
        assert_eq!(world.in_home(), [] as [&str; 0], "{signal:?}");
    }
}

/// What it says goes to somebody who has stopped listening.
#[test]
fn a_closed_pipe_leaves_nothing_behind() {
    let mut world = World::new();
    let release = world.release("0.2.0");
    world.newest(json!([release]));
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let mut command = world.command(&["sh"], &[]);
    let status = command.stdout(Stdio::null()).stderr(writer).status();
    assert_eq!(status.unwrap().code(), Some(141));
    assert_eq!(world.in_home(), [] as [&str; 0]);
}

#[test]
fn a_download_of_the_script_that_broke_off_runs_nothing() {
    let world = World::new();
    // Says that it was run, in the place of all that the script runs.
    let told = world.top().join("told");
    for name in ["uname", "curl", "mktemp", "rm", "python3"] {
        let text = format!("#!/bin/sh\necho {name} >>'{}'\nexit 1\n", told.display());
        script(&world.tool(name), &text);
    }
    let whole = std::fs::read(repository().join("scripts/get")).unwrap();
    let run = |length: usize| {
        let mut child = Command::new(world.tool("sh"))
            .env_clear()
            .env("PATH", world.top().join("tools"))
            .env("HOME", world.home())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        // A shell that gives up early closes its end.
        let _ = child.stdin.take().unwrap().write_all(&whole[..length]);
        child.wait().unwrap();
        std::fs::read_to_string(&told).unwrap_or_default()
    };
    // The end of each line, and every byte of the last ones.
    let end = whole.len() - 1;
    let lines = (0..end).filter(|&at| whole[at] == b'\n' || at + 40 > end);
    for length in lines {
        assert_eq!(run(length), "", "after {length} bytes");
        assert_eq!(world.in_home(), [] as [&str; 0]);
    }
    assert_ne!(run(whole.len()), "");
}
