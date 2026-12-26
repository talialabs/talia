//! `talia triage` beside what upstream's `t3 triage` did with the same
//! scripted agents (`tests/oracle/triage.mjs`). The agents are shell scripts in
//! a temporary folder that is the only thing on `PATH`.

use std::collections::HashMap;
use std::io::{Cursor, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use talia_prims::{ManualClock, SystemRandom, Uuids};
use tokio::io::{AsyncBufReadExt as _, BufReader};

use super::*;
use crate::change::LocalError;
use crate::commands;
use crate::spec::Read;

fn recorded() -> Value {
    serde_json::from_str(include_str!("../../tests/fixtures/triage.json")).unwrap()
}

/// talia's words for upstream's.
fn ours(text: &str) -> String {
    text.replace("T3 Code", "talia").replace("t3 ", "talia ")
}

#[derive(Clone, Default)]
struct Shared(Arc<Mutex<Vec<u8>>>);

impl Shared {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl Write for Shared {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A temporary home, `bin` and data folder.
struct Machine {
    _folder: tempfile::TempDir,
    root: PathBuf,
}

impl Machine {
    fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path().canonicalize().unwrap();
        std::fs::create_dir(root.join("bin")).unwrap();
        std::fs::create_dir(root.join("home")).unwrap();
        Self {
            _folder: folder,
            root,
        }
    }

    /// A program that writes down where and with what it was started.
    fn agent(&self, name: &str, mode: u32, ends: &str) {
        let script = format!(
            "#!/bin/sh\n{{ pwd; printf '%s\\n' \"${{0##*/}}\" \"$@\"; }} >\"$HOME/started\"\n{ends}\n"
        );
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(self.root.join("bin").join(name))
            .unwrap();
        file.write_all(script.as_bytes()).unwrap();
    }

    fn around(&self) -> Around {
        let clock: Arc<ManualClock> = Arc::new(ManualClock::at(1_767_323_045_060));
        Around {
            cwd: self.root.clone(),
            home: Some(self.root.join("home")),
            env: talia_kernel::Env {
                clock: clock.clone(),
                uuids: Arc::new(Uuids::new(Arc::new(SystemRandom), clock)),
            },
            random: Arc::new(SystemRandom),
            data_dir: Box::new(|named| Ok(PathBuf::from(named.unwrap()))),
            address: Box::new(|_, _, _| String::new()),
            names: Box::new(|text, _| text.to_owned()),
            thread: None,
            local: Box::new(|_| Box::pin(async { Err(LocalError::Failed(String::new())) })),
            data: Box::new(|_| Box::pin(async { Err(LocalError::Failed(String::new())) })),
        }
    }

    fn base(&self) -> PathBuf {
        self.root.join("base")
    }

    /// Runs `talia triage <args>`: the exit code, what it said and what it
    /// complained.
    async fn triage(
        &self,
        args: &[String],
        more: &[(&str, &str)],
        input: Option<&str>,
    ) -> (u8, String, String) {
        self.triage_on(args, more, input, None).await
    }

    /// [`Self::triage`] with a terminal the agent is started on.
    async fn triage_on(
        &self,
        args: &[String],
        more: &[(&str, &str)],
        input: Option<&str>,
        tty: Option<OwnedFd>,
    ) -> (u8, String, String) {
        let mut variables = HashMap::from([
            ("PATH".into(), self.root.join("bin").into_os_string()),
            ("HOME".into(), self.root.join("home").into_os_string()),
        ]);
        variables.extend(
            more.iter()
                .map(|(name, value)| ((*name).into(), (*value).into())),
        );
        let out = Shared::default();
        let terminal = Terminal {
            variables,
            input: input.map(|text| {
                Box::new(Cursor::new(text.to_owned().into_bytes())) as Box<dyn BufRead + Send>
            }),
            out: Box::new(out.clone()),
            tty,
        };
        let mut words = vec!["triage".to_owned()];
        words.extend_from_slice(args);
        words.extend(["--base-dir".to_owned(), self.base().display().to_string()]);
        let Read::Run(line) = crate::spec::read("talia", &commands::ROOT, &words) else {
            panic!("{words:?}");
        };
        let ran = triage(&line, &self.around(), terminal).await;
        let (code, complaint) = match ran {
            Ok(()) => (0, String::new()),
            Err(Failure { message, code }) if message.is_empty() => (code, message),
            Err(Failure { message, code }) => (code, format!("{message}\n")),
        };
        (code, self.normalize(&out.text()), complaint)
    }

    fn session(&self) -> PathBuf {
        let sessions = self.base().join("userdata/triage");
        let mut entries = std::fs::read_dir(sessions).unwrap();
        entries.next().unwrap().unwrap().path()
    }

    fn normalize(&self, text: &str) -> String {
        let session = self.session();
        let session = session.file_name().unwrap().to_str().unwrap();
        text.replace(self.root.to_str().unwrap(), "<TOP>")
            .replace(session, "<session>")
    }

    fn started(&self) -> Option<String> {
        let started = std::fs::read_to_string(self.root.join("home/started")).ok();
        started.map(|text| self.normalize(&text))
    }
}

fn words(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .map(|word| word.as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn it_starts_what_upstream_starts_and_says_what_upstream_says() {
    let runs = recorded()["runs"].clone();
    let runs = runs.as_array().unwrap();
    assert_eq!(runs.len(), 17);
    for run in runs {
        let name = run["name"].as_str().unwrap();
        let machine = Machine::new();
        for (agent, how) in run["agents"].as_object().unwrap() {
            let ends = match how["signal"].as_str() {
                Some(signal) => format!("kill -{signal} $$"),
                None => format!("exit {}", how["code"].as_u64().unwrap_or(0)),
            };
            let mode = u32::try_from(how["mode"].as_u64().unwrap_or(0o755)).unwrap();
            machine.agent(agent, mode, &ends);
        }
        let more: Vec<(&str, &str)> = run["env"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(key, value)| (key.as_str(), value.as_str().unwrap()))
            .collect();
        let (code, said, complaint) = machine.triage(&words(&run["args"]), &more, None).await;
        assert_eq!(u64::from(code), run["code"].as_u64().unwrap(), "{name}");
        assert_eq!(said, ours(run["stdout"].as_str().unwrap()), "{name}");
        assert_eq!(complaint, ours(run["stderr"].as_str().unwrap()), "{name}");
        assert_eq!(
            machine.started(),
            run["started"].as_str().map(ours),
            "{name}"
        );
    }
}

#[tokio::test]
async fn the_files_say_that_a_terminal_started_the_session() {
    let machine = Machine::new();
    machine.triage(&[], &[], None).await;
    let session = machine.session();
    assert_eq!(
        session,
        machine
            .base()
            .join("userdata/triage/2026-01-02T03-04-05-060Z")
    );
    let context = std::fs::read_to_string(session.join("context.md")).unwrap();
    for line in [
        "Generated by `talia triage` at 2026-01-02T03:04:05.060Z.",
        "- Triage CLI version: talia, not from a package (the `talia` that ran this command; the bug may have happened on another build)",
        "- CLI launched as: talia triage",
    ] {
        assert!(context.lines().any(|found| found == line), "{context}");
    }
    assert!(!context.contains("runs inside"), "{context}");
    assert!(!context.contains("## Source"), "{context}");
    let playbook = std::fs::read_to_string(session.join("triage-playbook.md")).unwrap();
    assert!(
        playbook.contains("started this session with `talia triage`"),
        "{playbook}"
    );
    let mode = std::fs::metadata(machine.base().join("userdata")).unwrap();
    assert_eq!(
        std::os::unix::fs::PermissionsExt::mode(&mode.permissions()) & 0o777,
        0o700
    );
}

#[tokio::test]
async fn the_server_is_described_as_upstream_describes_it() {
    let servers = recorded()["servers"].clone();
    let servers = servers.as_array().unwrap();
    assert_eq!(servers.len(), 10);
    for server in servers {
        let folder = tempfile::tempdir().unwrap();
        if let Some(file) = server["file"].as_str() {
            std::fs::write(folder.path().join("server-runtime.json"), file).unwrap();
        }
        // Upstream has its own version there; talia's `serverVersion` is the
        // web app's, so it names its build.
        let expected = server["line"]
            .as_str()
            .unwrap()
            .replace("version not recorded", "talia build not recorded")
            .replace("version 1.2.3", "talia build not recorded");
        assert_eq!(
            format!("- Server process: {}", describe_server(folder.path())),
            expected,
            "{}",
            server["file"]
        );
    }
}

#[test]
fn a_server_is_named_by_its_build_and_never_by_the_web_apps_version() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("server-runtime.json");
    let record = |more: &str| {
        format!(
            "{{\"version\":1,\"pid\":1,\"port\":1,\"origin\":\"o\",\"startedAt\":\"t\",\"serverVersion\":\"0.1.17\"{more}}}"
        )
    };
    for (more, line) in [
        (
            ",\"taliaCommit\":\"abc1234\"",
            "running (pid 1, o, talia abc1234)",
        ),
        ("", "running (pid 1, o, talia build not recorded)"),
    ] {
        std::fs::write(&file, record(more)).unwrap();
        assert_eq!(describe_server(folder.path()), line);
    }
}

#[tokio::test]
async fn the_menu_reads_what_upstreams_reads() {
    let menus = recorded()["menus"].clone();
    let menus = menus.as_array().unwrap();
    assert_eq!(menus.len(), 8);
    let agents: Vec<&Agent> = AGENTS.iter().collect();
    let mut stop = Stop::watch().unwrap();
    for menu in menus {
        let typed: String = words(&menu["answers"])
            .iter()
            .map(|answer| format!("{answer}\n"))
            .collect();
        let out = Shared::default();
        let mut writer: Box<dyn Write + Send> = Box::new(out.clone());
        let picked = pick(
            &agents,
            Box::new(Cursor::new(typed.into_bytes())),
            &mut writer,
            &mut stop,
        )
        .await
        .unwrap();
        assert_eq!(
            picked.map(|place| agents[place].id),
            menu["picked"].as_str(),
            "{}",
            menu["answers"]
        );
        assert_eq!(out.text(), menu["said"].as_str().unwrap());
    }
}

#[tokio::test]
async fn the_agent_a_person_picks_is_started() {
    let machine = Machine::new();
    for agent in ["claude", "codex", "agy"] {
        machine.agent(agent, 0o755, "exit 0");
    }
    let (code, said, _) = machine.triage(&[], &[], Some("9\n2\n")).await;
    assert_eq!(code, 0);
    let menu = "Run triage with:\n  [1] Claude Code\n  [2] Codex\n  [3] Antigravity\n> ".repeat(2);
    assert_eq!(
        said,
        format!("{menu}Starting Codex. It will ask what went wrong.\n\n")
    );
    assert!(machine.started().unwrap().contains("\ncodex\n"));
}

#[tokio::test]
async fn an_input_that_ends_starts_nothing() {
    let machine = Machine::new();
    for agent in ["claude", "codex"] {
        machine.agent(agent, 0o755, "exit 0");
    }
    let (code, said, _) = machine.triage(&[], &[], Some("")).await;
    assert_eq!(code, 0);
    assert!(said.ends_with("> \r\n\nNo agent started.\n"), "{said:?}");
    assert_eq!(machine.started(), None);
}

#[tokio::test]
async fn a_program_that_cannot_start_is_said() {
    let machine = Machine::new();
    let program = machine.root.join("bin/claude");
    std::fs::write(&program, "#!/nowhere\n").unwrap();
    std::fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let (code, _, complaint) = machine.triage(&[], &[], None).await;
    assert_eq!(code, 1);
    assert_eq!(
        complaint,
        format!("Could not start `{}`.\n", program.display())
    );
}

#[tokio::test]
async fn an_agent_that_will_not_end_is_killed() {
    let mut child = Command::new("/bin/sh")
        .args(["-c", "trap '' TERM; echo ready; exec sleep 1000"])
        .stdout(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut said = BufReader::new(child.stdout.take().unwrap()).lines();
    assert_eq!(said.next_line().await.unwrap().as_deref(), Some("ready"));
    end(&mut child, Duration::from_millis(50)).await;
    let status = child.try_wait().unwrap().expect("it is over");
    assert_eq!(status.code(), None, "{status}");
}

/// The lines of a `--help` that name the values a flag takes.
fn choices(help: &str) -> Vec<&str> {
    help.lines()
        .filter_map(|line| line.split_once(" (choices: ").map(|(_, rest)| rest))
        .collect()
}

#[test]
fn the_help_is_upstreams() {
    let help = recorded()["help"].clone();
    let help = help.as_array().unwrap();
    assert_eq!(help.len(), 5);
    for command in help {
        let mut typed = words(&command["words"]);
        let name = typed.join(" ");
        typed.push("--help".to_owned());
        let Read::Help(talia) = crate::spec::read("talia", &commands::ROOT, &typed) else {
            panic!("{name}");
        };
        let upstream = command["text"].as_str().unwrap();
        if name != "triage" && name != "app" {
            // Their other words are talia's own.
            assert_eq!(choices(&talia), choices(upstream), "{name}");
            continue;
        }
        let upstream =
            ours(upstream).replace(" (equivalent to T3CODE_HOME).", ". Default: ~/.talia.");
        assert_eq!(talia, upstream, "{name}");
    }
}

#[test]
fn a_flag_where_a_value_belongs_is_refused_as_upstream_refuses_it() {
    let refused = recorded()["refused"].clone();
    let refused = refused.as_array().unwrap();
    assert_eq!(refused.len(), 5);
    for case in refused {
        let mut typed = vec!["triage".to_owned()];
        typed.extend(words(&case["args"]));
        let Read::Wrong { error, .. } = crate::spec::read("talia", &commands::ROOT, &typed) else {
            panic!("{typed:?}");
        };
        assert_eq!(error, case["error"].as_str().unwrap(), "{typed:?}");
    }
}

/// The terminal's settings, on a pseudo-terminal that controls the process. A
/// test runner gives none, and only a process of its own can take one.
#[cfg(target_os = "linux")]
mod terminal {

    use rustix::fs::{Mode, OFlags};
    use rustix::pty::OpenptFlags;
    use rustix::termios::LocalModes;

    use super::*;

    const ALONE: &str = "TALIA_TEST_OWN_TERMINAL";
    /// What an agent in raw mode does, and a note that it did.
    const RAW: &str =
        "PATH=/usr/bin:/bin; stty raw -echo </dev/tty; stty -a </dev/tty >\"$HOME/raw\"";

    fn as_it_was(tty: &OwnedFd) -> bool {
        let modes = tcgetattr(tty).unwrap().local_modes;
        modes.contains(LocalModes::ICANON | LocalModes::ECHO | LocalModes::ISIG)
    }

    fn was_raw(machine: &Machine) {
        let raw = std::fs::read_to_string(machine.root.join("home/raw")).unwrap();
        for mode in ["-icanon", "-echo ", "-isig"] {
            assert!(raw.contains(mode), "{mode}: {raw}");
        }
    }

    /// The agent is killed, as by the kernel when memory runs out.
    async fn crashed(tty: &OwnedFd) {
        let machine = Machine::new();
        machine.agent("claude", 0o755, &format!("{RAW}; kill -KILL $$"));
        let copy = tty.try_clone().unwrap();
        let (code, said, _) = machine.triage_on(&[], &[], None, Some(copy)).await;
        assert_eq!(code, 1, "{said}");
        was_raw(&machine);
        assert!(as_it_was(tty));
    }

    /// This command is told to end while the agent will not.
    async fn told_to_end(tty: &OwnedFd) {
        let machine = Machine::new();
        let script = format!("trap '' TERM; {RAW}; kill -USR1 $PPID; exec sleep 1000");
        let mut command = Command::new("/bin/sh");
        command
            .args(["-c", &script])
            .env("HOME", machine.root.join("home"))
            .kill_on_drop(true);
        let mut stop = Stop::of(
            SignalKind::user_defined1(),
            SignalKind::user_defined2(),
            SignalKind::user_defined2(),
        )
        .unwrap();
        let grace = Duration::from_millis(50);
        let fd = Some(tty.as_fd());
        let ended = attend(&mut command, Path::new("sh"), fd, &mut stop, grace).await;
        assert_eq!(ended.map_err(|failure| failure.code).err(), Some(130));
        was_raw(&machine);
        assert!(as_it_was(tty));
    }

    #[test]
    fn the_terminal_is_given_back_after_an_agent_that_left_it_raw() {
        if std::env::var_os(ALONE).is_none() {
            let (_, module) = module_path!().split_once("::").unwrap();
            let name =
                format!("{module}::the_terminal_is_given_back_after_an_agent_that_left_it_raw");
            let ran = std::process::Command::new(std::env::current_exe().unwrap())
                .args([&name, "--exact", "--nocapture"])
                .env(ALONE, "1")
                .output()
                .unwrap();
            let said = String::from_utf8_lossy(&ran.stdout);
            let complained = String::from_utf8_lossy(&ran.stderr);
            assert!(
                ran.status.success() && said.contains("1 passed"),
                "{said}\n{complained}"
            );
            return;
        }
        rustix::process::setsid().unwrap();
        let master = rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        rustix::pty::grantpt(&master).unwrap();
        rustix::pty::unlockpt(&master).unwrap();
        let name = rustix::pty::ptsname(&master, Vec::new()).unwrap();
        let flags = OFlags::RDWR | OFlags::NOCTTY;
        let tty = rustix::fs::open(&name, flags, Mode::empty()).unwrap();
        rustix::process::ioctl_tiocsctty(&tty).unwrap();
        // Closing it would hang up on this process.
        std::mem::forget(master);
        assert!(as_it_was(&tty));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            crashed(&tty).await;
            told_to_end(&tty).await;
        });
    }
}

#[test]
fn a_folder_of_another_name_is_not_on_path() {
    let variables = Variables::from([("PATH".into(), "".into())]);
    assert_eq!(find("sh", &variables, Path::new("/bin")), None);
    let variables = Variables::from([("PATH".into(), ":/nowhere".into())]);
    assert_eq!(
        find("sh", &variables, Path::new("/bin")),
        Some(PathBuf::from("/bin/sh"))
    );
}
