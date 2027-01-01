//! "Add environment" over SSH, in the window, with the client tests' scripted `ssh` and a server
//! of this checkout for the other machine.

use std::cell::Cell;
use std::os::unix::fs::PermissionsExt as _;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use rune::{Env, Key, KeyEvent, Runtime};
use serde_json::json;
use talia_native::app::settings::Page;
use talia_native::app::ssh_many::How;
use talia_native::app::{App, Screen};
use talia_native::{SIZE, host_with};
use talia_native_client::access::Ask;
use talia_native_client::connection::State as Connection;
use talia_native_client::ssh::{Options, Saved, over_ssh};
use talia_native_client::{Action, Store};
use talia_native_testing::{PATIENCE, server_program};

use crate::held_keys::has_the_keyboard;
use crate::keychain::Keychain;
use crate::server::{now, until};
use crate::threads::wait_out_a_double_click;
use crate::{FRAME, enter};

const PASSWORD: &str = "me@devbox's password: ";
const ANSWER: &str = "a-password-of-the-test";
const HOST_KEY: &str = "The authenticity of host 'devbox' can't be established.\n\
    ED25519 key fingerprint is SHA256:of-the-test.\n\
    Are you sure you want to continue connecting (yes/no/[fingerprint])? ";

thread_local! {
    /// How far this test's clock has been moved on.
    static LATER: Cell<i64> = const { Cell::new(0) };
    /// The time at which this test's clock stands still.
    static STANDS: Cell<Option<i64>> = const { Cell::new(None) };
}

fn clock() -> i64 {
    STANDS.get().unwrap_or_else(now) + LATER.get()
}

/// The question on the screen has stood long enough to be agreed to.
fn read_it(runtime: &mut Runtime<App>) {
    LATER.set(LATER.get() + 1000);
    runtime.frame(FRAME);
}

/// The scripted `ssh`, the other machine's home folder and this one's.
pub(crate) struct Machines {
    folder: tempfile::TempDir,
}

impl Machines {
    pub(crate) fn new() -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let at = folder.path();
        for part in ["there/.local/share/talia-app", "here/.ssh", "temp"] {
            std::fs::create_dir_all(at.join(part)).expect("a folder");
        }
        std::fs::write(at.join("here/.ssh/config"), "Host devbox\n  User me\n")
            .expect("the settings");
        let ssh = at.join("ssh");
        std::fs::write(&ssh, include_str!("../../../client/tests/it/fake_ssh.py"))
            .expect("the script");
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).expect("a program");
        let talia = at.join("there/.local/share/talia-app/talia");
        std::os::unix::fs::symlink(server_program(), talia).expect("a link");
        let machines = Self { folder };
        machines.asks(&[[PASSWORD, ANSWER]]);
        machines
    }

    /// What `ssh` asks, in turn, and the answer each wants.
    pub(crate) fn asks(&self, asks: &[[&str; 2]]) {
        let at = self.folder.path();
        let scenario = json!({ "home": at.join("there"), "asks": asks });
        std::fs::write(at.join("scenario.json"), scenario.to_string()).expect("the scenario");
    }

    /// From now on no connection gets there, for this reason.
    pub(crate) fn fails(&self, words: &str) {
        let at = self.folder.path();
        let scenario = json!({ "home": at.join("there"), "says": words });
        std::fs::write(at.join("scenario.json"), scenario.to_string()).expect("the scenario");
    }

    /// From now on a connection that is begun neither gets there nor fails.
    pub(crate) fn hangs(&self) {
        let at = self.folder.path();
        let _ = std::fs::remove_file(at.join("goes-on"));
        let scenario = json!({ "home": at.join("there"), "hangs": true });
        std::fs::write(at.join("scenario.json"), scenario.to_string()).expect("the scenario");
    }

    /// One that hangs goes on: it gets there, or fails for this reason if it was begun with one.
    pub(crate) fn goes_on(&self) {
        std::fs::write(self.folder.path().join("goes-on"), "").expect("the word");
    }

    /// As [`Self::hangs`], and then it does not get there.
    pub(crate) fn hangs_and_fails(&self, words: &str) {
        let at = self.folder.path();
        let scenario = json!({ "home": at.join("there"), "hangs": true, "says": words });
        std::fs::write(at.join("scenario.json"), scenario.to_string()).expect("the scenario");
    }

    /// A second machine, `box2`, which asks nothing either. `says`: why it is not reached.
    pub(crate) fn beside(&self, says: Option<&str>) {
        let at = self.folder.path();
        let talia = at.join("there2/.local/share/talia-app/talia");
        if !talia.exists() {
            std::fs::create_dir_all(talia.parent().expect("a folder")).expect("a folder");
            std::os::unix::fs::symlink(server_program(), talia).expect("a link");
        }
        let scenario = json!({
            "home": at.join("there"),
            "homes": { "box2": at.join("there2") },
            "says_of": { "box2": says },
        });
        std::fs::write(at.join("scenario.json"), scenario.to_string()).expect("the scenario");
    }

    pub(crate) fn store(&self) -> Store {
        Store::new(self.folder.path().join("store"))
    }

    pub(crate) fn log(&self) -> String {
        let file = self.folder.path().join("store/connections.log");
        std::fs::read_to_string(file).expect("the log")
    }

    /// Ends the signed-in connection from outside, as a network that went does.
    pub(crate) fn break_off(&self) {
        let master = std::fs::read_to_string(self.folder.path().join("master")).expect("a master");
        let ended = std::process::Command::new("kill")
            .arg(master)
            .status()
            .expect("kill");
        assert!(ended.success());
    }

    /// Nothing gets through the connection any more, and its `ssh` does not notice. `new`: only what
    /// is open already still does. `late`: that has one more message. `none`: all gets through again.
    pub(crate) fn goes_silent(&self, which: &str) {
        let at = self.folder.path();
        let master = std::fs::read_to_string(at.join("master")).expect("a master");
        // Whole under its name at once.
        std::fs::write(at.join("silent.part"), format!("{which} {master}")).expect("a file");
        std::fs::rename(at.join("silent.part"), at.join("silent")).expect("its name");
    }

    /// Whether the last signed-in connection is still there.
    fn is_signed_in(&self) -> bool {
        let master = std::fs::read_to_string(self.folder.path().join("master")).expect("a master");
        let ps = std::process::Command::new("ps")
            .args(["-o", "stat=", "-p", &master])
            .output()
            .expect("ps");
        let state = String::from_utf8_lossy(&ps.stdout).trim().to_owned();
        !state.is_empty() && !state.starts_with('Z')
    }

    /// How often a connection was begun.
    pub(crate) fn sign_ins(&self) -> usize {
        let calls = std::fs::read_to_string(self.folder.path().join("calls")).expect("calls");
        calls.lines().filter(|call| call.contains("\"-M\"")).count()
    }

    pub(crate) fn there(&self) -> std::path::PathBuf {
        self.folder.path().join("there")
    }

    pub(crate) fn open(&self, store: &Store) -> Runtime<App> {
        self.open_at(store, clock)
    }

    pub(crate) fn open_at(&self, store: &Store, clock: fn() -> i64) -> Runtime<App> {
        let host = host_with(store.clone(), clock);
        let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
        self.leads(&mut runtime.state);
        runtime.frame(FRAME);
        runtime
    }

    /// The app finds the scripted `ssh` and its settings.
    fn leads(&self, app: &mut App) {
        let at = self.folder.path();
        app.ssh.options = Options {
            ssh: at.join("ssh"),
            config: None,
            temp: at.join("temp"),
            patience: PATIENCE,
        };
        app.ssh.home = Some(at.join("here"));
    }

    /// A scene, from which a machine can be reached. Its time goes on with `double_press::wait`.
    fn beside_scene(&self, name: &str) -> Runtime<App> {
        crate::still::forget();
        let mut runtime = crate::scene_timed(name, crate::goes_on);
        self.leads(&mut runtime.state);
        runtime
    }

    /// The server there ends, and nothing else.
    pub(crate) fn stop_server(&self) {
        let pid = self.serving().expect("a server there").to_string();
        let ended = std::process::Command::new("kill").arg(pid).status();
        assert!(ended.expect("kill").success());
    }

    /// The server there is gone from one moment to the next, as one that crashed or that the system
    /// ended for want of memory.
    pub(crate) fn crash_server(&self) {
        let pid = self.serving().expect("a server there").to_string();
        let ended = std::process::Command::new("kill")
            .args(["-9", &pid])
            .status();
        assert!(ended.expect("kill").success());
    }

    /// The program there does this instead, from its next start on.
    pub(crate) fn breaks_program(&self, script: &str) {
        let talia = self.there().join(".local/share/talia-app/talia");
        std::fs::remove_file(&talia).expect("the link");
        std::fs::write(&talia, script).expect("the program");
        std::fs::set_permissions(&talia, std::fs::Permissions::from_mode(0o755))
            .expect("a program");
    }

    /// The next server there starts only once the file `goes` is there. The number of its process is
    /// in the file `begun` until then. It gives up after a minute.
    pub(crate) fn holds_starts(&self) {
        self.breaks_program(&format!(
            "#!/bin/sh\ncd '{}' || exit 1\necho $$ >begun.part\nmv begun.part begun\nleft=600\n\
             while [ ! -e goes ] && [ $left -gt 0 ]; do sleep 0.1; left=$((left - 1)); done\n\
             [ -e goes ] && exec '{}' \"$@\"\n",
            self.there().display(),
            server_program().display(),
        ));
    }

    /// The server is started there by somebody else, as by its service.
    pub(crate) fn serves_again(&self) -> std::process::Child {
        let there = self.there();
        let mut server = std::process::Command::new(server_program());
        server.args(["serve", "--host", "127.0.0.1", "--no-browser", "--base-dir"]);
        server.arg(there.join(".talia")).current_dir(&there);
        server.env_clear().env("HOME", &there);
        server.env("PATH", "/usr/bin:/bin");
        server.env("GIT_CONFIG_NOSYSTEM", "1");
        server.env("GIT_ALLOW_PROTOCOL", "file:ssh");
        server.env("TALIA_AGENT_SCOPES", "");
        let null = std::process::Stdio::null;
        server.stdin(null()).stdout(null()).stderr(null());
        server.spawn().expect("a server")
    }

    /// The program there is talia again.
    pub(crate) fn mends_program(&self) {
        let talia = self.there().join(".local/share/talia-app/talia");
        std::fs::remove_file(&talia).expect("the program");
        std::os::unix::fs::symlink(server_program(), talia).expect("a link");
    }

    pub(crate) fn serving(&self) -> Option<u32> {
        self.serving_in("there")
    }

    fn serving_in(&self, home: &str) -> Option<u32> {
        let base = self.folder.path().join(home).join(".talia");
        talia_native_client::first_run::record(&base).map(|record| record.pid)
    }

    /// A second machine, `box2` and also `box2-lan`, with a password of its own.
    fn second(&self, password: &str) {
        let at = self.folder.path();
        std::fs::create_dir_all(at.join("there2/.local/share/talia-app")).expect("a folder");
        let talia = at.join("there2/.local/share/talia-app/talia");
        std::os::unix::fs::symlink(server_program(), talia).expect("a link");
        let scenario = json!({
            "home": at.join("there"),
            "homes": { "box2": at.join("there2"), "box2-lan": at.join("there2") },
            "asks": [[PASSWORD, ANSWER]],
            "asks_of": {
                "box2": [["me@box2's password: ", password]],
                "box2-lan": [["me@box2-lan's password: ", password]],
            },
        });
        std::fs::write(at.join("scenario.json"), scenario.to_string()).expect("the scenario");
    }
}

/// No server of a test outlives it.
impl Drop for Machines {
    fn drop(&mut self) {
        let servers = [self.serving(), self.serving_in("there2")];
        for pid in servers.into_iter().flatten() {
            let _ = std::process::Command::new("kill")
                .arg(pid.to_string())
                .status();
        }
    }
}

pub(crate) fn asked(runtime: &Runtime<App>) -> bool {
    runtime.state.ssh.asked().is_some()
}

pub(crate) fn connected(runtime: &Runtime<App>) -> bool {
    let main = runtime.state.main();
    main.is_some_and(|main| matches!(main.view.connection, Connection::Connected { .. }))
}

/// A machine added by its password and shown: its id.
pub(crate) fn added(runtime: &mut Runtime<App>) -> String {
    ask(runtime);
    answer(runtime);
    until(runtime, "the machine's screen", connected);
    runtime.state.machines.current.clone().expect("shown")
}

/// Opens the form, picks the suggested host and waits for the password's question.
fn ask(runtime: &mut Runtime<App>) {
    runtime.click("ssh-open");
    runtime.frame(FRAME);
    runtime.click("ssh-host:devbox");
    until(runtime, "the question", asked);
}

/// The key of the field of the question on the screen.
fn field(runtime: &Runtime<App>) -> String {
    let (question, _) = runtime.state.ssh.asked().expect("asked");
    format!("ssh-answer:{}", question.question.id)
}

pub(crate) fn answer(runtime: &mut Runtime<App>) {
    runtime.frame(FRAME);
    let field = field(runtime);
    runtime.click(&field);
    enter(runtime, ANSWER);
    crate::settle(runtime);
    assert!(!asked(runtime), "the answer was not taken");
}

#[test]
fn a_machine_is_added_connected_again_after_a_restart_and_removed() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = machines.open(&store);
    ask(&mut runtime);

    // Nothing typed is no answer.
    runtime.frame(FRAME);
    let empty = field(&runtime);
    runtime.click(&empty);
    runtime.key(KeyEvent::from(Key::Enter));
    assert!(asked(&runtime));

    answer(&mut runtime);
    until(&mut runtime, "the machine's screen", connected);
    let id = runtime.state.machines.current.clone().expect("shown");
    assert_eq!(runtime.state.ssh.name(&id).as_deref(), Some("SSH · devbox"));
    until(&mut runtime, "it saved", |runtime| {
        runtime
            .state
            .machines
            .known
            .iter()
            .any(|one| one.environment_id == id)
    });
    let known = store.machines();
    assert!(over_ssh(&known[0].origin), "{}", known[0].origin);
    assert!(Saved::read(&store).machines.contains_key(&id));
    for file in ["store/ssh.json", "calls"] {
        let text = std::fs::read_to_string(machines.folder.path().join(file)).expect(file);
        assert!(!text.contains(ANSWER), "{file} has the password");
    }

    // Started again, it signs in again, and the screen that waited is connected.
    drop(runtime);
    let mut runtime = machines.open(&store);
    until(&mut runtime, "the question again", asked);
    answer(&mut runtime);
    until(&mut runtime, "the connection", connected);

    let pid = machines.serving().expect("a server there");
    runtime.update(|app, tx| app.remove_machine(&id, tx));
    until(&mut runtime, "the server there stopped", |_| {
        machines.serving() != Some(pid)
    });
    assert!(Saved::read(&store).machines.is_empty());
    assert!(store.machines().is_empty());
}

#[test]
fn a_question_given_up_adds_nothing_and_is_not_asked_again_by_itself() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = machines.open(&store);
    ask(&mut runtime);
    runtime.frame(FRAME);
    runtime.click("ssh-cancel");
    runtime.frame(FRAME);
    assert!(!asked(&runtime) && !runtime.state.ssh.adding());
    assert!(store.machines().is_empty());
    assert!(Saved::read(&store).machines.is_empty());
    // The form is still there, to try again.
    assert!(runtime.find("ssh-add").is_some());
}

/// "Pair again" of a machine that is reached over SSH says what to do, with its form filled in.
#[test]
fn pairing_an_ssh_machine_again_fills_in_how_it_is_reached() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = machines.open(&store);
    let id = added(&mut runtime);
    runtime.update(|app, tx| app.pair_machine_again(&id, tx));
    crate::settle(&mut runtime);
    let form = runtime.state.ssh.form.as_ref().expect("the form");
    assert_eq!(form.host.text.to_string(), "devbox");
    let said = runtime.state.machines.said().unwrap_or_default();
    assert!(
        said.contains("press \u{201c}Add environment\u{201d}"),
        "{said}"
    );
}

#[test]
fn a_broken_connection_is_signed_in_again() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = machines.open(&store);
    ask(&mut runtime);
    answer(&mut runtime);
    until(&mut runtime, "the machine's screen", connected);
    let id = runtime.state.machines.current.clone().expect("shown");
    let pid = machines.serving().expect("a server there");

    machines.break_off();
    until(&mut runtime, "the question again", asked);
    assert!(!runtime.state.ssh.linked(&id));
    until(&mut runtime, "the screen to notice", |runtime| {
        !connected(runtime)
    });
    answer(&mut runtime);
    until(&mut runtime, "the connection", connected);
    assert!(runtime.state.ssh.linked(&id));
    // The server there went on by itself.
    assert_eq!(machines.serving(), Some(pid));
}

/// Upstream stops the server there. Here only the connection ends: its agents may be at work.
#[test]
fn switched_off_only_the_connection_ends_and_on_it_is_signed_in_again() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = machines.open(&store);
    let id = added(&mut runtime);
    let pid = machines.serving().expect("a server there");
    let off = |runtime: &Runtime<App>| {
        let app = &runtime.state;
        app.is_switched_off(&id) && !app.ssh.linked(&id) && app.main().is_none()
    };
    runtime.update(|app, tx| app.press_switch(&id, tx));
    until(&mut runtime, "it is off", off);
    until(&mut runtime, "the end of the connection", |_| {
        !machines.is_signed_in()
    });
    assert_eq!(machines.serving(), Some(pid));
    assert!(Saved::read(&store).machines.contains_key(&id));

    // Started again nothing signs in, and nothing is asked.
    drop(runtime);
    let before = machines.sign_ins();
    let mut runtime = machines.open(&store);
    crate::connect::some_frames(&mut runtime);
    assert!(off(&runtime) && !asked(&runtime));
    assert_eq!(machines.sign_ins(), before);

    // Who switches it on and types nothing else answers without a click.
    runtime.click(&format!("switch-on:{id}"));
    until(&mut runtime, "the question", asked);
    runtime.frame(FRAME);
    enter(&mut runtime, ANSWER);
    crate::settle(&mut runtime);
    assert!(!asked(&runtime), "the answer was not taken");
    until(&mut runtime, "the connection", connected);
    assert_eq!(machines.serving(), Some(pid));
}

#[test]
fn an_unknown_host_is_shown_and_trusted_only_by_its_button() {
    let machines = Machines::new();
    machines.asks(&[[HOST_KEY, "yes"], [PASSWORD, ANSWER]]);
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = machines.open(&store);
    ask(&mut runtime);
    let (question, _) = runtime.state.ssh.asked().expect("asked");
    let id = question.question.id;
    assert!(question.question.words.contains("SHA256:of-the-test"));

    // A Return that was on its way when the question came is not for it.
    runtime.frame(FRAME);
    runtime.key(KeyEvent::from(Key::Enter));
    crate::settle(&mut runtime);
    assert!(asked(&runtime) && runtime.state.ssh.adding());
    // Nor does one trust anything later: the keyboard is on "Cancel", which it presses.
    wait_out_a_double_click(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    crate::settle(&mut runtime);
    assert!(!asked(&runtime) && !runtime.state.ssh.adding());
    assert!(Saved::read(&store).machines.is_empty());

    // The host's name is still in the form. The time stands still until the press that comes at once.
    STANDS.set(Some(now()));
    runtime.click("ssh-add");
    until(&mut runtime, "the question again", asked);
    let (question, _) = runtime.state.ssh.asked().expect("asked");
    // After a "yes" the script would have gone on to the password, and signed in.
    assert!(question.question.words.contains("SHA256:of-the-test"));
    assert!(!machines.folder.path().join("master").exists());
    assert_ne!(question.question.id, id);
    let id = question.question.id;

    // A press at once is nobody's who has read it.
    runtime.frame(FRAME);
    runtime.click(&format!("ssh-yes:{id}"));
    assert!(asked(&runtime));
    STANDS.set(None);
    read_it(&mut runtime);
    wait_out_a_double_click(&mut runtime);
    runtime.click(&format!("ssh-yes:{id}"));
    until(&mut runtime, "the password's question", asked);
    // A second press of the same button is not the next question's answer.
    runtime.frame(FRAME);
    assert!(runtime.find(format!("ssh-yes:{id}").as_str()).is_none());
    answer(&mut runtime);
    until(&mut runtime, "the machine's screen", connected);
}

#[test]
fn paired_again_by_its_own_address_the_server_is_not_stopped() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = machines.open(&store);
    let id = added(&mut runtime);
    let base = machines.folder.path().join("there/.talia");
    let record = talia_native_client::first_run::record(&base).expect("a server");
    let printed = std::process::Command::new(server_program())
        .args(["pair", "--base-dir"])
        .arg(&base)
        .env("HOME", machines.folder.path().join("there"))
        .output()
        .expect("a code");
    let printed = String::from_utf8_lossy(&printed.stdout).into_owned();
    let token = printed
        .lines()
        .find_map(|line| line.strip_prefix("Token: "))
        .expect("a token");
    let link = format!("http://127.0.0.1:{}/pair#token={token}", record.port);

    runtime.frame(FRAME);
    crate::machines::pair_another(&mut runtime);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "the question", |runtime| {
        runtime.find("replace-confirm").is_some()
    });
    let started = std::time::Instant::now();
    while !Saved::read(&store).machines.is_empty() {
        assert!(started.elapsed() < PATIENCE, "the question is not answered");
        // A press in the first moment is not taken for an answer.
        runtime.frame(FRAME);
        runtime.click("replace-confirm");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    until(&mut runtime, "the direct connection", connected);
    assert!(!runtime.state.ssh.linked(&id));
    assert!(!over_ssh(&store.machines()[0].origin));
    // Watched for a while: nothing tells it to stop, and it runs.
    let started = std::time::Instant::now();
    while started.elapsed() < std::time::Duration::from_secs(2) {
        crate::settle(&mut runtime);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let calls = std::fs::read_to_string(machines.folder.path().join("calls")).expect("calls");
    assert!(!calls.contains(" stop\\"), "{calls}");
    assert_eq!(machines.serving(), Some(record.pid));
}

#[test]
fn removed_while_not_signed_in_the_person_is_told_that_its_server_runs() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = machines.open(&store);
    let id = added(&mut runtime);
    let pid = machines.serving().expect("a server there");
    machines.break_off();
    until(&mut runtime, "the question again", asked);
    runtime.frame(FRAME);
    runtime.click("ssh-cancel");
    runtime.update(|app, tx| app.remove_machine(&id, tx));
    let started = std::time::Instant::now();
    while !(runtime.state.machines.said()).is_some_and(|words| words.contains("may still run")) {
        assert!(started.elapsed() < PATIENCE, "nothing is said");
        crate::settle(&mut runtime);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(machines.serving(), Some(pid));
}

#[test]
fn another_server_at_the_saved_name_is_not_signed_in_to() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = machines.open(&store);
    let id = added(&mut runtime);
    drop(runtime);
    // Its data is gone: what starts there now is another server.
    let pid = machines.serving().expect("a server there");
    let ended = std::process::Command::new("kill")
        .arg(pid.to_string())
        .status();
    assert!(ended.expect("kill").success());
    let base = machines.folder.path().join("there/.talia");
    let mut runtime = machines.open(&store);
    until(&mut runtime, "it to end", |_| machines.serving().is_none());
    std::fs::remove_dir_all(&base).expect("removed");
    until(&mut runtime, "the question", asked);
    answer(&mut runtime);
    until(&mut runtime, "the refusal", |runtime| {
        let trouble = runtime.state.ssh.trouble(&id);
        trouble.is_some_and(|words| words.contains("another talia server"))
    });
    assert!(!runtime.state.ssh.linked(&id));
    assert_eq!(runtime.state.ssh.next_try(&id), None);
}

/// A question that comes by itself does not take what somebody types elsewhere.
#[test]
fn a_question_after_a_break_does_not_take_the_keys() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = machines.open(&store);
    let id = added(&mut runtime);
    // Typing in a field of the window: the address of another server.
    runtime.frame(FRAME);
    crate::machines::pair_another(&mut runtime);
    runtime.click("link");
    runtime.frame(FRAME);
    machines.break_off();
    until(&mut runtime, "the question again", asked);
    runtime.frame(FRAME);
    runtime.key(KeyEvent::from(Key::Text("x".to_owned())));
    crate::settle(&mut runtime);
    let (question, _) = runtime.state.ssh.asked().expect("asked");
    assert_eq!(question.answer.text.to_string(), "");
    let Screen::Pairing(pairing) = &runtime.state.screen else {
        panic!("another screen");
    };
    assert_eq!(pairing.link.text.to_string(), "x");
    // Its field takes what is typed once it is clicked.
    answer(&mut runtime);
    until(&mut runtime, "the connection", |runtime| {
        runtime.state.ssh.linked(&id)
    });
}

/// The form is filled in, the keyboard is in the field of another server's address, where `words` are,
/// and the connection is asked for.
fn asked_for_from_another_field(runtime: &mut Runtime<App>, words: &str) {
    runtime.click("ssh-open");
    runtime.frame(FRAME);
    runtime.click("ssh-host");
    types(runtime, "devbox");
    runtime.click("link");
    types(runtime, words);
    runtime.update(|app, _| app.ssh_add());
    crate::settle(runtime);
}

fn types(runtime: &mut Runtime<App>, words: &str) {
    for letter in words.chars() {
        runtime.key(KeyEvent::from(Key::Text(letter.to_string())));
    }
    crate::settle(runtime);
}

/// What stands in the field of the address, and in that of the question.
fn written(runtime: &Runtime<App>) -> (String, Option<String>) {
    let Screen::Pairing(pairing) = &runtime.state.screen else {
        panic!("another screen");
    };
    let asked = runtime.state.ssh.asked();
    let answer = asked.map(|(one, _)| one.answer.text.to_string());
    (pairing.link.text.to_string(), answer)
}

/// Nobody has to click who has typed nothing since the press, wherever the keyboard is; and it goes
/// back there.
#[test]
fn a_question_that_was_asked_for_takes_the_keyboard_from_a_field_and_gives_it_back() {
    let machines = Machines::new();
    machines.asks(&[[HOST_KEY, "yes"], [PASSWORD, ANSWER]]);
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = machines.open(&store);
    asked_for_from_another_field(&mut runtime, "tide");
    until(&mut runtime, "the question", asked);
    crate::settle(&mut runtime);
    let (question, _) = runtime.state.ssh.asked().expect("asked");
    assert!(!question.quiet);
    assert!(has_the_keyboard(&runtime, "ssh-cancel"));
    // Given up: what was written stays, and is gone on with.
    wait_out_a_double_click(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    crate::settle(&mut runtime);
    assert!(!asked(&runtime));
    types(&mut runtime, "s");
    assert_eq!(written(&runtime), ("tides".to_owned(), None));

    // The same for a password, which is typed without a click.
    machines.asks(&[[PASSWORD, ANSWER]]);
    runtime.update(|app, _| app.ssh_add());
    until(&mut runtime, "the password's question", asked);
    crate::settle(&mut runtime);
    types(&mut runtime, "a");
    let both = ("tides".to_owned(), Some("a".to_owned()));
    assert_eq!(written(&runtime), both);
    runtime.key(KeyEvent::from(Key::Backspace));
    enter(&mut runtime, ANSWER);
    // A key is heard with the next frame.
    runtime.frame(FRAME);
    assert!(!asked(&runtime), "the answer was not taken");
    until(&mut runtime, "the machine's screen", connected);
}

/// The field is switched off while the connection is made, and is gone on with where that fails.
#[test]
fn after_a_sign_in_that_failed_the_host_is_typed_on() {
    let machines = Machines::new();
    machines.fails("ssh: connect to host devbox port 22: Connection refused\n");
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = machines.open(&store);
    runtime.click("ssh-open");
    runtime.frame(FRAME);
    runtime.click("ssh-host");
    enter(&mut runtime, "devbox");
    runtime.frame(FRAME);
    assert!(runtime.state.ssh.adding());
    until(&mut runtime, "its end", |runtime| {
        !runtime.state.ssh.adding()
    });
    types(&mut runtime, "2");
    let form = runtime.state.ssh.form.as_ref().expect("the form");
    assert!(form.problem.is_some());
    assert_eq!(form.host.text.to_string(), "devbox2");
}

/// The form of `store`, whose connection to a host that was typed hangs, and is refused once it goes on.
fn refused_later(machines: &Machines, store: &Store) -> Runtime<App> {
    machines.hangs_and_fails("ssh: connect to host devbox port 22: Connection refused\n");
    let mut runtime = machines.open(store);
    runtime.click("ssh-open");
    runtime.frame(FRAME);
    runtime.click("ssh-host");
    enter(&mut runtime, "devbox");
    runtime.frame(FRAME);
    assert!(runtime.state.ssh.adding());
    runtime
}

/// What stands in the field of the form's host.
fn host_of(runtime: &Runtime<App>) -> String {
    let form = runtime.state.ssh.form.as_ref().expect("the form");
    form.host.text.to_string()
}

/// A password is typed before `ssh` asks for it, and `ssh` never does: its rest is not read in the
/// field of the host, nor does Return connect with it.
#[test]
fn a_password_typed_ahead_does_not_go_on_in_the_host() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = refused_later(&machines, &store);
    types(&mut runtime, "a-pass");
    machines.goes_on();
    until(&mut runtime, "its end", |runtime| {
        !runtime.state.ssh.adding()
    });
    types(&mut runtime, "word");
    runtime.key(KeyEvent::from(Key::Enter));
    crate::settle(&mut runtime);
    assert!(!runtime.state.ssh.adding(), "it was asked for once more");
    assert_eq!(host_of(&runtime), "devbox");
    // It is gone on with after a click.
    runtime.click("ssh-host");
    runtime.key(KeyEvent::from(Key::End));
    types(&mut runtime, "2");
    assert_eq!(host_of(&runtime), "devbox2");
}

/// A half typed answer whose question ended by itself goes nowhere, and then the form is gone on with:
/// once nobody types any more, or after Escape.
#[test]
fn after_half_a_password_the_host_is_typed_on() {
    for escapes in [false, true] {
        let machines = Machines::new();
        let store = Store::new(machines.folder.path().join("store"));
        let mut runtime = machines.open(&store);
        ask_for(&mut runtime, "devbox");
        runtime.frame(FRAME);
        types(&mut runtime, "a-pass");
        ends_by_itself(&runtime);
        until(&mut runtime, "it ended", |runtime| !asked(runtime));
        types(&mut runtime, "word");
        assert!(has_the_keyboard(&runtime, "ssh-strays"), "{escapes}");
        assert_eq!(host_of(&runtime), "devbox", "{escapes}");
        if escapes {
            runtime.key(KeyEvent::from(Key::Escape));
        } else {
            LATER.set(LATER.get() + 5_500);
        }
        hears(&mut runtime, "the end of its rest", |runtime| {
            runtime.find("ssh-strays").is_none()
        });
        let mut at = (false, None);
        runtime.update(|_, tx| {
            at = (tx.focus_within("ssh-host"), tx.focused().map(str::to_owned));
        });
        assert!(at.0, "escapes: {escapes}, the keyboard is at {:?}", at.1);
        types(&mut runtime, "2");
        assert_eq!(host_of(&runtime), "devbox2", "{escapes}");
    }
}

/// A question at the side is no dialog, from which the keyboard goes back: it does not go on to the
/// form's "Cancel" either, which would give up what was just answered.
#[test]
fn a_return_after_an_answer_at_the_side_does_not_give_up_the_sign_in() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = machines.open(&store);
    added(&mut runtime);
    // It asks twice: until the second is answered, the machine is being added.
    machines.asks(&[[PASSWORD, ANSWER], ["Verification code: ", "123456"]]);
    runtime.frame(FRAME);
    crate::machines::pair_another(&mut runtime);
    runtime.click("ssh-open");
    runtime.frame(FRAME);
    runtime.click("ssh-host");
    types(&mut runtime, "devbox");
    runtime.click("link");
    runtime.update(|app, _| app.ssh_add());
    types(&mut runtime, "t");
    until(&mut runtime, "the question", asked);
    let (question, _) = runtime.state.ssh.asked().expect("asked");
    assert!(question.quiet);
    let first = question.question.id;
    assert!(runtime.find("cancel-pairing").is_some());
    runtime.click(&field(&runtime));
    enter(&mut runtime, ANSWER);
    wait_out_a_double_click(&mut runtime);
    let now = runtime.state.ssh.asked().map(|(one, _)| one.question.id);
    assert_ne!(now, Some(first), "the answer was not taken");
    runtime.key(KeyEvent::from(Key::Enter));
    crate::settle(&mut runtime);
    assert!(runtime.state.ssh.adding(), "it was given up");
    until(&mut runtime, "the second question", asked);
}

/// What was typed since the press goes on where it was begun, and ssh gets none of it.
#[test]
fn a_question_that_was_asked_for_stands_aside_when_somebody_has_typed_since() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = machines.open(&store);
    runtime.click("ssh-open");
    runtime.frame(FRAME);
    runtime.click("ssh-host");
    types(&mut runtime, "devbox");
    runtime.click("link");
    // Nothing is heard of the question between the press and the first letter.
    runtime.update(|app, _| app.ssh_add());
    runtime.key(KeyEvent::from(Key::Text("t".to_owned())));
    until(&mut runtime, "the question", asked);
    types(&mut runtime, "ide");
    let (question, _) = runtime.state.ssh.asked().expect("asked");
    assert!(question.quiet);
    let both = ("tide".to_owned(), Some(String::new()));
    assert_eq!(written(&runtime), both);
    // Its field takes what is typed once it is clicked.
    answer(&mut runtime);
    until(&mut runtime, "the machine's screen", connected);
}

/// Somebody fills in one thing after the other: the keyboard has moved on, and no letter was written
/// where it is now.
#[test]
fn what_was_typed_in_one_field_counts_in_the_next() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = machines.open(&store);
    asked_for_from_another_field(&mut runtime, "tide");
    types(&mut runtime, "s");
    runtime.key(KeyEvent::from(Key::Tab));
    until(&mut runtime, "the question", asked);
    types(&mut runtime, "x");
    let (question, _) = runtime.state.ssh.asked().expect("asked");
    assert!(question.quiet);
    assert_eq!(question.answer.text.to_string(), "");
}

#[test]
fn a_known_host_on_another_port_is_signed_in_to_on_that_port() {
    let machines = Machines::new();
    std::fs::write(
        machines.folder.path().join("here/.ssh/known_hosts"),
        "box ssh-ed25519 AAAA\n[box]:2222 ssh-ed25519 AAAA\n",
    )
    .expect("the known hosts");
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = machines.open(&store);
    runtime.click("ssh-open");
    runtime.frame(FRAME);
    runtime.click("ssh-host:box:2222");
    until(&mut runtime, "the question", asked);
    let (_, name) = runtime.state.ssh.asked().expect("asked");
    assert_eq!(name, "box:2222");
    let calls = std::fs::read_to_string(machines.folder.path().join("calls")).expect("calls");
    assert!(calls.contains(r#""-p", "2222", "--", "box""#), "{calls}");
}

#[test]
fn a_server_that_could_not_be_stopped_is_said_to_run() {
    let machines = Machines::new();
    // A `ps` that knows no `-p`, as BusyBox's.
    let there = machines.folder.path().join("there");
    std::fs::create_dir_all(there.join("bin")).expect("a folder");
    std::fs::write(there.join("bin/ps"), "#!/bin/sh\nexit 1\n").expect("a ps");
    std::fs::set_permissions(there.join("bin/ps"), std::fs::Permissions::from_mode(0o755))
        .expect("a program");
    std::fs::write(there.join(".profile"), "PATH=$HOME/bin:$PATH\n").expect("a profile");
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = machines.open(&store);
    let id = added(&mut runtime);
    let pid = machines.serving().expect("a server there");
    runtime.update(|app, tx| app.remove_machine(&id, tx));
    let started = std::time::Instant::now();
    while !(runtime.state.machines.said())
        .is_some_and(|words| words.contains("could not be stopped"))
    {
        assert!(started.elapsed() < PATIENCE, "nothing is said");
        crate::settle(&mut runtime);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(machines.serving(), Some(pid));
    let kept = std::fs::read_dir(there.join(".talia/ssh-launch"))
        .expect("the folder")
        .flatten()
        .any(|one| one.path().join("server.pid").exists());
    assert!(kept, "the record is gone");
}

/// One machine's question is aside, another is added: what is typed for the new one goes to it,
/// and nothing typed afterwards goes into the older one's field.
#[test]
fn what_is_typed_for_one_machine_never_reaches_another_s_question() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    machines.second("the-second-password");
    let mut runtime = machines.open(&store);
    let first = added(&mut runtime);

    runtime.frame(FRAME);
    crate::machines::pair_another(&mut runtime);
    runtime.click("link");
    runtime.frame(FRAME);
    machines.break_off();
    until(&mut runtime, "the first one's question", asked);
    let older = field(&runtime);

    runtime.frame(FRAME);
    runtime.click("ssh-open");
    runtime.frame(FRAME);
    runtime.click("ssh-host");
    enter(&mut runtime, "box2");
    until(&mut runtime, "the second one's question", |runtime| {
        let asked = runtime.state.ssh.asked();
        asked.is_some_and(|(_, destination)| destination == "box2")
    });
    assert_ne!(field(&runtime), older);
    // Not clicked: it has the keys, as the one that was asked for.
    runtime.frame(FRAME);
    enter(&mut runtime, "the-second-password");
    crate::settle(&mut runtime);

    assert_eq!(field(&runtime), older);
    runtime.frame(FRAME);
    runtime.key(KeyEvent::from(Key::Text("x".to_owned())));
    runtime.key(KeyEvent::from(Key::Enter));
    crate::settle(&mut runtime);
    let (question, _) = runtime.state.ssh.asked().expect("still asked");
    assert_eq!(question.answer.text.to_string(), "");
    until(&mut runtime, "the second machine", |runtime| {
        let shown = runtime.state.machines.current.clone();
        shown.is_some_and(|id| id != first && runtime.state.ssh.linked(&id))
    });
    assert!(!runtime.state.ssh.linked(&first));
}

/// Picks "Add environment" over SSH for a host that is typed.
fn ask_for(runtime: &mut Runtime<App>, host: &str) {
    runtime.frame(FRAME);
    runtime.click("ssh-open");
    runtime.frame(FRAME);
    runtime.click("ssh-host");
    enter(runtime, host);
    until(runtime, "the question", asked);
}

/// The first machine's question ends by itself under the hands that type its password, and the
/// second's comes a moment later: the rest of the password reaches nobody.
#[test]
fn after_a_question_ended_by_itself_the_next_takes_no_keys() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    machines.second("the-second-password");
    let mut runtime = machines.open(&store);
    ask_for(&mut runtime, "box2");
    runtime.frame(FRAME);
    enter(&mut runtime, "the-second-password");
    until(&mut runtime, "the second machine", connected);
    let second = runtime.state.machines.current.clone().expect("shown");

    runtime.frame(FRAME);
    crate::machines::pair_another(&mut runtime);
    runtime.frame(FRAME);
    machines.break_off();
    until(&mut runtime, "its question", asked);
    let (question, _) = runtime.state.ssh.asked().expect("asked");
    let given_up = question.question.id;
    runtime.update(|app, tx| app.ssh_cancel(given_up, tx));

    ask_for(&mut runtime, "devbox");
    runtime.frame(FRAME);
    runtime.key(KeyEvent::from(Key::Text("a-pass".to_owned())));
    ends_by_itself(&runtime);
    until(&mut runtime, "it ended", |runtime| !asked(runtime));
    // Not in the field of the host either, which had the keyboard before.
    types(&mut runtime, "wo");
    runtime.key(KeyEvent::from(Key::Enter));
    crate::settle(&mut runtime);
    assert!(!runtime.state.ssh.adding(), "it was asked for once more");
    let form = runtime.state.ssh.form.as_ref().expect("the form");
    assert_eq!(form.host.text.to_string(), "devbox");
    runtime.update(|app, _| app.ssh_connect_asked(&second));
    until(&mut runtime, "the second's question", asked);
    runtime.frame(FRAME);
    runtime.key(KeyEvent::from(Key::Text("rd".to_owned())));
    runtime.key(KeyEvent::from(Key::Enter));
    crate::settle(&mut runtime);
    let (question, destination) = runtime.state.ssh.asked().expect("still asked");
    assert_eq!(destination, "box2");
    assert!(question.quiet);
    assert_eq!(question.answer.text.to_string(), "");
    let form = runtime.state.ssh.form.as_ref().expect("the form");
    assert_eq!(form.host.text.to_string(), "devbox");
    assert_eq!(written(&runtime).0, "");
    // A press ends it: what is typed then is for what was pressed.
    runtime.click("link");
    types(&mut runtime, "x");
    assert_eq!(written(&runtime).0, "x");
}

/// The `ssh` that asks goes, as with a server that hangs up.
fn ends_by_itself(runtime: &Runtime<App>) {
    let (question, _) = runtime.state.ssh.asked().expect("asked");
    let ended = std::process::Command::new("kill")
        .arg(question.question.id.to_string())
        .status()
        .expect("kill");
    assert!(ended.success());
}

/// The person presses for the machine from wherever they are, by the list of several.
fn presses_for_one(runtime: &mut Runtime<App>) {
    runtime.update(|app, _| {
        app.ssh_many_open();
        let many = app.ssh.many.as_ref().expect("the list");
        let key = many.rows.first().expect("a host").host.target.key();
        app.ssh_many_tick(&key);
        app.ssh_many_connect();
    });
}

/// [`until`], for a scene, which nothing wakes, and then all is at rest.
fn until_heard(runtime: &mut Runtime<App>, what: &str, done: impl Fn(&Runtime<App>) -> bool) {
    hears(runtime, what, done);
    crate::settle(runtime);
}

fn hears(runtime: &mut Runtime<App>, what: &str, done: impl Fn(&Runtime<App>) -> bool) {
    let started = std::time::Instant::now();
    while !done(runtime) {
        assert!(started.elapsed() < PATIENCE, "{what} did not happen");
        runtime.update(|app, tx| {
            talia_native::app::poll(app, 0.0, tx);
        });
        runtime.frame(FRAME);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

/// A terminal is no field, and what is typed there is a command, or a password of its own.
#[test]
fn a_terminal_keeps_the_keyboard_when_somebody_has_typed_there() {
    const TERMINAL: &str = "screen:term-1";
    let machines = Machines::new();
    for has_typed in [true, false] {
        let mut runtime = machines.beside_scene("terminal");
        crate::terminal::answer(&mut runtime);
        runtime.click(TERMINAL);
        crate::settle(&mut runtime);
        assert!(has_the_keyboard(&runtime, TERMINAL));
        presses_for_one(&mut runtime);
        if has_typed {
            crate::enter_text(&mut runtime, "l");
        }
        until_heard(&mut runtime, "the question", asked);
        crate::enter_text(&mut runtime, "s");
        let (question, _) = runtime.state.ssh.asked().expect("asked");
        assert_eq!(question.quiet, has_typed);
        let answer = if has_typed { "" } else { "s" };
        assert_eq!(question.answer.text.to_string(), answer);
        assert_eq!(has_the_keyboard(&runtime, TERMINAL), has_typed);
        runtime.click("ssh-cancel");
        crate::settle(&mut runtime);
        assert!(!asked(&runtime));
        assert!(has_the_keyboard(&runtime, TERMINAL), "typed: {has_typed}");
    }
}

fn draft(runtime: &Runtime<App>) -> String {
    crate::window::main_of(runtime).draft.text.to_string()
}

/// The message field had the keyboard: half a password is not read there, nor sent to the agent.
#[test]
fn the_rest_of_a_password_does_not_go_into_the_message() {
    let machines = Machines::new();
    let mut runtime = machines.beside_scene("tools");
    runtime.click("message");
    crate::enter_text(&mut runtime, "be");
    let before = draft(&runtime);
    presses_for_one(&mut runtime);
    until_heard(&mut runtime, "the question", asked);
    crate::enter_text(&mut runtime, "a-pass");
    let (question, _) = runtime.state.ssh.asked().expect("asked");
    assert_eq!(question.answer.text.to_string(), "a-pass");
    ends_by_itself(&runtime);
    until_heard(&mut runtime, "its end", |runtime| !asked(runtime));
    crate::enter_text(&mut runtime, "word");
    runtime.key(KeyEvent::from(Key::Enter));
    crate::settle(&mut runtime);
    assert_eq!(draft(&runtime), before);

    runtime.click("message");
    runtime.key(KeyEvent::from(Key::End));
    crate::enter_text(&mut runtime, "ta");
    assert_eq!(draft(&runtime), format!("{before}ta"));
}

/// The scene "tools", where the message field had the keyboard when a machine was pressed for that asks
/// `words`, and `typed` was typed for it. Then the question ends by itself, a moment ago. With what the
/// message is.
fn ended_over_the_message(machines: &Machines, words: &str, typed: &str) -> (Runtime<App>, String) {
    machines.asks(&[[words, "yes"]]);
    let mut runtime = machines.beside_scene("tools");
    runtime.click("message");
    crate::enter_text(&mut runtime, "be");
    let before = draft(&runtime);
    presses_for_one(&mut runtime);
    until_heard(&mut runtime, "the question", asked);
    let (question, _) = runtime.state.ssh.asked().expect("asked");
    assert!(!question.quiet);
    crate::enter_text(&mut runtime, typed);
    ends_by_itself(&runtime);
    hears(&mut runtime, "its end", |runtime| !asked(runtime));
    runtime.frame(FRAME);
    runtime.frame(FRAME);
    (runtime, before)
}

/// Somebody comes back to a question that ended long ago, and types without a click.
#[test]
fn the_keyboard_is_free_again_once_nobody_types_the_rest() {
    let machines = Machines::new();
    let (mut runtime, before) = ended_over_the_message(&machines, PASSWORD, "a-pass");
    // Each letter shows that the rest is still on its way.
    for rest in ["wo", "rd"] {
        crate::double_press::wait(&mut runtime, 3.0);
        assert!(has_the_keyboard(&runtime, "ssh-strays"));
        crate::enter_text(&mut runtime, rest);
    }
    runtime.key(KeyEvent::from(Key::Enter));
    crate::settle(&mut runtime);
    assert_eq!(draft(&runtime), before);
    crate::double_press::wait(&mut runtime, 5.5);
    assert!(runtime.find("ssh-strays").is_none());
    crate::enter_text(&mut runtime, "x");
    assert_eq!(draft(&runtime).len(), before.len() + 1);
}

/// Nothing of an answer is on its way: the keyboard is back where it was, and only a Return that was
/// for the question does nothing.
#[test]
fn a_question_that_ends_before_anything_is_typed_gives_the_keyboard_back() {
    let machines = Machines::new();
    for words in [PASSWORD, HOST_KEY] {
        let (mut runtime, before) = ended_over_the_message(&machines, words, "");
        assert!(runtime.find("ssh-strays").is_none(), "{words}");
        runtime.key(KeyEvent::from(Key::Enter));
        crate::settle(&mut runtime);
        assert_eq!(draft(&runtime), before, "{words}");
        let mut is_back = false;
        runtime.update(|_, tx| is_back = tx.focus_within("message"));
        assert!(is_back, "{words}");
        crate::enter_text(&mut runtime, "x");
        assert_eq!(draft(&runtime).len(), before.len() + 1, "{words}");
    }
}

/// What is left behind stands after everything else in the window: from there Tab goes on to the first
/// control of the window, as from the end of a page.
#[test]
fn tab_and_escape_leave_what_an_ended_question_left_behind() {
    let machines = Machines::new();
    for leaves in [Key::Tab, Key::Escape] {
        let (mut runtime, before) = ended_over_the_message(&machines, PASSWORD, "a-pass");
        assert!(has_the_keyboard(&runtime, "ssh-strays"));
        runtime.key(KeyEvent::from(leaves.clone()));
        crate::settle(&mut runtime);
        assert!(!has_the_keyboard(&runtime, "ssh-strays"), "{leaves:?}");
        assert_eq!(draft(&runtime), before, "{leaves:?}");
        let mut at = None;
        runtime.update(|_, tx| at = tx.focused().map(str::to_owned));
        crate::enter_text(&mut runtime, "x");
        // A letter that a button has no use for draws nothing, and what is gone is seen with the
        // next change.
        crate::settle(&mut runtime);
        let is_there = runtime.find("ssh-strays").is_some();
        assert!(!is_there, "{leaves:?} went to {at:?}");
        // With the keyboard nowhere a letter goes to the message.
        if leaves == Key::Escape {
            assert_eq!(draft(&runtime).len(), before.len() + 1);
        }
    }
}

/// Nobody pressed for it: the connection broke while somebody is in a terminal, where nothing was
/// typed yet.
#[test]
fn a_question_that_comes_by_itself_leaves_the_keyboard_in_a_terminal() {
    const TERMINAL: &str = "screen:term-1";
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    let mut runtime = machines.open(&store);
    added(&mut runtime);
    crate::still::forget();
    let (_, fill) = { talia_native::scenes::ALL.iter() }
        .find(|(name, _)| *name == "terminal")
        .expect("the scene");
    fill(&mut runtime.state);
    crate::settle(&mut runtime);
    crate::terminal::answer(&mut runtime);
    runtime.click(TERMINAL);
    crate::settle(&mut runtime);
    assert!(has_the_keyboard(&runtime, TERMINAL));
    machines.break_off();
    until_heard(&mut runtime, "the question", asked);
    crate::enter_text(&mut runtime, "s");
    let (question, _) = runtime.state.ssh.asked().expect("asked");
    assert!(question.quiet);
    assert_eq!(question.answer.text.to_string(), "");
    assert!(has_the_keyboard(&runtime, TERMINAL));
}

/// The first Return answers, and the keyboard is back in the message at once.
#[test]
fn a_second_return_after_an_answer_sends_no_message() {
    let machines = Machines::new();
    let mut runtime = machines.beside_scene("tools");
    runtime.click("message");
    crate::enter_text(&mut runtime, "be");
    let before = draft(&runtime);
    presses_for_one(&mut runtime);
    until_heard(&mut runtime, "the question", asked);
    enter(&mut runtime, ANSWER);
    runtime.frame(FRAME);
    runtime.frame(FRAME);
    assert!(!asked(&runtime), "the answer was not taken");
    runtime.key(KeyEvent::from(Key::Enter));
    crate::settle(&mut runtime);
    assert_eq!(draft(&runtime), before);
    // One that comes later is for the message.
    wait_out_a_double_click(&mut runtime);
    runtime.key(KeyEvent::from(Key::Enter));
    crate::settle(&mut runtime);
    assert_ne!(draft(&runtime), before);
}

/// A double press on "Trust" agrees to one key, not to the one that takes its place.
#[test]
fn a_second_press_does_not_trust_the_next_key() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    machines.second("the-second-password");
    let mut runtime = machines.open(&store);
    let first = added(&mut runtime);

    let at = machines.folder.path();
    let scenario = json!({
        "home": at.join("there"),
        "homes": { "box2": at.join("there2") },
        "asks": [[HOST_KEY, "yes"]],
    });
    std::fs::write(at.join("scenario.json"), scenario.to_string()).expect("the scenario");
    runtime.frame(FRAME);
    crate::machines::pair_another(&mut runtime);
    runtime.click("link");
    runtime.frame(FRAME);
    machines.break_off();
    until(&mut runtime, "the first one's key", asked);
    ask_for(&mut runtime, "box2");
    until(&mut runtime, "the second one's key", |runtime| {
        let asked = runtime.state.ssh.asked();
        asked.is_some_and(|(_, destination)| destination == "box2")
    });
    let (question, _) = runtime.state.ssh.asked().expect("asked");
    let second = question.question.id;
    read_it(&mut runtime);
    wait_out_a_double_click(&mut runtime);
    // On a busy computer the next question may stand for long enough to be read before the second press.
    STANDS.set(Some(now()));
    runtime.click(&format!("ssh-yes:{second}"));
    crate::settle(&mut runtime);
    let (question, destination) = runtime.state.ssh.asked().expect("the first one's");
    assert_eq!(destination, "devbox");
    let next = question.question.id;
    runtime.frame(FRAME);
    runtime.click(&format!("ssh-yes:{next}"));
    crate::settle(&mut runtime);
    let still = runtime.state.ssh.asked().map(|(one, _)| one.question.id);
    assert_eq!(still, Some(next));
    assert!(!runtime.state.ssh.linked(&first));
}

/// The first machine is in talia, and the settings name two more: `box2`, which the other app had, and
/// `again`, which is the first one under another name.
fn list_of_hosts(machines: &Machines, runtime: &mut Runtime<App>) {
    let here = machines.folder.path().join("here");
    std::fs::write(
        here.join(".ssh/config"),
        "Host devbox\n  User me\nHost again\nHost box2\n",
    )
    .expect("the settings");
    let ssh = json!({ "alias": "box2", "hostname": "box2", "username": null, "port": null });
    let theirs = json!({ "version": 1, "records": [{ "label": "Two", "desktopSsh": ssh }] });
    std::fs::create_dir_all(here.join(".t3/userdata")).expect("a folder");
    let file = here.join(".t3/userdata/saved-environments.json");
    std::fs::write(file, theirs.to_string()).expect("its machines");
    runtime.update(|app, _| {
        let main = app.main_mut().expect("a screen");
        main.open_settings(Page::Environments);
    });
    press(runtime, "ssh-many-open");
}

/// Presses what may be further down the page.
fn press(runtime: &mut Runtime<App>, key: &str) {
    crate::settle(runtime);
    let seen = key.to_owned();
    runtime.update(move |_, tx| tx.scroll_into_view(seen));
    crate::settle(runtime);
    runtime.click(key);
    runtime.frame(FRAME);
}

/// Ticks the row of `host`, or takes its tick away.
fn tick(runtime: &mut Runtime<App>, host: &str) {
    let many = runtime.state.ssh.many.as_ref().expect("the list");
    let mut rows = many.rows.iter();
    let row = rows.find(|row| row.host.name() == host).expect("its row");
    let key = format!("ssh-many-tick:{}", row.host.target.key());
    press(runtime, &key);
}

/// The hosts of the list, whether each is ticked and how far it is.
fn listed(runtime: &Runtime<App>) -> Vec<(String, bool, How)> {
    let many = runtime.state.ssh.many.as_ref().expect("the list");
    { many.rows.iter() }
        .map(|row| (row.host.target.destination(), row.ticked, row.how.clone()))
        .collect()
}

/// Each `ssh` that was run, with its words.
fn calls(machines: &Machines) -> Vec<String> {
    let calls = std::fs::read_to_string(machines.folder.path().join("calls"));
    calls.expect("calls").lines().map(str::to_owned).collect()
}

/// A question to a server goes through the sign-in that is there, by an `ssh -W`: one of its own, or
/// for what only reads, one that waits from before. A connected app asks when it likes, so these say
/// nothing of what is connected.
fn is_question(call: &str) -> bool {
    call.contains(r#""-W""#)
}

/// How often a machine was asked for its settings, signed in to or had something run there.
fn connects(machines: &Machines) -> usize {
    let calls = calls(machines).into_iter();
    calls.filter(|call| !is_question(call)).count()
}

/// The hosts that were signed in to, in turn.
fn sign_ins(machines: &Machines) -> Vec<String> {
    let calls = calls(machines).into_iter();
    calls
        .map(|call| serde_json::from_str::<Vec<String>>(&call).expect("words"))
        .filter(|words| words.iter().any(|word| word == "-M"))
        .map(|words| {
            let host = words.iter().skip_while(|word| *word != "--").nth(1);
            host.expect("a host").clone()
        })
        .collect()
}

/// The app asks the machine that is shown something, and that has gone out. It is a `POST`, which never
/// takes a connection that waits, so it always runs an `ssh`. The server has no such link.
fn asks_something(machines: &Machines, runtime: &mut Runtime<App>) {
    let questions = || {
        let calls = calls(machines).into_iter();
        calls.filter(|call| is_question(call)).count()
    };
    let before = questions();
    let main = runtime.state.main_mut().expect("a screen");
    main.act(Action::Access {
        number: u64::MAX,
        ask: Ask::RevokeLink {
            id: "none".to_owned(),
        },
    });
    until(runtime, "the question to go out", |_| questions() > before);
}

/// Nothing is ticked beforehand. The ticked ones come in turn, each says what became of it, and the
/// screen stays where it is.
#[test]
fn several_machines_of_a_list_are_added_one_after_the_other() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    machines.second("the-second-password");
    let mut runtime = machines.open(&store);
    let first = added(&mut runtime);
    list_of_hosts(&machines, &mut runtime);
    // Not the one that is here.
    let offered = |name: &str| (name.to_owned(), false, How::Offered);
    assert_eq!(listed(&runtime), [offered("box2"), offered("again")]);
    let many = runtime.state.ssh.many.as_ref().expect("the list");
    let marks: Vec<bool> = many
        .rows
        .iter()
        .map(|row| row.host.was_in_other_app)
        .collect();
    assert_eq!(marks, [true, false]);

    let before = connects(&machines);
    press(&mut runtime, "ssh-many-connect");
    crate::settle(&mut runtime);
    assert_eq!(listed(&runtime), [offered("box2"), offered("again")]);
    asks_something(&machines, &mut runtime);
    assert_eq!(connects(&machines), before);

    tick(&mut runtime, "again");
    tick(&mut runtime, "box2");
    press(&mut runtime, "ssh-many-connect");
    until(&mut runtime, "the second one's question", asked);
    let (_, destination) = runtime.state.ssh.asked().expect("asked");
    assert_eq!(destination, "box2");
    assert_eq!(listed(&runtime)[1].2, How::Waits);
    // Nobody has to click: what answers one question is not typed elsewhere.
    runtime.frame(FRAME);
    enter(&mut runtime, "the-second-password");
    until(&mut runtime, "the other one's question", |runtime| {
        let asked = runtime.state.ssh.asked();
        asked.is_some_and(|(_, destination)| destination == "again")
    });
    assert!(matches!(listed(&runtime)[0].2, How::Added(_)));
    runtime.frame(FRAME);
    enter(&mut runtime, ANSWER);
    crate::settle(&mut runtime);
    assert!(!asked(&runtime), "the answer was not taken");
    until(&mut runtime, "both to end", |runtime| {
        matches!(listed(runtime)[1].2, How::Failed(_))
    });
    let How::Failed(why) = &listed(&runtime)[1].2 else {
        unreachable!();
    };
    assert!(why.starts_with("It is in talia already, as"), "{why}");
    assert_eq!(runtime.state.machines.current.as_ref(), Some(&first));
    assert_eq!(Saved::read(&store).machines.len(), 2);
    assert_eq!(store.machines().len(), 2);
    // Each once.
    assert_eq!(sign_ins(&machines), ["devbox", "box2", "again"]);

    // Opened again, only the one is left that did not come.
    press(&mut runtime, "ssh-many-close");
    assert!(runtime.state.ssh.many.is_none());
    press(&mut runtime, "ssh-many-open");
    assert_eq!(listed(&runtime), [offered("again")]);
}

/// "Connect" is switched off once it is pressed: the keyboard does not go on to "Close" beside it,
/// where a second Return would end what the first began.
#[test]
fn a_second_return_on_connect_does_not_close_the_list() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    machines.second("the-second-password");
    let mut runtime = machines.open(&store);
    added(&mut runtime);
    list_of_hosts(&machines, &mut runtime);
    tick(&mut runtime, "box2");
    // Neither gets there nor asks, so nothing else has the keyboard.
    machines.hangs();
    runtime.update(|_, tx| tx.focus("ssh-many-connect", true));
    crate::settle(&mut runtime);
    assert!(has_the_keyboard(&runtime, "ssh-many-connect"));
    for _ in 0..2 {
        runtime.key(KeyEvent::from(Key::Enter));
        wait_out_a_double_click(&mut runtime);
        let many = runtime.state.ssh.many.as_ref().expect("the list");
        assert!(many.is_busy());
    }
}

/// A machine whose question is given up says so, and the next one begins. "Close" ends the rest.
#[test]
fn a_list_that_is_closed_connects_nothing_more() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    machines.second("the-second-password");
    let mut runtime = machines.open(&store);
    added(&mut runtime);
    list_of_hosts(&machines, &mut runtime);
    tick(&mut runtime, "box2");
    tick(&mut runtime, "again");
    press(&mut runtime, "ssh-many-connect");
    until(&mut runtime, "the first question", asked);
    runtime.frame(FRAME);
    runtime.click("ssh-cancel");
    until(&mut runtime, "the next question", asked);
    let (_, destination) = runtime.state.ssh.asked().expect("asked");
    assert_eq!(destination, "again");
    assert!(matches!(&listed(&runtime)[0], (_, false, How::Failed(_))));

    // Closed while the one is asked about and the other waits. The question lies over the boxes:
    // this one was ticked a moment before it came.
    let many = runtime.state.ssh.many.as_ref().expect("the list");
    let first = many.rows[0].host.target.key();
    runtime.update(|app, _| {
        app.ssh_many_tick(&first);
        app.ssh_many_connect();
    });
    assert_eq!(listed(&runtime)[0].2, How::Waits);
    let before = connects(&machines);
    runtime.update(|app, _| app.ssh_many_close());
    crate::settle(&mut runtime);
    assert!(!asked(&runtime));
    assert_eq!(connects(&machines), before);
    assert_eq!(Saved::read(&store).machines.len(), 1);
    assert_eq!(store.machines().len(), 1);
}

/// What is not ticked is left alone, and the form does not add what the list is adding.
#[test]
fn only_what_is_ticked_is_connected_and_only_once() {
    let machines = Machines::new();
    let store = Store::new(machines.folder.path().join("store"));
    machines.second("the-second-password");
    let mut runtime = machines.open(&store);
    added(&mut runtime);
    list_of_hosts(&machines, &mut runtime);
    tick(&mut runtime, "again");
    tick(&mut runtime, "box2");
    tick(&mut runtime, "again");
    press(&mut runtime, "ssh-many-connect");
    until(&mut runtime, "the question", asked);
    assert_eq!(
        listed(&runtime)[1],
        ("again".to_owned(), false, How::Offered)
    );

    let before = connects(&machines);
    runtime.update(|app, tx| {
        app.add_environment(None);
        app.ssh_form(true, tx);
        let form = app.ssh.form.as_mut().expect("the form");
        form.host.replace_text("box2");
        app.ssh_add();
    });
    let form = runtime.state.ssh.form.as_ref().expect("the form");
    let problem = form.problem.as_deref().unwrap_or_default();
    assert!(problem.contains("still being added"), "{problem}");
    assert_eq!(connects(&machines), before);

    runtime.frame(FRAME);
    let field = field(&runtime);
    runtime.click(&field);
    enter(&mut runtime, "the-second-password");
    until(&mut runtime, "the second machine", |runtime| {
        matches!(listed(runtime)[0].2, How::Added(_))
    });
    crate::settle(&mut runtime);
    assert!(!asked(&runtime));
    assert_eq!(listed(&runtime)[1].2, How::Offered);
    assert_eq!(store.machines().len(), 2);
}

/// Answers the question that `host` asks.
fn answer_of(runtime: &mut Runtime<App>, host: &str, password: &str) {
    until(runtime, "the question", asked);
    let (_, name) = runtime.state.ssh.asked().expect("asked");
    assert_eq!(name, host);
    runtime.frame(FRAME);
    let field = field(runtime);
    runtime.click(&field);
    enter(runtime, password);
}

/// How far the machine `host` of the list is.
fn how(runtime: &Runtime<App>, host: &str) -> How {
    let mut listed = listed(runtime).into_iter();
    let row = listed.find(|(name, ..)| name == host);
    row.expect("its row").2
}

/// While one is on its way into the Keychain the next one waits: it can be the same machine under
/// another name, which is known only then.
#[test]
fn two_names_of_a_new_machine_add_it_once() {
    let machines = Machines::new();
    let keychain = Arc::new(Keychain::default());
    let store = Store::new(machines.folder.path().join("store")).kept_in(keychain.clone());
    machines.second("the-second-password");
    let mut runtime = machines.open(&store);
    added(&mut runtime);
    until(&mut runtime, "the first one saved", |_| {
        store.machines().len() == 1
    });
    list_of_hosts(&machines, &mut runtime);
    press(&mut runtime, "ssh-many-close");
    let settings = "Host devbox\n  User me\nHost box2\nHost box2-lan\n";
    std::fs::write(machines.folder.path().join("here/.ssh/config"), settings).expect("settings");
    press(&mut runtime, "ssh-many-open");
    tick(&mut runtime, "box2");
    tick(&mut runtime, "box2-lan");
    press(&mut runtime, "ssh-many-connect");

    let asking = keychain.asking.lock().expect("held");
    answer_of(&mut runtime, "box2", "the-second-password");
    until(&mut runtime, "the second machine", |runtime| {
        matches!(how(runtime, "box2"), How::Added(_))
    });
    crate::settle(&mut runtime);
    assert_eq!(how(&runtime, "box2-lan"), How::Waits);
    assert!(!asked(&runtime));
    drop(asking);
    answer_of(&mut runtime, "box2-lan", "the-second-password");
    until(&mut runtime, "both to end", |runtime| {
        matches!(how(runtime, "box2-lan"), How::Failed(_))
    });
    let How::Failed(why) = how(&runtime, "box2-lan") else {
        unreachable!();
    };
    assert!(why.starts_with("It is in talia already, as"), "{why}");
    assert_eq!(store.machines().len(), 2);
}

/// Nothing more is added after one that the Keychain refuses. One that was never saved is offered
/// again after a restart, though the way to it was written down.
#[test]
fn a_machine_that_is_not_saved_ends_the_list_and_is_offered_again() {
    let machines = Machines::new();
    let keychain = Arc::new(Keychain::default());
    let store = Store::new(machines.folder.path().join("store")).kept_in(keychain.clone());
    machines.second("the-second-password");
    let mut runtime = machines.open(&store);
    added(&mut runtime);
    until(&mut runtime, "the first one saved", |_| {
        store.machines().len() == 1
    });
    list_of_hosts(&machines, &mut runtime);
    tick(&mut runtime, "box2");
    tick(&mut runtime, "again");
    press(&mut runtime, "ssh-many-connect");
    keychain.refuses_set.store(true, Ordering::SeqCst);
    answer_of(&mut runtime, "box2", "the-second-password");
    until(&mut runtime, "the rest to end", |runtime| {
        matches!(how(runtime, "again"), How::Failed(_))
    });
    let How::Failed(why) = how(&runtime, "again") else {
        unreachable!();
    };
    assert!(
        why.starts_with("Another machine could not be saved"),
        "{why}"
    );
    assert!(runtime.state.machines.unsaved());
    assert!(!asked(&runtime));
    drop(runtime);

    keychain.refuses_set.store(false, Ordering::SeqCst);
    assert_eq!(Saved::read(&store).machines.len(), 2);
    let mut runtime = machines.open(&store);
    until(&mut runtime, "the first machine", |runtime| {
        !runtime.state.machines.known.is_empty()
    });
    runtime.update(|app, _| app.ssh_many_open());
    let offered = |name: &str| (name.to_owned(), false, How::Offered);
    assert_eq!(listed(&runtime), [offered("box2"), offered("again")]);
}
