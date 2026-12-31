//! A home with an installed talia, and a systemd that is a script.

use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use talia_prims::clock::Sleep;
use talia_prims::{Clock, SystemClock};
use talia_service::{Answer, Around, Command, Doing, Install, Link, Picked, Refused};
use tempfile::TempDir;
use tokio::sync::Notify;

/// Notes what it is asked. `state` is what it says of the unit; a start makes
/// it `next`, and puts `record` where the server would write its own. With a
/// unit that has the text of `bad` the server ends at once.
const SYSTEMCTL: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$*" >> "$here/calls"
if [ -e "$here/no-bus" ]; then echo "Failed to connect to bus: No medium found" >&2; exit 1; fi
if [ -e "$here/fail-$2" ]; then echo "it is too busy" >&2; exit 1; fi
if [ "$2 $3" = "show talia.service" ] && [ -s "$here/silent" ]; then
  # As often as there are signs in the file.
  left=$(sed 's/.//' "$here/silent"); echo "$left" > "$here/silent"
  if [ -n "$left" ]; then echo "Connection timed out" >&2; exit 1; fi
fi
case "$1 $2" in
  "show --property=Id,LoadState") cat "$here/remote"; exit ;;
  "show --property=MainPID") echo 7; exit ;;
  "show --property=OOMScoreAdjust") echo -900; exit ;;
esac
case "$2 $3" in
  "show --property=UnitPath") echo "UnitPath=$here/systemd/user.control /run/x $here/systemd/user" ;;
  "show talia.service") cat "$here/state" ;;
  "show talia-update.service") cat "$here/updater" ;;
  "restart talia.service")
    if [ -e "$here/at-restart" ]; then . "$here/at-restart"; fi
    if [ -e "$here/unstartable" ] && grep -q -f "$here/unstartable" "$(cat "$here/app")/VERSION"; then
      echo "ActiveState=failed" > "$here/state"; echo "it cannot be started" >&2; exit 1
    fi
    cp "$here/next" "$here/state"
    if [ -e "$here/silent-after-restart" ]; then cp "$here/silent-after-restart" "$here/silent"; fi
    if [ -e "$here/bad" ] && grep -q -f "$here/bad" "$here/systemd/user/talia.service"; then
      echo "SubState=auto-restart" > "$here/state"; exit 0
    fi
    if [ -e "$here/bad-version" ] && grep -q -f "$here/bad-version" "$(cat "$here/app")/VERSION"; then
      # As a version that copies the database, migrates it and fails.
      if [ -d "$here/migrated" ]; then
        state=$(dirname "$(cat "$here/record-at")")
        cp "$state/statev2.sqlite" "$state/statev2.sqlite.before-$(cat "$here/migrated/number")"
        if [ -e "$here/migrated/statev2.sqlite" ]; then
          cp "$here/migrated/statev2.sqlite" "$state/statev2.sqlite"
        fi
      fi
      if [ -e "$here/was-ready" ]; then cat "$here/was-ready" > "$(cat "$here/record-at")"; fi
      if [ -e "$here/last-ready" ]; then cp "$here/last-ready" "$(dirname "$(cat "$here/record-at")")"; fi
      echo "SubState=auto-restart" > "$here/state"; exit 0
    fi
    if [ -e "$here/mute-version" ] && grep -q -f "$here/mute-version" "$(cat "$here/app")/VERSION"; then
      # Runs, and never says that it is ready.
      rm -f "$(cat "$here/record-at")"; exit 0
    fi
    if [ -s "$here/record" ]; then
      unit="$here/systemd/user/talia.service"
      host=$(sed -n 's/.*"--host" "\([^"]*\)".*/\1/p' "$unit")
      lan=false
      if grep -q -e '"--lan=true"' "$unit"; then lan=true; host=0.0.0.0; fi
      sed "s/\"host\":\"[^\"]*\",\"privateNetworkOnly\":false/\"host\":\"$host\",\"privateNetworkOnly\":$lan/" \
        "$here/record" > "$(cat "$here/record-at")"
    fi ;;
  "stop talia.service" | "disable --now")
    if [ -e "$here/at-stop" ]; then . "$here/at-stop"; fi
    if [ -e "$here/ready-at-stop" ]; then mv "$here/ready-at-stop" "$(dirname "$(cat "$here/record-at")")/last-ready"; fi
    echo "ActiveState=inactive" > "$here/state" ;;
esac
"#;

/// Notes the id of the update that it should finish. The tests do that.
const SYSTEMD_RUN: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "systemd-run $*" >> "$here/calls"
if [ -e "$here/no-run" ]; then echo "it is too busy" >&2; exit 1; fi
while [ "$1" != -- ]; do shift; done
echo "ActiveState=active" > "$here/updater"
printf %s "$5" > "$here/handed.half"
mv "$here/handed.half" "$here/handed"
"#;

/// The same for launchd: the file `job` is what it has of the service.
const LAUNCHCTL: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$*" >> "$here/calls"
case "$1 $2 $3" in
  # The job that finishes an update, which the tests do.
  "print gui/1000/dev.talialabs.talia.update "*)
    if [ -e "$here/update-job" ]; then cat "$here/update-job"; exit; fi
    echo "Could not find service" >&2; exit 113 ;;
  "bootout gui/1000/dev.talialabs.talia.update "*)
    if [ -e "$here/update-job" ]; then rm "$here/update-job"; exit; fi
    echo "Boot-out failed: 3: No such process" >&2; exit 3 ;;
  "bootstrap gui/1000 "*/update.plist)
    printf 'x = {\n\tstate = running\n\truns = 1\n\tpid = 7\n}\n' > "$here/update-job"
    cp "$3" "$here/update.plist"
    sed -n '/finish-update/{n;s|.*<string>\(.*\)</string>.*|\1|p}' "$3" | { IFS= read -r id; printf %s "$id"; } > "$here/handed.half"
    mv "$here/handed.half" "$here/handed"; exit ;;
esac
case "$1" in
  print)
    if [ -e "$here/no-bus" ]; then echo "Could not find domain for user gui: 1000" >&2; exit 112; fi
    if [ "$2" = gui/1000 ]; then exit; fi
    if [ -e "$here/slow" ]; then
      # A server that takes its time: as many looks as there are signs in the file.
      left=$(sed 's/.//' "$here/slow"); echo "$left" > "$here/slow"
      if [ -z "$left" ]; then rm -f "$here/slow" "$here/job"; fi
    fi
    if [ -e "$here/job" ]; then cat "$here/job"; exit; fi
    echo "Could not find service \"$2\" in domain for user gui: 1000" >&2; exit 113 ;;
  print-disabled) if [ -e "$here/disabled" ]; then echo '    "dev.talialabs.talia.service" => disabled'; fi ;;
  enable) rm -f "$here/disabled" ;;
  bootout)
    if [ -e "$here/at-bootout" ]; then . "$here/at-bootout"; fi
    if [ -e "$here/slow-stop" ]; then
      mv "$here/slow-stop" "$here/slow"; echo "Boot-out failed: 36: Operation now in progress" >&2; exit 36
    fi
    rm "$here/job" ;;
  bootstrap)
    if [ -r /proc/$$/stat ]; then sed 's/.*) //' /proc/$$/stat > "$here/bootstrapper"; fi
    if [ -e "$here/job" ] || [ -e "$here/disabled" ]; then echo "Bootstrap failed: 5: Input/output error" >&2; exit 5; fi
    if [ -e "$here/at-bootstrap" ]; then . "$here/at-bootstrap"; fi
    if [ -s "$here/not-yet" ]; then
      left=$(sed 's/.//' "$here/not-yet"); printf %s "$left" > "$here/not-yet"
      echo "Bootstrap failed: 5: Input/output error" >&2; exit 5
    fi
    if [ -e "$here/bad" ] && grep -q -f "$here/bad" "$3"; then
      cp "$here/bad-job" "$here/job"; echo "it is broken" >> "$(cat "$here/output-at")"; exit 0
    fi
    {
      IFS= read -r first; echo "$first"
      printf '\tpath = %s\n\tprogram = %s\n' "$3" "$(sed -n 's|.*<string>\(.*/talia\)</string>.*|\1|p' "$3" | sed 1q)"
      cat
    } < "$here/next" > "$here/job"
    cp "$here/record" "$(cat "$here/record-at")" ;;
esac
"#;

/// Does it at once, as whoever runs the tests.
const SUDO: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo sudo >> "$here/calls"
if [ -e "$here/no-sudo" ]; then exit 1; fi
exec "$@"
"#;

/// Says nothing of the service, but what `journal` has.
const JOURNALCTL: &str = r#"#!/bin/sh
here=$(dirname "$0")
# Of a process that ended at once it knows only the name.
case "$*" in *" + SYSLOG_IDENTIFIER=talia _TRANSPORT=stdout "*) ;; *) exit ;; esac
if [ -e "$here/journal" ]; then cat "$here/journal"; fi
"#;

const LOGINCTL: &str = r#"#!/bin/sh
here=$(dirname "$0")
if [ "$1" = enable-linger ]; then
  if [ ! -e "$here/may-linger" ]; then echo "Could not enable linger: Access denied" >&2; exit 1; fi
  echo yes > "$here/linger"; rm -f "$here/no-bus"; exit
fi
echo "Linger=$(cat "$(dirname "$0")/linger")"
"#;

/// Nobody waits: what is looked at again is looked at at once, and nothing
/// takes too long.
struct Impatient(SystemClock);

impl Clock for Impatient {
    fn now_millis(&self) -> i64 {
        self.0.now_millis()
    }

    fn monotonic(&self) -> Duration {
        self.0.monotonic()
    }

    fn sleep(&self, duration: Duration) -> Sleep {
        // Between two tries of a download.
        let is_retry = [2, 4, 8].map(Duration::from_secs).contains(&duration);
        if duration < Duration::from_secs(1) || is_retry {
            Box::pin(std::future::ready(()))
        } else {
            Box::pin(std::future::pending())
        }
    }
}

thread_local! {
    /// Each test has a thread of its own.
    static TOLD: RefCell<String> = const { RefCell::new(String::new()) };
}

thread_local! {
    /// Told when somebody presses Ctrl+C.
    pub static CTRL_C: Arc<Notify> = Arc::default();
}

/// What was said while it was done, since the last look.
pub fn told() -> String {
    TOLD.take()
}

pub struct Machine {
    dir: TempDir,
    pub around: Around,
    pub port: u16,
    /// Keeps the port for this machine. Else the system gives it to another test that runs beside
    /// this one, and an update finds it taken.
    _held: Option<tokio::net::TcpSocket>,
}

/// A port that the system gives to nobody else while the socket is there. Who names it can listen
/// on it, as the socket itself never does. Only Linux allows that: elsewhere the port is let go of.
fn held_port() -> (u16, Option<tokio::net::TcpSocket>) {
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.set_reuseaddr(true).unwrap();
    socket.bind(([127, 0, 0, 1], 0).into()).unwrap();
    let port = socket.local_addr().unwrap().port();
    (port, cfg!(target_os = "linux").then_some(socket))
}

/// An account that does what it is asked, and notes it.
pub struct Account {
    /// Why it cannot end a link, and whether the wish for it is gone all the same.
    pub holds: Option<(&'static str, bool)>,
}

/// Where [`Account`] keeps that a machine is to be linked.
pub fn wish(base_dir: &Path) -> PathBuf {
    base_dir.join("wished")
}

impl Account {
    fn does<'a>(what: String, said: &str) -> Doing<'a, Result<String, String>> {
        TOLD.with_borrow_mut(|told| told.push_str(&format!("account: {what}\n")));
        let said = said.to_owned();
        Box::pin(std::future::ready(Ok(said)))
    }
}

impl Link for Account {
    fn want<'a>(&'a self, base_dir: &'a Path, headless: bool) -> Doing<'a, Result<(), String>> {
        std::fs::create_dir_all(base_dir).unwrap();
        std::fs::write(wish(base_dir), "").unwrap();
        let done = Self::does(format!("want, headless {headless}"), "");
        Box::pin(async { done.await.map(drop) })
    }

    fn arrive<'a>(&'a self, _: &'a Path) -> Doing<'a, Result<String, String>> {
        Self::does("arrive".to_owned(), "It can be reached.\n")
    }

    fn end<'a>(&'a self, base_dir: &'a Path) -> Doing<'a, Result<String, String>> {
        if self.holds.is_none_or(|(_, gone)| gone) {
            let _ = std::fs::remove_file(wish(base_dir));
        }
        let ended = Self::does("end".to_owned(), "It is no longer linked.\n");
        let holds = self.holds.map(|(why, _)| why.to_owned());
        Box::pin(async { holds.map_or(ended.await, Err) })
    }
}

/// The version beside a program, or that it is this test.
fn version_of(program: &Path) -> String {
    std::fs::read_to_string(program.with_file_name("VERSION"))
        .unwrap_or_else(|_| "what the tests are\nline two".to_owned())
}

impl Machine {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().join("home");
        let app = home.join(".local/share/talia-app");
        let bin = dir.path().join("bin");
        let (port, held) = held_port();
        for folder in [&app, &bin] {
            std::fs::create_dir_all(folder).unwrap();
        }
        std::fs::write(app.join("talia"), "").unwrap();
        std::fs::write(app.join("VERSION"), "talia 1111111").unwrap();
        for (name, script) in [
            ("systemctl", SYSTEMCTL),
            ("systemd-run", SYSTEMD_RUN),
            ("loginctl", LOGINCTL),
            ("journalctl", JOURNALCTL),
            ("launchctl", LAUNCHCTL),
            ("sudo", SUDO),
        ] {
            let program = bin.join(name);
            std::fs::write(&program, script).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // The scripts need a few programs, and no real `systemctl` may be found.
        for name in [
            "dirname", "cat", "cp", "mv", "rm", "sleep", "ps", "grep", "sed", "python3", "mkdir",
            "rmdir", "ln",
        ] {
            let real = [Path::new("/usr/bin"), Path::new("/bin")]
                .map(|folder| folder.join(name))
                .into_iter()
                .find(|program| program.exists())
                .unwrap();
            std::os::unix::fs::symlink(real, bin.join(name)).unwrap();
        }
        let machine = Self {
            around: Around {
                launchd: false,
                clock: Arc::new(Impatient(SystemClock::new())),
                since_boot: || Duration::from_secs(100),
                home,
                config_home: None,
                runtime_dir: None,
                uid: 1000,
                root: dir.path().join("root"),
                sudo: false,
                inside: false,
                by_hand: None,
                path: Some(bin.into()),
                shell: Some("/bin/bash".into()),
                zdotdir: None,
                variables: Vec::new(),
                proxy_by_option: false,
                version_of,
                connect: |_| None,
                link: Arc::new(Account { holds: None }),
                address: |host, port, _| match host {
                    "0.0.0.0" => format!("http://this-machine:{port}"),
                    host => format!("http://{host}:{port}"),
                },
                exposure: |host, _| (host != "127.0.0.1").then(|| "Warning: open\n".to_owned()),
                progress: |what| TOLD.with_borrow_mut(|told| told.push_str(&format!("{what}\n"))),
                ask: |_, _| Answer::Nobody,
                choose: |_, _| Picked::Nobody,
                patience: 40,
                machine: ("linux", "x86_64"),
                own: "what the tests are".to_owned(),
                program_file: None,
                write: |text| TOLD.with_borrow_mut(|told| told.push_str(text)),
                terminal: None,
                interrupted: || {
                    let pressed = CTRL_C.with(Arc::clone);
                    Box::pin(async move { pressed.notified().await })
                },
                // Nobody listens there, so that no test asks GitHub.
                stand_in: Some("http://127.0.0.1:9".to_owned()),
            },
            port,
            _held: held,
            dir,
        };
        machine.set("app", &app.display().to_string());
        machine.set("linger", "yes");
        machine.set("state", "ActiveState=inactive\n");
        machine.set("updater", "ActiveState=inactive\n");
        let own = std::process::id();
        machine.set(
            "next",
            &format!(
                "ActiveState=active\nSubState=running\nMainPID={own}\nUnitFileState=enabled\n\
                 ExecMainStartTimestamp=Tue 2026-12-22 19:00:00 UTC\n"
            ),
        );
        machine.set("record", &machine.record(own));
        let state = machine.base_dir().join("userdata");
        machine.set(
            "record-at",
            &state.join("server-runtime.json").display().to_string(),
        );
        std::fs::create_dir_all(state.join("logs")).unwrap();
        machine
    }

    pub fn mac() -> Self {
        let mut machine = Self::new();
        machine.around.launchd = true;
        let job = |state: &str| format!("gui/1000/x = {{\n\tstate = {state}\n\truns = 1\n");
        let own = std::process::id();
        machine.set("next", &format!("{}\tpid = {own}\n}}\n", job("running")));
        let bad = format!("{}\tlast exit code = 1\n}}\n", job("spawn scheduled"));
        machine.set("bad-job", &bad);
        let output = talia_service::output_file(&machine.base_dir());
        machine.set("output-at", &output.display().to_string());
        machine
    }

    pub fn plist(&self) -> PathBuf {
        let agents = self.home().join("Library/LaunchAgents");
        agents.join(format!("{}.plist", talia_service::LABEL))
    }

    pub fn home(&self) -> &Path {
        &self.around.home
    }

    pub fn base_dir(&self) -> PathBuf {
        self.home().join(".talia")
    }

    pub fn bin(&self) -> PathBuf {
        self.dir.path().join("bin")
    }

    pub fn units(&self) -> PathBuf {
        self.bin().join("systemd/user")
    }

    pub fn set(&self, name: &str, text: &str) {
        std::fs::write(self.bin().join(name), text).unwrap();
    }

    fn record(&self, pid: u32) -> String {
        let port = self.port;
        format!(
            r#"{{"version":1,"pid":{pid},"port":{port},"host":"127.0.0.1","privateNetworkOnly":false,"origin":"http://127.0.0.1:{port}","startedAt":"2026-12-22T19:00:00.000Z","ownerId":"x"}}"#
        )
    }

    pub fn leave_record(&self, pid: u32) {
        self.leave_record_on(pid, "127.0.0.1", false);
    }

    pub fn leave_record_on(&self, pid: u32, host: &str, lan: bool) {
        let record = self.record(pid).replace(
            r#""host":"127.0.0.1","privateNetworkOnly":false"#,
            &format!(r#""host":"{host}","privateNetworkOnly":{lan}"#),
        );
        let path = self.base_dir().join("userdata/server-runtime.json");
        std::fs::write(path, record).unwrap();
    }

    pub fn log(&self, lines: &[&str]) {
        let path = self.base_dir().join("userdata/logs/talia.log");
        std::fs::write(path, lines.join("\n") + "\n").unwrap();
    }

    pub fn unit(&self) -> Option<String> {
        std::fs::read_to_string(self.units().join("talia.service")).ok()
    }

    pub fn write_unit(&self, text: &str) {
        std::fs::create_dir_all(self.units()).unwrap();
        std::fs::write(self.units().join("talia.service"), text).unwrap();
    }

    pub fn calls(&self) -> Vec<String> {
        let calls = std::fs::read_to_string(self.bin().join("calls")).unwrap_or_default();
        calls.lines().map(str::to_owned).collect()
    }

    pub fn install(&self) -> Command {
        Command::Install(Install {
            base_dir: self.base_dir(),
            host: "127.0.0.1".to_owned(),
            lan: false,
            port: self.port,
            tailscale_serve: None,
            static_dir: None,
            log_level: None,
        })
    }

    pub async fn run(&self, command: Command) -> Result<String, Refused> {
        talia_service::run(command, &self.around).await
    }
}
