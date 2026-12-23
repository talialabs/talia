//! Against upstream's own setup on made-up machines
//! (`tests/oracle/browser-setup.mjs`). A machine here is a temporary folder
//! whose programs are scripts that note how they were called: nothing of the
//! real one is asked or changed.

use std::os::unix::fs::PermissionsExt as _;

use serde_json::Value;
use talia_prims::SystemClock;

use super::*;

const CASES: &str = include_str!("../../tests/fixtures/browser-setup.json");

/// A machine as one case describes it.
struct Machine {
    top: tempfile::TempDir,
    base_dir: PathBuf,
    env: Vec<(OsString, OsString)>,
    scenario: Value,
    clock: SystemClock,
}

/// What a run on a machine did, with the folder it is in left out.
struct Ran {
    /// What was said, but for the lists of commands before a question.
    said: Vec<String>,
    /// Those lists.
    asked: Vec<String>,
    failure: Option<String>,
    commands: Vec<String>,
}

fn write(path: &Path, content: &str, mode: u32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, content).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// What a fake program that changes the machine also notes: what it was told
/// by its environment, and by whoever types.
const WITNESS: &str = "echo \"${APT_CONFIG-}${LD_LIBRARY_PATH-}\" >>'{top}/leaked'\n\
    read -r typed && echo \"$typed\" >>'{top}/leaked'\n\
    echo \"${DEBIAN_FRONTEND-}\" >>'{top}/frontend'\n";

impl Machine {
    fn new(scenario: &Value) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let top = folder.path();
        let shown = top.to_str().unwrap();
        let log = format!("{shown}/log");
        let text = |name: &str| scenario[name].as_str();
        let on = |name: &str| scenario[name].as_bool().unwrap();
        let program = |folder: &str, name: &str, body: String| {
            let file = top.join(folder).join(name);
            write(
                &file,
                &format!("#!/bin/sh\necho \"{name} $*\" >>'{log}'\n{body}"),
                0o755,
            );
        };
        let uid = rustix::process::getuid().as_raw();
        let gid = rustix::process::getgid().as_raw();
        let witness = WITNESS.replace("{top}", shown);

        write(
            &top.join(USERNS_RESTRICTION),
            text("userns").unwrap(),
            0o644,
        );
        std::fs::create_dir_all(top.join("etc/apparmor.d")).unwrap();
        std::fs::create_dir_all(top.join("usr/bin")).unwrap();
        std::os::unix::fs::symlink("/usr/bin/setsid", top.join("usr/bin/setsid")).unwrap();
        if on("profile") {
            write(&top.join(PROFILE), "an administrator's\n", 0o644);
        }
        if on("font") {
            write(&top.join("font"), "", 0o644);
        }

        let fails = text("fails").unwrap_or("nothing");
        let gained = if on("fontsAfter") {
            format!("case \"$*\" in *fonts-liberation*) : >'{shown}/font';; esac\n")
        } else {
            String::new()
        };
        program(
            "usr/bin",
            "fc-match",
            format!("[ -e '{shown}/font' ] && printf %s /usr/share/fonts/sans.ttf\ntrue\n"),
        );
        program(
            "usr/sbin",
            "apparmor_parser",
            format!("{witness}case \"apparmor_parser $*\" in '{fails}'*) exit 100;; esac\n"),
        );
        if on("apt") {
            program(
                "usr/bin",
                "apt-get",
                format!("{witness}case \"apt-get $*\" in '{fails}'*) exit 100;; esac\n{gained}"),
            );
        }
        let offered: Vec<&str> = scenario["offered"]
            .as_array()
            .unwrap()
            .iter()
            .map(|name| name.as_str().unwrap())
            .collect();
        let offered = offered.join(" ");
        program(
            "usr/bin",
            "apt-cache",
            format!(
                "[ \"$LC_ALL\" = C ] && field=Candidate: || field='Candidat :'\nshift\n\
                 for p in \"$@\"; do\n\
                 case \" {offered} \" in *\" $p \"*) v=1.0;; *) v='(none)';; esac\n\
                 printf '%s:\\n  %s %s\\n' \"$p\" \"$field\" \"$v\"\ndone\n"
            ),
        );
        program(
            "usr/bin",
            "getent",
            format!(
                "case \"$2\" in me|{uid}) echo 'me:x:{uid}:{gid}::{shown}/home/me:/bin/sh';; \
                 *) exit 2;; esac\n"
            ),
        );
        let listed = text("ldd").unwrap_or_default();
        program("usr/bin", "ldd", format!("printf '%s' '{listed}'\n"));
        // What a user's `PATH` might hold, and root must never run.
        for name in [
            "apparmor_parser",
            "apt-cache",
            "apt-get",
            "fc-match",
            "getent",
            "ldd",
            "setsid",
        ] {
            write(
                &top.join("hostile").join(name),
                &format!("#!/bin/sh\necho \"hostile {name} $*\" >>'{log}'\nexit 1\n"),
                0o755,
            );
        }

        let base_dir = if on("named") {
            top.join("data")
        } else {
            top.join("home/me/.talia")
        };
        if on("browser") {
            let browser =
                base_dir.join("tools/chrome-headless-shell/linux64/154/chrome-headless-shell");
            let answer = if text("ldd").is_some() {
                "echo 'error while loading shared libraries: libasound.so.2: cannot open shared object file' >&2\nexit 127\n"
            } else {
                "echo 'Chrome 154'\n"
            };
            // Who it runs as, where, and in which session.
            let witness = format!(
                "read -r _ _ _ _ _ session _ </proc/$$/stat\n\
                 echo \"$(/usr/bin/id -u) $(/usr/bin/id -g) $session $(pwd) $HOME\" >>'{shown}/who'\n"
            );
            write(
                &browser,
                &format!("#!/bin/sh\necho \"<browser> $*\" >>'{log}'\n{witness}{answer}"),
                0o755,
            );
        }

        let mut path = top.join("usr/bin").into_os_string();
        if on("root") {
            let mut hostile = top.join("hostile").into_os_string();
            hostile.push(":");
            hostile.push(path);
            path = hostile;
        }
        let mut env = vec![(OsString::from("PATH"), path)];
        let mut set = |name: &str, value: String| env.push((name.into(), value.into()));
        set("APT_CONFIG", "/nowhere/apt.conf".to_owned());
        set("LD_LIBRARY_PATH", "/nowhere".to_owned());
        if let Some(user) = text("sudoUser") {
            set("SUDO_USER", user.to_owned());
            set("SUDO_UID", uid.to_string());
        }
        if let Some(sandbox) = text("sandbox") {
            set("T3CODE_SERVER_BROWSER_SANDBOX", sandbox.to_owned());
        }
        Self {
            top: folder,
            base_dir,
            env,
            scenario: scenario.clone(),
            clock: SystemClock::default(),
        }
    }

    /// What the machine holds under `name`, or nothing.
    fn noted(&self, name: &str) -> String {
        std::fs::read_to_string(self.top.path().join(name)).unwrap_or_default()
    }

    fn host(&self) -> Host<'_> {
        Host {
            linux: self.scenario["platform"] == "linux",
            root: self.scenario["root"].as_bool().unwrap(),
            terminal: false,
            env: self.env.clone(),
            top: self.top.path().to_owned(),
            executable: self.scenario["executable"].as_str().unwrap().into(),
            clock: &self.clock,
        }
    }

    /// Runs the setup, answering its questions with `answers` in turn and then
    /// with no.
    async fn run(&self, answers: &[bool]) -> Ran {
        let shown = self.top.path().to_str().unwrap().to_owned();
        let mut said = Vec::new();
        let mut asked = Vec::new();
        let mut say = |line: String| {
            let line = line.replace(&shown, "");
            if line.starts_with("Setup runs these as root:") {
                asked.push(line);
            } else {
                said.push(line);
            }
        };
        let mut answers = answers.iter().copied();
        let mut confirm = || answers.next().unwrap_or(false);
        let host = self.host();
        let named = self.scenario["named"].as_bool().unwrap();
        let base_dir = if named {
            self.base_dir.clone()
        } else {
            sudo_base_dir(&host).await.unwrap().unwrap()
        };
        assert_eq!(base_dir, self.base_dir);
        let done = setup(&host, &base_dir, named, &mut say, &mut confirm).await;
        let commands = std::fs::read_to_string(self.top.path().join("log")).unwrap_or_default();
        let browser = base_dir
            .join("tools/chrome-headless-shell/linux64/154/chrome-headless-shell")
            .to_string_lossy()
            .into_owned();
        Ran {
            said,
            asked,
            failure: done.err().map(|failure| failure.message),
            commands: commands
                .lines()
                .map(|line| line.replace(&browser, "<browser>").replace(&shown, ""))
                .collect(),
        }
    }

    fn profile(&self) -> Option<String> {
        std::fs::read_to_string(self.top.path().join(PROFILE)).ok()
    }
}

fn cases() -> Vec<Value> {
    serde_json::from_str(CASES).unwrap()
}

fn case(name: &str) -> Value {
    let found = cases().into_iter().find(|case| case["name"] == name);
    found.unwrap()["scenario"].clone()
}

fn strings(value: &Value) -> Vec<String> {
    let listed = value.as_array().unwrap().iter();
    listed
        .map(|line| line.as_str().unwrap().to_owned())
        .collect()
}

// Linux's setup, which starts programs with `setsid`; a Mac has nothing to set up.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn says_and_runs_what_upstream_does_once_agreed() {
    let cases = cases();
    assert!(cases.len() > 20);
    for case in &cases {
        let name = case["name"].as_str().unwrap();
        let machine = Machine::new(&case["scenario"]);
        let ran = machine.run(&[true, true]).await;
        let upstream = &case["upstream"];
        assert_eq!(ran.said, strings(&upstream["said"]), "{name}");
        // Root also asks whom the downloaded browser is of.
        let looked = |line: &&String| {
            let who = line.strip_prefix("getent passwd ");
            who.is_none_or(|who| who.parse::<u32>().is_err())
        };
        let commands: Vec<&String> = ran.commands.iter().filter(looked).collect();
        assert_eq!(
            commands,
            strings(&upstream["commands"]).iter().collect::<Vec<_>>(),
            "{name}"
        );
        assert_eq!(
            ran.failure.as_deref(),
            upstream["failure"].as_str(),
            "{name}"
        );
        // Upstream leaves a profile it wrote and could not load.
        let kept = match name {
            "the profile does not load" => None,
            _ => upstream["profile"].as_str(),
        };
        assert_eq!(machine.profile().as_deref(), kept, "{name}");
        // Nothing of the user's `PATH` or environment reaches root's programs,
        // nothing typed reaches them without a terminal, and apt is told so.
        assert_eq!(machine.noted("leaked").trim(), "", "{name}");
        for line in machine.noted("frontend").lines() {
            assert_eq!(line, "noninteractive", "{name}");
        }
        // Whatever changes the machine was listed first, as it was run.
        let changing =
            |line: &&String| line.starts_with("apparmor_parser ") || line.starts_with("apt-get ");
        for command in ran.commands.iter().filter(changing) {
            let listed = |list: &String| {
                list.lines().any(|line| {
                    let line = line.strip_prefix("  /usr/");
                    let line = line.and_then(|line| line.split_once('/'));
                    line.is_some_and(|(_, line)| line == command.as_str())
                })
            };
            assert!(ran.asked.iter().any(listed), "{name}: {command}");
        }
        if !case["scenario"]["root"].as_bool().unwrap() {
            assert!(ran.asked.is_empty(), "{name}");
        }
    }
}

// Linux's setup, which starts programs with `setsid`; a Mac has nothing to set up.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn nothing_changes_without_a_yes() {
    let changes = |ran: &Ran| {
        let changing =
            |line: &&String| line.starts_with("apparmor_parser ") || line.starts_with("apt-get ");
        ran.commands.iter().filter(changing).count()
    };

    let machine = Machine::new(&case("root, everything"));
    let ran = machine.run(&[]).await;
    assert_eq!(ran.failure.as_deref(), Some("Nothing was changed."));
    assert_eq!(changes(&ran), 0);
    assert_eq!(machine.profile(), None);
    assert!(ran.said.is_empty(), "{:?}", ran.said);
    let listed = &ran.asked[0];
    assert!(listed.contains("  write /etc/apparmor.d/talia-chrome-headless-shell:\n"));
    assert!(listed.contains("      userns,\n"), "{listed}");
    assert!(
        listed.contains(
            "  /usr/sbin/apparmor_parser -r /etc/apparmor.d/talia-chrome-headless-shell\n"
        )
    );
    assert!(listed.contains("  /usr/bin/apt-get update\n"), "{listed}");

    // Yes to the lists, no to the install.
    let machine = Machine::new(&case("root, everything"));
    let ran = machine.run(&[true]).await;
    assert_eq!(ran.failure.as_deref(), Some("Nothing was installed."));
    assert_eq!(changes(&ran), 2);
    assert_eq!(ran.asked.len(), 2);
    let install = "  /usr/bin/apt-get install -y --no-install-recommends";
    assert!(ran.asked[1].contains(&format!("{install} libnss3 ")));
    assert!(ran.asked[1].contains(&format!("{install} fontconfig ")));
}

// Linux's setup, which starts programs with `setsid`; a Mac has nothing to set up.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn t3_codes_profile_is_loaded_rather_than_a_second_one() {
    let machine = Machine::new(&case("root writes and loads"));
    let theirs = machine.top.path().join(T3_PROFILE);
    write(&theirs, "theirs\n", 0o644);
    let ran = machine.run(&[true]).await;
    assert_eq!(ran.failure, None);
    assert_eq!(machine.profile(), None);
    assert!(
        ran.commands
            .contains(&"apparmor_parser -r /etc/apparmor.d/t3-chrome-headless-shell".to_owned()),
        "{:?}",
        ran.commands
    );
    assert!(!ran.asked[0].contains("write "), "{}", ran.asked[0]);
}

/// A browser that is a link to another user's file, root's here: it runs as
/// whoever's folder the link is in, who can point it anywhere, and not as whose
/// file it leads to.
#[tokio::test]
async fn a_link_runs_as_who_can_change_it() {
    let uid = rustix::process::getuid().as_raw();
    let top = tempfile::tempdir().unwrap();
    let link = top.path().join("chrome-headless-shell");
    std::os::unix::fs::symlink("/usr/bin/true", &link).unwrap();
    std::fs::create_dir_all(top.path().join("usr/bin")).unwrap();
    let getent = format!("#!/bin/sh\necho 'me:x:{uid}:1::/home/me:/bin/sh'\n");
    write(&top.path().join("usr/bin/getent"), &getent, 0o755);
    let clock = SystemClock::default();
    let host = Host {
        linux: true,
        root: true,
        terminal: false,
        env: Vec::new(),
        top: top.path().to_owned(),
        executable: "/opt/talia".into(),
        clock: &clock,
    };
    for account in [host.runs_as(&link).await, host.data_owner(&link).await] {
        assert_eq!(account.ok().flatten().map(|account| account.uid), Some(uid));
    }
}

/// The way to a program, part by part, on a made-up machine.
#[test]
fn the_first_part_that_is_not_roots_names_the_user() {
    // What is not listed is not there.
    let parts: &[(&str, u32, u32, Option<&str>)] = &[
        ("/", 0, 0o040_755, None),
        ("/usr", 0, 0o040_755, None),
        ("/usr/true", 0, 0o100_755, None),
        ("/tmp", 0, 0o041_777, None),
        ("/tmp/roots", 0, 0o100_755, None),
        ("/tmp/link", 1000, 0o120_777, Some("/home/other/program")),
        ("/home", 0, 0o040_755, None),
        ("/home/me", 1000, 0o040_755, None),
        ("/home/other", 1001, 0o040_755, None),
        ("/opt", 0, 0o040_755, None),
        ("/opt/out", 0, 0o120_777, Some("../home/other/program")),
        ("/opt/round", 0, 0o120_777, Some("round")),
        ("/srv", 0, 0o040_777, None),
        ("/var", 0, 0o040_775, None),
    ];
    let look = |path: &Path| {
        let found = parts.iter().find(|(known, ..)| Path::new(known) == path);
        let &(_, uid, mode, link) = found.ok_or(std::io::ErrorKind::NotFound)?;
        let link = link.map(PathBuf::from);
        Ok(owner::Part { uid, mode, link })
    };
    let of = |path: &str| owner::first_user(Path::new(path), look);
    assert_eq!(of("/usr/true"), Ok(None));
    assert_eq!(of("/tmp/roots"), Ok(None));
    // Nothing below the user's folder is looked at.
    assert_eq!(of("/home/me/anything/at/all"), Ok(Some(1000)));
    // A user's link is theirs, wherever it leads; root's is followed.
    assert_eq!(of("/tmp/link"), Ok(Some(1000)));
    assert_eq!(of("/opt/out"), Ok(Some(1001)));
    assert_eq!(of("/usr/../home/me"), Ok(Some(1000)));
    assert!(
        of("/srv/program")
            .unwrap_err()
            .starts_with("others can write in /srv,")
    );
    assert!(
        of("/var/program")
            .unwrap_err()
            .starts_with("others can write in /var,")
    );
    assert!(of("/opt/round").unwrap_err().ends_with("too many links"));
    assert!(of("/usr/gone").is_err());
}

/// The browser lies where its owner can write: root runs it as that owner, in
/// a session of its own.
// Linux's setup, which starts programs with `setsid`; a Mac has nothing to set up.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn root_runs_the_browser_as_its_owner() {
    let uid = rustix::process::getuid().as_raw();
    let gid = rustix::process::getgid().as_raw();
    let mine = rustix::process::getsid(None).unwrap().as_raw_nonzero();
    // With `sudo`, and with a root login that says nothing of who called.
    for name in ["root installs", "root itself, a library"] {
        let machine = Machine::new(&case(name));
        let home = machine.top.path().join("home/me");
        let ran = machine.run(&[true, true]).await;
        assert_eq!(ran.failure, None, "{name}");
        let who = machine.noted("who");
        let who: Vec<&str> = who.split_whitespace().collect();
        assert_eq!(who[..2], [uid.to_string(), gid.to_string()], "{name}");
        assert_ne!(who[2], mine.to_string(), "{name}");
        assert_eq!(who[3..], ["/", home.to_str().unwrap()], "{name}");
    }

    // A group this test cannot take on: the program must then not start, and
    // the host is not called ready.
    let machine = Machine::new(&case("root writes and loads"));
    let getent = machine.top.path().join("usr/bin/getent");
    let other = format!("#!/bin/sh\necho 'me:x:{uid}:1::/:/bin/sh'\n");
    write(&getent, &other, 0o755);
    let ran = machine.run(&[true]).await;
    assert_eq!(machine.noted("who"), "");
    assert!(ran.said[0].starts_with("Could not check the browser at "));
    assert!(!ran.said.iter().any(|line| line.contains("is ready")));
    assert!(
        ran.failure
            .unwrap()
            .starts_with("Not everything could be checked"),
    );
}

#[tokio::test]
async fn a_root_owned_program_runs_only_from_where_root_alone_writes() {
    let folder = tempfile::tempdir().unwrap();
    let link = folder.path().join("chrome-headless-shell");
    std::os::unix::fs::symlink("/usr/bin/true", &link).unwrap();
    let own = folder.path().join("own");
    write(&own, "", 0o755);
    assert!(only_roots(Path::new("/usr/bin/true")));
    assert!(!only_roots(&link));
    assert!(!only_roots(&own));

    let clock = SystemClock::default();
    let host = Host {
        linux: true,
        root: true,
        terminal: false,
        env: Vec::new(),
        top: "/".into(),
        executable: "/opt/talia".into(),
        clock: &clock,
    };
    // Root's way, but anybody can write in it.
    let refused = host.runs_as(Path::new("/tmp")).await.err().unwrap();
    assert_eq!(
        refused.to_string(),
        "it is root's, but others can write where it is"
    );
    let system = host.runs_as(Path::new("/usr/bin/true")).await;
    assert_eq!(system.ok().unwrap().map(|account| account.uid), Some(0));
}

#[tokio::test]
async fn a_check_that_cannot_be_made_is_not_a_ready_host() {
    let machine = Machine::new(&case("ready"));
    let browser = machine
        .base_dir
        .join("tools/chrome-headless-shell/linux64/154/chrome-headless-shell");
    std::fs::set_permissions(&browser, std::fs::Permissions::from_mode(0o644)).unwrap();
    let ran = machine.run(&[]).await;
    assert_eq!(ran.said.len(), 1, "{:?}", ran.said);
    let said = &ran.said[0];
    assert!(
        said.starts_with("Could not check the browser at /data/"),
        "{said}"
    );
    assert!(ran.failure.is_some());
}

// Linux's setup, which starts programs with `setsid`; a Mac has nothing to set up.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_profile_that_was_half_written_is_written_anew() {
    let half = &PROFILE_TEXT[..PROFILE_TEXT.len() / 2];
    let machine = Machine::new(&case("blocked"));
    write(&machine.top.path().join(PROFILE), half, 0o644);
    let ran = machine.run(&[]).await;
    assert!(
        ran.said.iter().any(|line| line.contains("This needs root")),
        "{:?}",
        ran.said
    );

    let machine = Machine::new(&case("root writes and loads"));
    write(&machine.top.path().join(PROFILE), half, 0o644);
    let ran = machine.run(&[true]).await;
    assert_eq!(ran.failure, None);
    assert!(ran.asked[0].contains("write "), "{}", ran.asked[0]);
    assert_eq!(machine.profile().as_deref(), Some(PROFILE_TEXT));
}

#[tokio::test]
async fn a_step_that_cannot_be_made_is_told() {
    let machine = Machine::new(&case("root writes and loads"));
    let folder = machine.top.path().join("etc/apparmor.d");
    std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
    let ran = machine.run(&[true]).await;
    let failure = ran.failure.unwrap();
    assert!(failure.starts_with("Could not write "), "{failure}");

    let machine = Machine::new(&case("root writes and loads"));
    std::fs::remove_file(machine.top.path().join("usr/sbin/apparmor_parser")).unwrap();
    let ran = machine.run(&[true]).await;
    assert_eq!(
        ran.failure.as_deref(),
        Some(
            "Could not load the AppArmor profile: apparmor_parser is in none of /usr/sbin, \
             /usr/bin, /sbin, /bin."
        )
    );
    assert!(ran.asked.is_empty());
    assert_eq!(machine.profile(), None);
}

#[test]
fn only_a_typed_yes_is_one() {
    for (typed, yes) in [
        ("", false),
        ("\n", false),
        ("n\n", false),
        ("yep\n", false),
        ("y\n", true),
        ("YES\n", true),
        ("y", true),
    ] {
        let mut out = Vec::new();
        assert_eq!(answered(&mut typed.as_bytes(), &mut out), yes, "{typed:?}");
        assert_eq!(out, b"Go on? [y/N] ");
    }
}

#[test]
fn the_command_to_run_as_root_finds_this_program_again() {
    let folder = tempfile::tempdir().unwrap();
    let bin = folder.path().join("bin");
    let executable = bin.join("talia");
    write(&executable, "", 0o755);
    let clock = SystemClock::default();
    let host = |path: String, executable: &Path| Host {
        linux: true,
        root: false,
        terminal: false,
        env: vec![("PATH".into(), path.into())],
        top: "/".into(),
        executable: executable.to_owned(),
        clock: &clock,
    };
    let on_path = bin.to_str().unwrap().to_owned();

    // By its name, which root's shell is given the user's PATH for.
    assert_eq!(
        host(on_path.clone(), &executable).root_command(&[]),
        "sudo env \"PATH=$PATH\" talia browser setup"
    );
    // By its whole path when the name would depend on the folder.
    assert_eq!(
        host(format!("{on_path}:."), &executable).root_command(&[]),
        format!(
            "sudo env \"PATH=$PATH\" {} browser setup",
            executable.display()
        )
    );
    // Not on the PATH, or another talia is.
    assert_eq!(
        host("/nowhere".to_owned(), &executable).root_command(&["--base-dir", "/a b"]),
        format!(
            "sudo {} browser setup --base-dir '/a b'",
            executable.display()
        )
    );
    assert_eq!(
        host(on_path, Path::new("/opt/talia")).root_command(&[]),
        "sudo /opt/talia browser setup"
    );
}
