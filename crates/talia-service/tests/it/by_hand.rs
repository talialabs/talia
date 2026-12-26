//! An update of a server that somebody started by hand, or that talia's app
//! started over SSH (`by_hand.rs`). The servers here are real processes: a
//! version's `talia serve` says that it is ready and becomes a program that
//! only waits, from the version's own folder.

use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, Command as Program, Stdio};
use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;
use talia_prims::clock::Sleep;
use talia_prims::{Clock, SystemClock};
use talia_service::{Around, Command, TakeOver};
use talia_store::{HEAD, StateDir, last_migration};

use crate::fetch::{apps, machine_without_service, of_release};
use crate::machine::Machine;
use crate::update::{app, database, installed, package_with, state};

const LAUNCHER: &str = "abc123";

/// What waits for a process is a moment, and nothing takes too long.
struct Short(SystemClock);

impl Clock for Short {
    fn now_millis(&self) -> i64 {
        self.0.now_millis()
    }

    fn monotonic(&self) -> Duration {
        self.0.monotonic()
    }

    fn sleep(&self, duration: Duration) -> Sleep {
        match duration <= Duration::from_secs(2) {
            true => Box::pin(tokio::time::sleep(Duration::from_millis(20))),
            false => Box::pin(std::future::pending()),
        }
    }
}

/// The server of a version, which is ready at once.
pub const READY: &str = "sed \"s/PID/$$/\" \"$bin/record\" > \"$state/server-runtime.json\"\n\
                         exec \"$here/LICENSE\" 1000\n";

/// Makes the program of the version in `folder` one that does `serve` when it is
/// started as a server.
pub fn program(machine: &Machine, folder: &Path, migration: u32, serve: &str) {
    let text = format!(
        "#!/bin/sh\nhere=$(cd \"$(dirname \"$0\")\" && pwd -P)\nbin='{}'\nstate='{}'\n\
         case \"$1 $2\" in\n  '--version ') cat \"$here/VERSION\" ;;\n\
         'service last-migration') echo {migration} ;;\n\
         'service server-version') echo 0.1.17 ;;\n\
         'service finish-by-hand')\n    echo \"$3 $4\" > \"$bin/handed\"\n    left=3000\n    \
         while [ ! -e \"$bin/done\" ] && [ $left -gt 0 ]; do left=$((left - 1)); /bin/sleep 0.01; done ;;\n\
         'serve '*)\n    echo \"${{here##*/}} $PWD $*\" >> \"$bin/started\"\n{serve} ;;\n\
         *) echo 'talia service' ;;\nesac\n",
        machine.bin().display(),
        machine.base_dir().join("userdata").display(),
    );
    let file = folder.join("talia");
    std::fs::write(&file, text).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
    // A file of a package that nobody else needs here.
    let waits = folder.join("LICENSE");
    std::fs::copy("/bin/sleep", &waits).unwrap();
    std::fs::set_permissions(&waits, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// The process that serves the data now.
fn serving(machine: &Machine) -> Option<u32> {
    let path = machine.base_dir().join("userdata/server-runtime.json");
    let record: Value = serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()?;
    u32::try_from(record["pid"].as_u64()?).ok()
}

fn runs(pid: u32) -> bool {
    std::fs::read_link(format!("/proc/{pid}/exe")).is_ok()
}

/// The version that a process is of.
fn version(pid: u32) -> String {
    let program = std::fs::read_link(format!("/proc/{pid}/exe")).unwrap();
    let folder = program.parent().unwrap().file_name().unwrap();
    folder.to_str().unwrap().to_owned()
}

/// No server of a test outlives it.
pub struct There {
    pub machine: Machine,
    old: Child,
}

impl Drop for There {
    fn drop(&mut self) {
        let noted = std::fs::read_to_string(self.own().join("server.pid"));
        let noted = noted.ok().and_then(|pid| pid.trim().parse().ok());
        // Another process can have the number of one that ended.
        let is_version = |pid: &u32| {
            let program = std::fs::read_link(format!("/proc/{pid}/exe"));
            program.is_ok_and(|program| program.starts_with(self.machine.home()))
        };
        let pids = [serving(&self.machine), noted].into_iter().flatten();
        for pid in pids.filter(is_version) {
            let _ = Program::new("kill").arg(pid.to_string()).status();
        }
        let _ = self.old.kill();
        let _ = self.old.wait();
    }
}

/// It ends with the test, however that ends.
struct Ends(Child);

impl Drop for Ends {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

impl There {
    /// The server of release 0.1.0 runs, as the app's script has started it, and
    /// `talia update` has just installed 0.2.0, whose server does `serve`.
    pub async fn new(serve: &str) -> Self {
        let mut machine = machine_without_service();
        machine.around.clock = Arc::new(Short(SystemClock::new()));
        machine.around.patience = 500;
        let port = machine.port;
        machine.set(
            "record",
            &format!(
                r#"{{"version":1,"pid":PID,"port":{port},"host":"127.0.0.1","origin":"http://127.0.0.1:{port}","startedAt":"now","ownerId":"x"}}"#
            ),
        );
        let old = apps(&machine).join("1111111");
        program(&machine, &old, HEAD - 1, READY);
        database(&state(&machine), HEAD - 1).await;
        let base_dir = machine.base_dir();
        let started = Program::new(app(&machine).join("talia"))
            .arg("serve")
            .arg("--base-dir")
            .arg(&base_dir)
            .args(["--host", "127.0.0.1", "--no-browser"])
            .current_dir(machine.home())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let there = Self {
            machine,
            old: started,
        };
        for _ in 0..500 {
            let pid = there.old.id();
            if serving(&there.machine) == Some(pid) && version_is_seen(pid) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        std::fs::create_dir_all(there.own()).unwrap();
        there.note(there.old.id());
        there.install("2222222", "0.2.0", serve);
        there
    }

    /// As `talia update` leaves it.
    fn install(&self, commit: &str, release: &str, serve: &str) {
        let machine = &self.machine;
        let folder = apps(machine).join(commit);
        let _ = std::fs::remove_dir_all(&folder);
        of_release(&package_with(&folder, commit, HEAD), release);
        program(machine, &folder, HEAD, serve);
        std::fs::remove_file(app(machine)).unwrap();
        symlink(format!("talia-apps/{commit}"), app(machine)).unwrap();
    }

    fn own(&self) -> PathBuf {
        self.machine.base_dir().join("ssh-launch").join(LAUNCHER)
    }

    fn note(&self, pid: u32) {
        std::fs::write(self.own().join("server.pid"), format!("{pid}\n")).unwrap();
    }

    fn noted(&self) -> u32 {
        let note = std::fs::read_to_string(self.own().join("server.pid")).unwrap();
        note.trim().parse().unwrap()
    }

    /// What the app's script reads.
    fn result(&self) -> String {
        std::fs::read_to_string(self.own().join("update")).unwrap()
    }

    fn started(&self) -> Vec<String> {
        let lines = std::fs::read_to_string(self.machine.bin().join("started")).unwrap();
        lines.lines().map(str::to_owned).collect()
    }

    async fn take_over(&self, goal: &str, id: &str) -> Result<String, String> {
        self.take_over_from("1111111", goal, id).await
    }

    /// `installed` was that before `talia update`.
    async fn take_over_from(
        &self,
        installed: &str,
        goal: &str,
        id: &str,
    ) -> Result<String, String> {
        let ask = TakeOver {
            launcher: LAUNCHER.to_owned(),
            goal: goal.to_owned(),
            id: id.to_owned(),
            installed: installed.to_owned(),
        };
        let done = self.machine.run(Command::TakeOver(ask)).await;
        done.map_err(|why| why.to_string())
    }

    /// Nothing happened to the server that runs, and its version is installed.
    fn is_untouched(&self) -> bool {
        self.serves_on() && installed(&self.machine) == "1111111"
    }

    fn serves_on(&self) -> bool {
        serving(&self.machine) == Some(self.old.id())
            && runs(self.old.id())
            && self.started().len() == 1
    }

    /// The arguments of a server that is where the one before was.
    fn on_its_port(&self) -> String {
        format!(" --port 0 --port {}", self.machine.port)
    }

    /// The program of an update is killed when it has started the new server, and nobody looks
    /// after that one. Gives its process.
    async fn killed_on_the_way(&self) -> u32 {
        let started = async {
            while self.started().len() < 2 || self.noted() == self.old.id() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::select! {
            done = self.take_over("0.2.0", "this") => panic!("it is over: {done:?}"),
            () = started => {}
        }
        assert_eq!(self.journal()["status"], "installed");
        self.noted()
    }

    fn journal(&self) -> Value {
        let journal = self.machine.base_dir().join("userdata/self-update.json");
        serde_json::from_str(&std::fs::read_to_string(journal).unwrap()).unwrap()
    }

    /// As the app's script does at its next connection.
    async fn finish_left(&self) -> Result<String, String> {
        let base_dir = self.machine.base_dir();
        let done = self.machine.run(Command::FinishLeft { base_dir }).await;
        done.map_err(|why| why.to_string())
    }
}

/// It has become the program that waits.
fn version_is_seen(pid: u32) -> bool {
    std::fs::read_link(format!("/proc/{pid}/exe")).is_ok_and(|exe| exe.ends_with("LICENSE"))
}

/// A server that copies the database, migrates it and ends.
fn migrates_and_ends(migrated: &Path) -> String {
    format!(
        "copy=\"$state/statev2.sqlite.before-{}\"\n\
         [ -e \"$copy\" ] || cp \"$state/statev2.sqlite\" \"$copy\"\n\
         cp '{}' \"$state/statev2.sqlite\"\necho 'it is broken' >&2\nexit 1\n",
        HEAD - 1,
        migrated.display()
    )
}

#[tokio::test]
async fn a_server_that_the_app_started_is_replaced_by_the_installed_version() {
    let there = There::new(READY).await;
    let machine = &there.machine;
    let said = there.take_over("0.2.0", "this").await.unwrap();
    assert!(said.contains("updated and runs again"), "{said}");
    let now = serving(machine).unwrap();
    assert!(!runs(there.old.id()));
    assert_eq!(version(now), "2222222");
    // Removing the machine from the app stops the new one.
    assert_eq!(there.noted(), now);
    assert_eq!(there.result(), "this done\n");
    let started = there.started();
    let place = |commit: &str, port: &str| {
        format!(
            "{commit} {} serve --base-dir {} --host 127.0.0.1 --no-browser{port}",
            machine.home().canonicalize().unwrap().display(),
            machine.base_dir().display()
        )
    };
    // Its clients find it where it was, although it had taken any port.
    let last = place("2222222", &there.on_its_port());
    assert_eq!(started, [place("1111111", ""), last]);
    let userdata = machine.base_dir().join("userdata");
    assert!(!userdata.join("self-update.pid").exists());
    // The next server says so to the app, which knows the id.
    let journal = std::fs::read_to_string(userdata.join("self-update.json")).unwrap();
    let journal: Value = serde_json::from_str(&journal).unwrap();
    assert_eq!(journal["id"], "this");
    assert_eq!(journal["status"], "committed");

    // Asked again, there is nothing left to do.
    let said = there.take_over("0.2.0", "again").await.unwrap();
    assert_eq!(said, "talia 0.2.0 runs already.\n");
    assert_eq!(serving(machine), Some(now));
}

#[tokio::test]
async fn a_new_version_that_does_not_start_leaves_the_old_one_with_its_data() {
    let migrated = tempfile::tempdir().unwrap();
    let of_new = StateDir::new(migrated.path().to_owned());
    database(&of_new, HEAD).await;
    let there = There::new(&migrates_and_ends(&of_new.database())).await;
    let machine = &there.machine;
    let why = there.take_over("0.2.0", "this").await.unwrap_err();
    assert!(why.contains("does not start"), "{why}");
    assert!(why.ends_with("The version before runs again."), "{why}");
    assert_eq!(there.result(), format!("this failed\n{why}\n"));
    let now = serving(machine).unwrap();
    assert!(runs(now) && now != there.old.id());
    assert_eq!(version(now), "1111111");
    assert_eq!(installed(machine), "1111111");
    assert_eq!(there.noted(), now);
    assert_eq!(last_migration(&state(machine)).unwrap(), Some(HEAD - 1));
    let port = there.on_its_port();
    let started = there.started();
    assert!(started[1..].iter().all(|it| it.ends_with(&port)));
    assert!(started.last().unwrap().starts_with("1111111 "));

    // "Retry", with one that starts.
    there.install("3333333", "0.2.1", READY);
    there.take_over("0.2.0", "again").await.unwrap();
    assert_eq!(version(serving(machine).unwrap()), "3333333");
    assert_eq!(there.noted(), serving(machine).unwrap());
    assert_eq!(there.result(), "again done\n");
}

#[tokio::test]
async fn a_server_that_is_not_this_app_s_is_left_alone() {
    let there = There::new(READY).await;
    there.note(1);
    let why = there.take_over("0.2.0", "this").await.unwrap_err();
    assert!(why.contains("was not started by this app"), "{why}");
    assert!(there.is_untouched());
}

#[tokio::test]
async fn an_organisation_s_policy_is_kept_also_over_ssh() {
    let there = There::new(READY).await;
    let policy = there.machine.around.root.join("etc/t3code/policy.json");
    std::fs::create_dir_all(policy.parent().unwrap()).unwrap();
    std::fs::write(
        policy,
        r#"{"organization":"Acme","limits":{"updates":{"mode":"off"}}}"#,
    )
    .unwrap();
    let why = there.take_over("0.2.0", "this").await.unwrap_err();
    assert!(why.starts_with("Acme manages"), "{why}");
    assert!(there.is_untouched());
}

#[tokio::test]
async fn a_release_that_is_older_than_the_app_wants_is_not_run() {
    let there = There::new(READY).await;
    let why = there.take_over("0.3.0", "this").await.unwrap_err();
    assert!(
        why.starts_with("talia 0.3.0 is not among the releases yet"),
        "{why}"
    );
    assert!(there.is_untouched());
}

/// Without its port it still runs, somewhere.
#[tokio::test]
async fn a_port_that_somebody_took_meanwhile_does_not_stop_it() {
    let there = There::new(READY).await;
    let _taken = std::net::TcpListener::bind(("127.0.0.1", there.machine.port)).unwrap();
    there.take_over("0.2.0", "this").await.unwrap();
    let started = there.started();
    assert!(started[1].ends_with(" --no-browser"), "{}", started[1]);
}

/// Whatever goes wrong before the server is stopped: what `talia update` has installed would
/// start by itself some day, with nobody to look after it.
#[tokio::test]
async fn an_update_that_cannot_begin_leaves_nothing_behind() {
    let there = There::new(READY).await;
    let new = apps(&there.machine).join("2222222");
    let userdata = there.machine.base_dir().join("userdata");
    let refused = async |what: &str| {
        there.install("2222222", "0.2.0", READY);
        match what {
            "does not run" => std::fs::write(new.join("talia"), "#!/bin/sh\nexit 3\n").unwrap(),
            "is older than your data" => program(&there.machine, &new, HEAD - 2, READY),
            // The number of this program cannot be written.
            "self-update.pid" => std::fs::create_dir(userdata.join(what)).unwrap(),
            // Nor what it is at.
            _ => {
                std::fs::remove_dir(userdata.join("self-update.pid")).unwrap();
                std::fs::create_dir_all(userdata.join(what).join("x")).unwrap();
            }
        }
        let why = there.take_over("0.2.0", "this").await.unwrap_err();
        assert!(why.contains(what), "{what}: {why}");
        assert!(why.ends_with(" Nothing was changed."), "{what}: {why}");
        assert_eq!(why.matches("Nothing was changed.").count(), 1, "{why}");
        assert!(there.is_untouched(), "{what}");
    };
    refused("does not run").await;
    refused("is older than your data").await;
    refused("self-update.pid").await;
    refused("self-update.json").await;
}

#[tokio::test]
async fn what_somebody_had_installed_before_the_press_stays() {
    let there = There::new(READY).await;
    let machine = &there.machine;
    // Nothing newer was found.
    let refused = there.take_over_from("2222222", "0.3.0", "this").await;
    assert!(refused.unwrap_err().ends_with(" Nothing was changed."));
    assert!(there.serves_on());
    assert_eq!(installed(machine), "2222222");
    // Something was, and it does not run.
    there.install("3333333", "0.3.0", READY);
    let new = apps(machine).join("3333333/talia");
    std::fs::write(new, "#!/bin/sh\nexit 3\n").unwrap();
    let refused = there.take_over_from("2222222", "0.3.0", "this").await;
    assert!(refused.unwrap_err().ends_with(" Nothing was changed."));
    assert!(there.serves_on());
    assert_eq!(installed(machine), "2222222");
    // It cannot be put back, and that is said.
    there.install("3333333", "0.3.0", READY);
    let refused = there.take_over_from("4444444", "0.4.0", "this").await;
    let why = refused.unwrap_err();
    assert!(why.contains("talia 0.3.0 is installed there now"), "{why}");
    assert!(!why.contains("Nothing was changed"), "{why}");
    // It is enough for what the app wants.
    there
        .take_over_from("3333333", "0.3.0", "this")
        .await
        .unwrap();
    assert_eq!(version(serving(machine).unwrap()), "3333333");
}

#[tokio::test]
async fn an_update_waits_for_the_one_before_it() {
    let there = There::new(READY).await;
    let lock = there.machine.base_dir().join("userdata/self-update.lock");
    let lock = std::fs::File::create(lock).unwrap();
    lock.lock().unwrap();
    let other = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(there.serves_on());
        assert_eq!(installed(&there.machine), "2222222");
        drop(lock);
    };
    let (done, ()) = tokio::join!(there.take_over("0.2.0", "this"), other);
    done.unwrap();
}

/// The new server does not start, and nobody was there to see it.
#[tokio::test]
async fn an_update_whose_program_was_killed_still_goes_back() {
    let migrated = tempfile::tempdir().unwrap();
    let of_new = StateDir::new(migrated.path().to_owned());
    database(&of_new, HEAD).await;
    let serve = format!(
        "while [ ! -e \"$bin/go\" ]; do /bin/sleep 0.01; done\n{}",
        migrates_and_ends(&of_new.database())
    );
    let there = There::new(&serve).await;
    let machine = &there.machine;
    let left = there.killed_on_the_way().await;
    machine.set("go", "");
    while runs(left) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(last_migration(&state(machine)).unwrap(), Some(HEAD));
    there.finish_left().await.unwrap();
    let now = serving(machine).unwrap();
    assert_eq!(version(now), "1111111");
    assert_eq!(installed(machine), "1111111");
    assert_eq!(there.noted(), now);
    assert_eq!(last_migration(&state(machine)).unwrap(), Some(HEAD - 1));
    assert_eq!(there.journal()["status"], "rolled-back");
    // Once is enough.
    let said = there.finish_left().await.unwrap();
    assert_eq!(said, "There is nothing to finish.\n");
}

/// A server that is not ready, and that is called with what it was started with: a shell of its
/// own that only waits. The folder is written as a `HOME` that ends in a slash makes it.
const STARTS: &str = "cp /bin/sh \"$here/LICENSE\"\n\
                      exec \"$here/LICENSE\" -c 'while :; do /bin/sleep 0.1; done' \"$1\" \"$2\" \\\n\
                      \"${3%/*}//${3##*/}\" --no-browser\n";

/// It changes the database, for example. A second server would want the same data.
/// The record is still that of the one before, which ended and whose parent, this test, has not
/// asked: as in a container whose first process never does.
#[tokio::test]
async fn a_new_server_that_is_still_starting_is_looked_after_and_not_started_again() {
    let there = There::new(STARTS).await;
    let left = there.killed_on_the_way().await;
    while !version_is_seen(left) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // It listens already, on a port that somebody chose.
    let _its = std::net::TcpListener::bind(("127.0.0.1", there.machine.port)).unwrap();
    let mut journal = there.journal();
    journal["byHand"]["start"]["hasPort"] = true.into();
    let file = there.machine.base_dir().join("userdata/self-update.json");
    std::fs::write(file, journal.to_string()).unwrap();
    let ready = async {
        tokio::time::sleep(Duration::from_millis(200)).await;
        there.machine.leave_record(left);
    };
    let (done, ()) = tokio::join!(there.finish_left(), ready);
    done.unwrap();
    assert_eq!(there.journal()["status"], "committed");
    assert_eq!(there.noted(), left);
    assert_eq!(there.started().len(), 2);
}

/// The machine was started again meanwhile, and the number is that of a talia with other data.
#[tokio::test]
async fn another_talia_is_not_taken_for_the_one_that_was_started() {
    let there = There::new(&format!(
        "[ -e \"$bin/go\" ] || exec /bin/sleep 1000\n{READY}"
    ))
    .await;
    let machine = &there.machine;
    let left = there.killed_on_the_way().await;
    let ended = Program::new("kill").arg(left.to_string()).status();
    assert!(ended.unwrap().success());
    let shell = apps(machine).join("1111111/other");
    std::fs::copy("/bin/sh", &shell).unwrap();
    // The beginning of its folder's name is the same.
    let other = Program::new(&shell)
        .args(["-c", "while :; do /bin/sleep 0.1; done", "serve"])
        .arg("--base-dir")
        .arg(machine.home().join(".talia-2"))
        .spawn()
        .unwrap();
    let mut other = Ends(other);
    there.note(other.0.id());
    machine.set("go", "");
    there.finish_left().await.unwrap();
    assert!(other.0.try_wait().unwrap().is_none(), "it was ended");
    let now = serving(machine).unwrap();
    assert_eq!(version(now), "2222222");
    assert_eq!(there.noted(), now);
    assert_eq!(there.journal()["status"], "committed");
}

/// Going back would take away what was written since.
#[tokio::test]
async fn nobody_goes_back_behind_a_server_that_was_used() {
    let there = There::new("exec \"$here/LICENSE\" 1000\n").await;
    let left = there.killed_on_the_way().await;
    let ready = there.machine.base_dir().join("userdata/last-ready");
    std::fs::write(ready, "later").unwrap();
    let ended = Program::new("kill").arg(left.to_string()).status();
    assert!(ended.unwrap().success());
    let said = there.finish_left().await.unwrap();
    assert!(said.contains("ended before it was done"), "{said}");
    assert_eq!(there.journal()["status"], "failed");
    assert_eq!(installed(&there.machine), "2222222");
    assert_eq!(there.started().len(), 2);
}

#[tokio::test]
async fn a_machine_that_is_removed_meanwhile_gets_no_server_again() {
    let there = There::new(READY).await;
    // As the app's script stops it, while the new one starts.
    let serve = format!("rm '{}'\n{READY}", there.own().join("server.pid").display());
    program(
        &there.machine,
        &apps(&there.machine).join("2222222"),
        HEAD,
        &serve,
    );
    let _ = there.take_over("0.2.0", "this").await;
    assert!(!runs(serving(&there.machine).unwrap()));
    assert!(!there.own().join("server.pid").exists());
}

/// What the kernel says of a process that is left to itself: the parent, the
/// terminal and the group are what matters.
pub fn seen(around: &Around, pid: u32, parent: u32, terminal: u32, group: &str) {
    let folder = around.root.join(format!("proc/{pid}"));
    let of_parent = around.root.join(format!("proc/{parent}"));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(&of_parent).unwrap();
    std::fs::write(
        folder.join("stat"),
        format!("{pid} (a ) name) S {parent} 9 9 {terminal} -1 4194304"),
    )
    .unwrap();
    std::fs::write(folder.join("cgroup"), format!("0::{group}\n")).unwrap();
    let name = if parent == 1 { "systemd\n" } else { "bash\n" };
    std::fs::write(of_parent.join("comm"), name).unwrap();
}

/// The server that the journal names, for one that a feature under test has
/// written for this process.
pub fn is_of(there: &There) -> Around {
    let path = there.machine.base_dir().join("userdata/self-update.json");
    let journal = std::fs::read_to_string(&path).unwrap();
    let mut journal: Value = serde_json::from_str(&journal).unwrap();
    journal["byHand"]["pid"] = there.old.id().into();
    std::fs::write(path, journal.to_string()).unwrap();
    there.machine.around.clone()
}
