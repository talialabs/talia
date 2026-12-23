//! Against upstream's own setup on made-up machines
//! (`tests/oracle/browser-setup.mjs`). A machine here is a temporary folder
//! whose programs are scripts that note how they were called: nothing of the
//! real one is asked or changed.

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

impl Machine {
    fn new(scenario: &Value) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let top = folder.path();
        let shown = top.to_str().unwrap();
        let log = format!("{shown}/log");
        let text = |name: &str| scenario[name].as_str();
        let on = |name: &str| scenario[name].as_bool().unwrap();
        let program = |name: &str, body: String| {
            let file = top.join("usr/bin").join(name);
            write(
                &file,
                &format!("#!/bin/sh\necho \"{name} $*\" >>'{log}'\n{body}"),
                0o755,
            );
        };

        write(
            &top.join(USERNS_RESTRICTION),
            text("userns").unwrap(),
            0o644,
        );
        std::fs::create_dir_all(top.join("etc/apparmor.d")).unwrap();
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
            "fc-match",
            format!("[ -e '{shown}/font' ] && printf %s /usr/share/fonts/sans.ttf\ntrue\n"),
        );
        program(
            "apparmor_parser",
            format!("case \"apparmor_parser $*\" in '{fails}'*) exit 100;; esac\n"),
        );
        if on("apt") {
            program(
                "apt-get",
                format!("case \"apt-get $*\" in '{fails}'*) exit 100;; esac\n{gained}"),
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
            "apt-cache",
            format!(
                "[ \"$LC_ALL\" = C ] && field=Candidate: || field='Candidat :'\nshift\n\
                 for p in \"$@\"; do\n\
                 case \" {offered} \" in *\" $p \"*) v=1.0;; *) v='(none)';; esac\n\
                 printf '%s:\\n  %s %s\\n' \"$p\" \"$field\" \"$v\"\ndone\n"
            ),
        );
        program(
            "getent",
            format!("echo 'me:x:1000:1000::{shown}/home/me:/bin/sh'\n"),
        );
        let listed = text("ldd").unwrap_or_default();
        program("ldd", format!("printf '%s' '{listed}'\n"));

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
            write(
                &browser,
                &format!("#!/bin/sh\necho \"<browser> $*\" >>'{log}'\n{answer}"),
                0o755,
            );
        }

        let mut env = vec![(OsString::from("PATH"), top.join("usr/bin").into_os_string())];
        let mut set = |name: &str, value: String| env.push((name.into(), value.into()));
        if let Some(user) = text("sudoUser") {
            set("SUDO_USER", user.to_owned());
            // `sudo` from root names root, which this test cannot become.
            if user != "root" {
                set("SUDO_UID", rustix::process::getuid().as_raw().to_string());
                set("SUDO_GID", rustix::process::getgid().as_raw().to_string());
            }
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

    fn host(&self) -> Host<'_> {
        Host {
            linux: self.scenario["platform"] == "linux",
            root: self.scenario["root"].as_bool().unwrap(),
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
            sudo_base_dir(&host).await.unwrap()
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
        assert_eq!(ran.commands, strings(&upstream["commands"]), "{name}");
        assert_eq!(
            ran.failure.as_deref(),
            upstream["failure"].as_str(),
            "{name}"
        );
        assert_eq!(
            machine.profile().as_deref(),
            upstream["profile"].as_str(),
            "{name}"
        );
        // Whatever changes the machine was listed first, as it was run.
        let changing =
            |line: &&String| line.starts_with("apparmor_parser ") || line.starts_with("apt-get ");
        for command in ran.commands.iter().filter(changing) {
            let listed = |list: &String| list.lines().any(|line| line == format!("  {command}"));
            assert!(ran.asked.iter().any(listed), "{name}: {command}");
        }
        if !case["scenario"]["root"].as_bool().unwrap() {
            assert!(ran.asked.is_empty(), "{name}");
        }
    }
}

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
    assert!(listed.contains("  apparmor_parser -r /etc/apparmor.d/talia-chrome-headless-shell\n"));
    assert!(listed.contains("  apt-get update\n"), "{listed}");

    // Yes to the lists, no to the install.
    let machine = Machine::new(&case("root, everything"));
    let ran = machine.run(&[true]).await;
    assert_eq!(ran.failure.as_deref(), Some("Nothing was installed."));
    assert_eq!(changes(&ran), 2);
    assert_eq!(ran.asked.len(), 2);
    assert!(ran.asked[1].contains("  apt-get install -y --no-install-recommends libnss3 "));
    assert!(ran.asked[1].contains("  apt-get install -y --no-install-recommends fontconfig "));
}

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

/// The browser lies in the user's own folder, so root does not run it.
#[tokio::test]
async fn under_sudo_the_browser_runs_as_whoever_called() {
    let mut machine = Machine::new(&case("root installs"));
    for (name, value) in &mut machine.env {
        // A user this test cannot become: the program must then not start.
        if name == "SUDO_UID" {
            *value = "1".into();
        }
    }
    let ran = machine.run(&[true, true]).await;
    assert!(
        !ran.commands
            .iter()
            .any(|line| line.starts_with("<browser>")),
        "{:?}",
        ran.commands
    );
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
