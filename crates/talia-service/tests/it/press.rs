//! A server that runs as the service looks ahead, offers the newer release, and
//! installs it when somebody presses (`ahead.rs`, `feature.rs`, `press.rs`).
//! The scripted `systemd-run` only notes what it should run: [`outside`] is that
//! program.

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{
    App, Environment, Feature, HookError, Registry, RpcError, RpcRequest, ServerOptions,
    ServerUpdates, Want, assemble,
};
use talia_kernel::{Env, LifecycleNotices};
use talia_prims::clock::Sleep;
use talia_prims::random::SeededRandom;
use talia_prims::uuid::Uuids;
use talia_prims::{Clock, DateTimeUtc, SystemClock};
use talia_service::{Around, Command, SelfUpdateFeature, Serves, Start};
use talia_store::{HEAD, StateDir, last_migration};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use crate::by_hand::{READY, There, is_of, program, seen};
use crate::fetch::{self, Hub, apps, hub, hub_with, is_untouched, of_release, packed};
use crate::machine::{Machine, told};
use crate::update::{app, count, database, installed, package, package_with, state};

/// What upstream's web app is, and so what every client of it asks for.
const SPEAKS: &str = "0.1.17";
const CANNOT: &str = "talia cannot update itself. Update it on the server machine.";

/// The hour is over when the test says so. Every shorter time is over at once.
struct Hours {
    system: SystemClock,
    over: Arc<Notify>,
    waits: Arc<Notify>,
}

impl Clock for Hours {
    fn now_millis(&self) -> i64 {
        self.system.now_millis()
    }

    fn monotonic(&self) -> Duration {
        self.system.monotonic()
    }

    fn sleep(&self, duration: Duration) -> Sleep {
        if duration < Duration::from_secs(60) {
            return Box::pin(tokio::task::yield_now());
        }
        let over = Arc::clone(&self.over);
        self.waits.notify_one();
        Box::pin(async move { over.notified().await })
    }
}

/// Of the program outside: a wait of this length is over when the test says so.
struct Held {
    clock: Arc<dyn Clock>,
    wait: Duration,
    waits: Arc<Notify>,
    go_on: CancellationToken,
}

impl Clock for Held {
    fn now_millis(&self) -> i64 {
        self.clock.now_millis()
    }

    fn monotonic(&self) -> Duration {
        self.clock.monotonic()
    }

    fn sleep(&self, duration: Duration) -> Sleep {
        if duration != self.wait {
            return self.clock.sleep(duration);
        }
        self.waits.notify_one();
        let go_on = self.go_on.clone();
        Box::pin(async move { go_on.cancelled().await })
    }
}

fn held(machine: &Machine, wait: Duration) -> (Around, Arc<Notify>, CancellationToken) {
    let (waits, go_on) = (Arc::new(Notify::new()), CancellationToken::new());
    let clock = Arc::new(Held {
        clock: Arc::clone(&machine.around.clock),
        wait,
        waits: Arc::clone(&waits),
        go_on: go_on.clone(),
    });
    let around = Around {
        clock,
        ..machine.around.clone()
    };
    (around, waits, go_on)
}

/// The same, and what this one program asks systemd. The machine's own list has
/// what a server that still runs asks, too.
fn noted(machine: &Machine, around: Around) -> (Around, impl Fn() -> Vec<String>) {
    let own = machine.bin().join("own");
    std::fs::create_dir_all(&own).unwrap();
    let asked = own.join("asked");
    for tool in ["systemctl", "systemd-run", "loginctl"] {
        let script = own.join(tool);
        let text = format!(
            "#!/bin/sh\necho \"{tool} $*\" >> '{}'\nexec '{}' \"$@\"\n",
            asked.display(),
            machine.bin().join(tool).display()
        );
        std::fs::write(&script, text).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let rest = around.path.as_deref().map(std::env::split_paths);
    let path = std::env::join_paths([own].into_iter().chain(rest.unwrap())).unwrap();
    let around = Around {
        path: Some(path),
        ..around
    };
    let lines = move || {
        let text = std::fs::read_to_string(&asked).unwrap_or_default();
        text.lines().map(str::to_owned).collect()
    };
    (around, lines)
}

/// What the rest of a server has for the feature.
struct Rest {
    options: ServerOptions,
    env: Env,
    heard: Arc<Heard>,
    updates: Arc<OnceLock<Want<dyn ServerUpdates>>>,
}

#[derive(Default)]
struct Heard(Mutex<Vec<(String, Value)>>);

impl LifecycleNotices for Heard {
    fn publish_notice(&self, kind: &str, payload: Value) {
        self.0.lock().unwrap().push((kind.to_owned(), payload));
    }
}

struct Here;

#[async_trait]
impl Environment for Here {
    async fn descriptor(&self) -> Result<Value, HookError> {
        Ok(json!({ "label": "here" }))
    }
}

impl Feature for Rest {
    fn name(&self) -> &'static str {
        "rest"
    }

    fn register(&self, app: &mut Registry) {
        app.provides(Arc::new(self.options.clone()));
        app.provides(Arc::new(self.env.clone()));
        app.provides::<dyn LifecycleNotices>(self.heard.clone());
        app.provides::<dyn Environment>(Arc::new(Here));
        let _ = self.updates.set(app.wants::<dyn ServerUpdates>());
    }
}

struct Server {
    app: App,
    over: Arc<Notify>,
    waits: Arc<Notify>,
    heard: Arc<Heard>,
    updates: Arc<OnceLock<Want<dyn ServerUpdates>>>,
    stop: CancellationToken,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

impl Server {
    async fn with(machine: &Machine, around: Around, serves: bool) -> Self {
        Self::with_data(machine, machine.base_dir(), around, serves).await
    }

    async fn with_data(machine: &Machine, data: PathBuf, around: Around, serves: bool) -> Self {
        let serves = if serves {
            Serves::Service
        } else {
            Serves::Nobody
        };
        Self::started(machine, data, around, serves).await
    }

    async fn started(machine: &Machine, data: PathBuf, around: Around, serves: Serves) -> Self {
        let (over, waits) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        let clock = Arc::new(Hours {
            system: SystemClock::new(),
            over: Arc::clone(&over),
            waits: Arc::clone(&waits),
        });
        let random = Arc::new(SeededRandom::from_number(1));
        let (heard, updates) = (Arc::new(Heard::default()), Arc::default());
        let rest = Rest {
            options: ServerOptions {
                host: Some("127.0.0.1".to_owned()),
                port: machine.port,
                state_dir: data.join("userdata"),
                base_dir: data,
                cwd: machine.home().to_owned(),
                static_dir: None,
                no_browser: true,
                auto_bootstrap_project_from_cwd: false,
            },
            env: Env {
                uuids: Arc::new(Uuids::new(random, clock.clone())),
                clock,
            },
            heard: Arc::clone(&heard),
            updates: Arc::clone(&updates),
        };
        let feature = SelfUpdateFeature::new(Arc::new(around), SPEAKS, serves);
        let app = assemble(&[&rest, &feature]).unwrap();
        let stop = CancellationToken::new();
        for (_, _, hook) in &app.start {
            hook(stop.clone()).await.unwrap();
        }
        Self {
            app,
            over,
            waits,
            heard,
            updates,
            stop,
        }
    }

    /// The server of the installed version, as the service.
    async fn of(machine: &Machine) -> Self {
        Self::with(machine, around(machine), true).await
    }

    /// Lets it look for a newer release, and waits until it has.
    async fn hour(&self) {
        self.waits.notified().await;
        self.over.notify_one();
        // The next wait begins when the look is over.
        self.waits.notified().await;
        self.waits.notify_one();
    }

    fn updates(&self) -> &Arc<dyn ServerUpdates> {
        self.updates.get().unwrap().get().unwrap()
    }

    /// What it says in the place of its version.
    fn says(&self) -> Option<String> {
        self.updates().offer().map(|offer| offer.server_version)
    }

    async fn ask(&self, payload: Value) -> Result<Value, String> {
        let request = RpcRequest::local("server.updateServer", payload);
        self.app.rpc.call(request).await.map_err(reason)
    }

    /// As a client that shows how far it is.
    async fn press(&self) -> (Vec<Value>, Result<(), String>) {
        self.press_with(json!({ "targetVersion": SPEAKS })).await
    }

    async fn press_with(&self, payload: Value) -> (Vec<Value>, Result<(), String>) {
        let request = RpcRequest::local("server.updateServerWithProgress", payload);
        let mut seen = Vec::new();
        let done = self.app.rpc.stream(request, &mut seen).await;
        (seen, done.map_err(reason))
    }

    /// The same, while the program outside does its part.
    async fn update(&self, machine: &Machine) -> (Vec<Value>, Result<(), String>) {
        // The two seconds in which the servers tell that they restart.
        let (around, _, told) = held(machine, Duration::from_secs(2));
        let pressing = async {
            let pressed = self.press().await;
            told.cancel();
            pressed
        };
        tokio::join!(pressing, outside(machine, &around)).0
    }
}

fn reason(error: RpcError) -> String {
    let RpcError::Fail(why) = error else {
        panic!("{error:?}");
    };
    assert_eq!(why["_tag"], "ServerSelfUpdateError");
    why["reason"].as_str().unwrap().to_owned()
}

/// Of the program that is installed.
fn around(machine: &Machine) -> Around {
    let folder = app(machine).canonicalize().unwrap();
    Around {
        own: std::fs::read_to_string(folder.join("VERSION")).unwrap(),
        program_file: Some(folder.join("talia")),
        ..machine.around.clone()
    }
}

/// Which update systemd was asked to finish, once it was.
async fn handed(machine: &Machine) -> String {
    let file = machine.bin().join("handed");
    loop {
        if let Ok(id) = std::fs::read_to_string(&file) {
            std::fs::remove_file(&file).unwrap();
            return id;
        }
        tokio::task::yield_now().await;
    }
}

async fn finish(machine: &Machine, id: &str) -> Result<String, String> {
    finish_with(&machine.around, id).await
}

async fn finish_with(around: &Around, id: &str) -> Result<String, String> {
    let done = talia_service::run(Command::Finish(id.to_owned()), around).await;
    done.map_err(|why| why.to_string())
}

/// As systemd runs it: again after an error, five times in all.
async fn outside(machine: &Machine, around: &Around) {
    let id = handed(machine).await;
    for _ in 0..5 {
        if finish_with(around, &id).await.is_ok() {
            break;
        }
    }
    is_over(machine);
}

/// Systemd has the program outside no more, and launchd neither.
fn is_over(machine: &Machine) {
    machine.set("updater", "ActiveState=inactive\n");
    let _ = std::fs::remove_file(machine.bin().join("update-job"));
}

/// Somebody has pressed, and nobody has done it yet. Gives the id.
async fn pressed(machine: &Machine, server: &Server) -> String {
    let pressing = async {
        let _ = server.press().await;
        panic!("nobody does it");
    };
    tokio::select! {
        () = pressing => String::new(),
        id = handed(machine) => id,
    }
}

/// The journal of a program outside that was killed.
fn leave(machine: &Machine, status: &str, migration: Option<u32>) {
    let mut record = journal(machine);
    let state = machine.base_dir().join("userdata");
    let ready = ["last-ready", "server-runtime.json"]
        .map(|name| std::fs::read_to_string(state.join(name)).ok());
    record["status"] = json!(status);
    if status != "pending" {
        record["begun"] = json!({
            "before": apps(machine).join("1111111").canonicalize().unwrap(),
            "migration": migration, "copies": [], "lastReady": ready,
        });
    }
    std::fs::write(state.join("self-update.json"), record.to_string()).unwrap();
}

/// Makes a version of this release the installed one.
fn install(machine: &Machine, commit: &str, version: &str, migration: u32) {
    let folder = apps(machine).join(commit);
    of_release(&package_with(&folder, commit, migration), version);
    std::fs::remove_file(app(machine)).unwrap();
    std::os::unix::fs::symlink(folder, app(machine)).unwrap();
}

fn journal(machine: &Machine) -> Value {
    let path = machine.base_dir().join("userdata/self-update.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn waiting(machine: &Machine) -> bool {
    apps(machine).join(".waiting").exists()
}

/// The same on a Mac, but for the name of the package.
async fn mac() -> Machine {
    let mut machine = fetch::with_release(Machine::mac());
    machine.run(machine.install()).await.unwrap();
    hub("0.2.0").serve(&mut machine);
    machine
}

/// Release 0.1.0 as the service, and 0.2.0 at GitHub.
async fn machine() -> Machine {
    let mut machine = fetch::machine().await;
    hub("0.2.0").serve(&mut machine);
    machine
}

/// Of the last update: a client that loses the connection knows it by them.
fn stages(machine: &Machine) -> [Value; 2] {
    let id = journal(machine)["id"].clone();
    ["downloading", "installing"].map(|stage| {
        json!({ "type": "progress", "stage": stage, "updateId": id, "targetVersion": SPEAKS })
    })
}

#[tokio::test]
async fn a_newer_release_is_fetched_ahead_offered_and_installed_by_a_press() {
    let mut machine = fetch::machine().await;
    let hub = hub("0.2.0");
    let asked = Arc::clone(&hub.asked);
    hub.serve(&mut machine);
    let server = Server::of(&machine).await;
    assert_eq!(server.says(), None);
    assert_eq!(server.updates().outcome(), None);
    assert!(
        asked.lock().unwrap().is_empty(),
        "not before a minute is over"
    );
    server.hour().await;
    // The way of `talia update`, and nothing of the person goes along.
    assert_eq!(asked.lock().unwrap().len(), 5);
    let asked_before = asked.lock().unwrap().clone();
    let token = |asked: &fetch::Asked| asked.headers.contains_key("authorization");
    assert!(!asked_before.iter().any(token));
    assert_eq!(installed(&machine), "1111111");
    assert_eq!(count(&machine, "restart"), 0);
    assert!(!apps(&machine).join(".fetching").exists());

    let offer = server.updates().offer().unwrap();
    assert_eq!(offer.server_version, "talia 0.1.0 (0.2.0 is ready)");
    assert_eq!(
        Value::Object(offer.capabilities),
        json!({
            "serverSelfUpdate": "boot-service",
            "serverSelfUpdateProgress": true,
            "serverUpdateStaging": true,
            "serverUpdateThreadContinuation": true,
        })
    );
    // What is there is not fetched again, also not by the next start.
    server.hour().await;
    assert_eq!(asked.lock().unwrap().len(), 6);
    let server = Server::of(&machine).await;
    assert_eq!(
        server.says().as_deref(),
        Some("talia 0.1.0 (0.2.0 is ready)")
    );

    let staged = server.ask(json!({ "targetVersion": SPEAKS, "stageOnly": true }));
    assert_eq!(
        staged.await.unwrap(),
        json!({ "targetVersion": SPEAKS, "method": "boot-service" })
    );
    assert_eq!(installed(&machine), "1111111");

    let (seen, done) = server.update(&machine).await;
    done.unwrap();
    let id = journal(&machine)["id"].clone();
    assert_eq!(seen[..2], stages(&machine));
    assert_eq!(
        seen[2..],
        [
            json!({ "type": "complete", "result": { "targetVersion": SPEAKS, "method": "boot-service", "updateId": id } })
        ]
    );
    assert_eq!(installed(&machine), "2222222");
    assert_eq!(count(&machine, "restart talia.service"), 1);
    assert!(!waiting(&machine), "the package is a version now");

    // The next server says so, and offers nothing.
    let next = Server::of(&machine).await;
    assert_eq!(next.says(), None);
    assert_eq!(
        next.updates().outcome(),
        Some(
            json!({ "id": id, "fromVersion": SPEAKS, "targetVersion": SPEAKS, "status": "committed" })
        )
    );
    next.hour().await;
    assert_eq!(next.says(), None);
    let none = next
        .ask(json!({ "targetVersion": SPEAKS }))
        .await
        .unwrap_err();
    assert!(
        none.starts_with("talia 0.2.0 is the newest version that is ready here."),
        "{none}"
    );
}

/// The last of the names with a word is led to the first whole one, which is
/// led to no rehearsal, neither by the hour nor by a client that names one.
#[tokio::test]
async fn a_rehearsal_is_led_to_the_whole_version_and_not_back() {
    let mut machine = fetch::machine_of("0.1.0-rehearsal.88").await;
    hub("0.2.0").serve(&mut machine);
    let server = Server::of(&machine).await;
    server.hour().await;
    assert_eq!(
        server.says().as_deref(),
        Some("talia 0.1.0-rehearsal.88 (0.2.0 is ready)")
    );
    let (_, done) = server.update(&machine).await;
    done.unwrap();
    assert_eq!(installed(&machine), "2222222");

    let mut machine = fetch::machine_of("0.2.0").await;
    let hub = hub("0.1.0-rehearsal.999");
    let asked = Arc::clone(&hub.asked);
    hub.serve(&mut machine);
    let server = Server::of(&machine).await;
    server.hour().await;
    assert_eq!(server.says(), None);
    let named = json!({ "targetVersion": "0.1.0-rehearsal.999" });
    let refused = server.ask(named).await.unwrap_err();
    assert!(
        refused.starts_with("talia 0.2.0 is the newest version that is ready here."),
        "{refused}"
    );
    assert_eq!(
        asked.lock().unwrap().len(),
        1,
        "the list, and none of its files"
    );
    assert_eq!(installed(&machine), "1111111");
}

/// talia's app is newer already, and nobody waits for the hour.
#[tokio::test]
async fn a_press_that_names_a_newer_release_fetches_it_at_once() {
    let machine = machine().await;
    let server = Server::of(&machine).await;
    assert_eq!(server.says(), None);
    assert_eq!(
        Value::Object(server.updates().installation()),
        json!({ "release": "0.1.0", "updatesTo": "newest" })
    );
    // What is no newer release of its channel does not even make it look.
    for target in [
        "0.1.0",
        "0.0.9",
        SPEAKS,
        "0.2.0-nightly.20261223.1",
        "../0.2.0",
    ] {
        let refused = server.ask(json!({ "targetVersion": target })).await;
        let refused = refused.unwrap_err();
        assert!(
            refused.starts_with("talia 0.1.0 is the newest version that is ready here."),
            "{target}: {refused}"
        );
        assert!(!waiting(&machine));
    }
    // One that GitHub does not have, while an older one is there: that is kept.
    let missing = server.ask(json!({ "targetVersion": "0.3.0" })).await;
    assert_eq!(
        missing.unwrap_err(),
        "talia 0.3.0 is not among the releases yet. Nothing was changed."
    );
    assert_eq!(installed(&machine), "1111111");
    assert!(server.says().is_some());

    let machine = self::machine().await;
    let server = Server::of(&machine).await;
    // Two at once fetch it once, and a stage before the press is enough.
    let staged = || server.ask(json!({ "targetVersion": "0.2.0", "stageOnly": true }));
    let (one, two) = tokio::join!(staged(), staged());
    one.unwrap();
    two.unwrap();
    assert!(waiting(&machine));
    assert_eq!(installed(&machine), "1111111");
    server.update(&machine).await.1.unwrap();
    assert_eq!(installed(&machine), "2222222");

    // Without the stage, by one press. A newer one than was named is as good.
    let machine = self::machine().await;
    let server = Server::of(&machine).await;
    let (around, _, told) = held(&machine, Duration::from_secs(2));
    let pressing = async {
        let pressed = server.ask(json!({ "targetVersion": "0.1.9" })).await;
        told.cancel();
        pressed
    };
    let (done, ()) = tokio::join!(pressing, outside(&machine, &around));
    assert_eq!(done.unwrap()["targetVersion"], SPEAKS);
    assert_eq!(installed(&machine), "2222222");
}

/// The hour brought a newer one than the app has heard of, and says so only when
/// it connects again.
#[tokio::test]
async fn a_press_that_names_an_older_one_than_waits_gets_the_one_that_waits() {
    let machine = machine().await;
    let server = Server::of(&machine).await;
    server.hour().await;
    assert_eq!(
        server.says().as_deref(),
        Some("talia 0.1.0 (0.2.0 is ready)")
    );
    let staged = json!({ "targetVersion": "0.1.9", "stageOnly": true });
    server.ask(staged).await.unwrap();
    let (around, _, told) = held(&machine, Duration::from_secs(2));
    let pressing = async {
        let pressed = server.ask(json!({ "targetVersion": "0.1.9" })).await;
        told.cancel();
        pressed
    };
    let (done, ()) = tokio::join!(pressing, outside(&machine, &around));
    done.unwrap();
    assert_eq!(installed(&machine), "2222222");
}

/// GitHub's list `lists` times without this server's file, and then with it. The
/// release came out so many minutes ago.
async fn still_published(lists: usize, minutes: i64) -> (Machine, Arc<Mutex<Vec<fetch::Asked>>>) {
    let mut machine = fetch::machine().await;
    let mut hub = hub("0.2.0");
    let at = DateTimeUtc::now(&SystemClock::new()).millis() - minutes * 60_000;
    let mut whole = hub.pages.remove(0);
    whole[0]["published_at"] = json!(DateTimeUtc::from_millis(at).unwrap().format_iso());
    let mut lacks = whole.clone();
    let files = lacks[0]["assets"].as_array_mut().unwrap();
    files.retain(|file| file["name"] != fetch::NAME);
    hub.pages = vec![lacks; lists];
    hub.pages.push(whole);
    let asked = Arc::clone(&hub.asked);
    hub.serve(&mut machine);
    (machine, asked)
}

#[tokio::test]
async fn a_press_waits_for_the_files_of_a_release_that_is_minutes_old() {
    let named = json!({ "targetVersion": "0.2.0", "stageOnly": true });
    let lacks = "talia 0.2.0 was not installed: its release has no talia-linux-x64.tar.gz, \
                 which may still be on its way: try again in a few minutes. Nothing was changed.";

    let (machine, _) = still_published(3, 1).await;
    let server = Server::of(&machine).await;
    let (seen, done) = server.press_with(named.clone()).await;
    done.unwrap();
    let waits = json!({ "type": "progress", "stage": "downloading",
        "note": "Its files are being published…" });
    assert_eq!(seen.iter().filter(|step| **step == waits).count(), 3);
    assert!(server.says().is_some());

    // Not for ever, and not for one that is older.
    for (lists, minutes, asks) in [(20, 1, 11), (1, 60, 1)] {
        let (machine, asked) = still_published(lists, minutes).await;
        let server = Server::of(&machine).await;
        let (_, done) = server.press_with(named.clone()).await;
        assert_eq!(done.unwrap_err(), lacks);
        assert_eq!(asked.lock().unwrap().len(), asks);
        assert!(is_untouched(&machine));
    }
}

/// The checks are those of the hourly look, and the person reads what failed.
#[tokio::test]
async fn a_press_installs_nothing_that_the_look_would_not_keep() {
    let mut machine = fetch::machine().await;
    let mut hub = hub("0.2.0");
    hub.files.get_mut(&1).unwrap()[100] ^= 1;
    hub.serve(&mut machine);
    let server = Server::of(&machine).await;
    // Again after the first time: somebody can have repaired it.
    for _ in 0..2 {
        let refused = server.ask(json!({ "targetVersion": "0.2.0" })).await;
        let refused = refused.unwrap_err();
        assert!(
            refused.contains("is not the file of the release"),
            "{refused}"
        );
        assert_eq!(server.says(), None);
        assert!(is_untouched(&machine));
        assert_eq!(count(&machine, "systemd-run"), 0);
        // For a client that lost the connection meanwhile.
        let outcome = server.updates().outcome().unwrap();
        assert_eq!(outcome["id"], journal(&machine)["id"]);
        assert_eq!(outcome["status"], "failed");
        assert_eq!(outcome["reason"], refused);
    }
}

/// What systemd is asked for: one unit of its own, without a shell.
#[tokio::test]
async fn the_program_outside_is_a_unit_of_its_own_and_knows_only_the_id() {
    let machine = machine().await;
    let server = Server::of(&machine).await;
    server.hour().await;
    server.update(&machine).await.1.unwrap();
    let calls = machine.calls();
    let call = calls
        .iter()
        .find(|call| call.starts_with("systemd-run"))
        .unwrap();
    let home = machine.home().display();
    let path = machine.bin().display().to_string();
    let id = journal(&machine)["id"].as_str().unwrap().to_owned();
    assert_eq!(
        *call,
        format!(
            "systemd-run --user --unit=talia-update.service --description=An update of talia \
             --collect --quiet --no-ask-password --service-type=exec --property=Restart=on-failure \
             --property=RestartSec=2 --property=StartLimitIntervalSec=3600 \
             --property=StartLimitBurst=5 --property=OnFailure=talia.service --setenv=HOME={home} \
             --setenv=PATH={path} -- {home}/.local/share/talia-apps/1111111/talia service \
             finish-update {id}"
        )
    );
}

/// launchd has no unit of its own for that: a job from a file with the logs.
#[tokio::test]
async fn on_a_mac_a_job_of_its_own_does_it() {
    let machine = mac().await;
    let server = Server::of(&machine).await;
    server.hour().await;
    server.update(&machine).await.1.unwrap();
    assert_eq!(installed(&machine), "2222222");
    let id = journal(&machine)["id"].as_str().unwrap().to_owned();
    let next = Server::of(&machine).await;
    assert_eq!(next.updates().outcome().unwrap()["status"], "committed");

    // As Apple's own reader of these files has it.
    let read = std::process::Command::new("python3")
        .args([
            "-I",
            "-c",
            "import json, plistlib, sys; print(json.dumps(plistlib.load(open(sys.argv[1], 'rb'))))",
        ])
        .arg(machine.bin().join("update.plist"))
        .output()
        .unwrap();
    let job: Value = serde_json::from_slice(&read.stdout).unwrap();
    let home = machine.home().display().to_string();
    let log = format!("{home}/.talia/userdata/logs/update.log");
    assert_eq!(
        job,
        json!({
            "Label": "dev.talialabs.talia.update",
            "ProgramArguments": [
                format!("{home}/.local/share/talia-apps/1111111/talia"),
                "service", "finish-update", id,
            ],
            "EnvironmentVariables": { "PATH": machine.bin() },
            "WorkingDirectory": home,
            "RunAtLoad": true,
            "KeepAlive": { "SuccessfulExit": false },
            "ProcessType": "Interactive",
            "StandardOutPath": log,
            "StandardErrorPath": log,
        })
    );

    let machine = mac().await;
    let server = Server::of(&machine).await;
    server.hour().await;
    machine.set("bad", "talia-app");
    server.update(&machine).await.1.unwrap();
    // Neither starts, by this script: the reason names both.
    let why = journal(&machine);
    assert_eq!(why["status"], "failed", "{why}");
    assert!(
        why["reason"]
            .as_str()
            .unwrap()
            .contains("does not start any more either"),
        "{why}"
    );
}

#[tokio::test]
async fn one_that_dies_at_its_start_makes_room_and_the_person_reads_why() {
    let machine = machine().await;
    database(&state(&machine), HEAD).await;
    let server = Server::of(&machine).await;
    server.hour().await;
    let offered = server.says();
    machine.set("bad-version", "2222222");
    machine.set("journal", "it is broken\n");
    let (seen, _) = server.update(&machine).await;
    assert_eq!(seen[..2], stages(&machine));
    assert_eq!(installed(&machine), "1111111");
    assert_eq!(count(&machine, "restart talia.service"), 2);
    assert_eq!(last_migration(&state(&machine)).unwrap(), Some(HEAD));

    // The version from before starts again: it offers the same, because a client
    // forgets what failed when the version changes.
    let again = Server::of(&machine).await;
    assert_eq!(again.says(), offered);
    let outcome = again.updates().outcome().unwrap();
    assert_eq!(outcome["status"], "rolled-back");
    let why = outcome["reason"].as_str().unwrap();
    assert!(
        why.contains("does not start:\n  it is broken")
            && why.ends_with("The version before runs again."),
        "{why}"
    );
    // Upstream's own version, which it is a server for, is no version of talia.
    assert!(!why.contains(SPEAKS), "{why}");
}

#[tokio::test]
async fn one_that_never_gets_ready_makes_room_with_its_database() {
    let mut machine = fetch::machine().await;
    let state = state(&machine);
    database(&state, HEAD - 1).await;
    let folder = tempfile::tempdir().unwrap();
    of_release(&package_with(folder.path(), "2222222", HEAD), "0.2.0");
    hub_with("0.2.0", packed(folder.path(), "talia-linux-x64")).serve(&mut machine);
    let server = Server::of(&machine).await;
    server.hour().await;

    let migrated = machine.bin().join("migrated");
    std::fs::create_dir(&migrated).unwrap();
    database(&StateDir::new(&migrated), HEAD).await;
    machine.set("migrated/number", &HEAD.to_string());
    machine.set("mute-version", "2222222");
    // Its client was told that the service restarts, and hears the end from the
    // version that runs then.
    server.update(&machine).await.1.unwrap();
    assert_eq!(installed(&machine), "1111111");
    assert_eq!(last_migration(&state).unwrap(), Some(HEAD - 1));
    let outcome = Server::of(&machine).await.updates().outcome().unwrap();
    assert_eq!(outcome["status"], "rolled-back");
    let why = outcome["reason"].as_str().unwrap();
    assert!(why.contains("It was not ready in 27 minutes."), "{why}");
}

/// A newer version can have a part that this one does not know. Going forward
/// that is for the newer one to know; the way back must not end at it.
#[tokio::test]
async fn a_part_that_the_old_version_does_not_know_does_not_stop_the_way_back() {
    let mut machine = fetch::machine().await;
    let folder = tempfile::tempdir().unwrap();
    of_release(&package(folder.path(), "2222222"), "0.2.0");
    std::fs::write(folder.path().join("a-new-part"), "x").unwrap();
    hub_with("0.2.0", packed(folder.path(), "talia-linux-x64")).serve(&mut machine);
    let server = Server::of(&machine).await;
    server.hour().await;
    machine.set("bad-version", "2222222");
    server.update(&machine).await.1.unwrap();
    assert_eq!(journal(&machine)["status"], "rolled-back");
    assert_eq!(installed(&machine), "1111111");
    assert!(apps(&machine).join("2222222/a-new-part").exists());
}

/// Where it was killed, by what the journal says then.
#[tokio::test]
async fn a_program_outside_that_was_killed_goes_on() {
    for killed in ["pending", "begun", "installed", "installed-and-bad"] {
        let machine = machine().await;
        let server = Server::of(&machine).await;
        server.hour().await;
        let id = pressed(&machine, &server).await;
        let (status, is_bad) = match killed {
            "installed-and-bad" => ("installed", true),
            status => (status, false),
        };
        leave(&machine, status, None);
        if status == "installed" {
            install(&machine, "2222222", "0.2.0", HEAD);
            // Which this version does not know.
            std::fs::write(apps(&machine).join("2222222/a-new-part"), "x").unwrap();
        }
        if is_bad {
            machine.set("bad-version", "2222222");
        }

        finish(&machine, &id).await.unwrap();
        let (version, status) = match is_bad {
            true => ("1111111", "rolled-back"),
            false => ("2222222", "committed"),
        };
        assert_eq!(installed(&machine), version, "{killed}");
        assert_eq!(journal(&machine)["status"], status, "{killed}");
        assert_eq!(waiting(&machine), is_bad, "{killed}");
        let running = std::fs::read_to_string(machine.bin().join("state")).unwrap();
        assert!(running.contains("SubState=running"), "{killed}: {running}");
        // Once more: it is over.
        let starts = count(&machine, "restart talia.service");
        assert_eq!(finish(&machine, &id).await.unwrap(), NOTHING);
        assert_eq!(count(&machine, "restart talia.service"), starts);
    }
}

/// The same with a database that the new version changes, which the way back
/// has to undo by what the journal says of the time before.
#[tokio::test]
async fn a_way_back_after_an_interruption_brings_the_database_back() {
    for killed in [
        "begun",
        "installed",
        "going-back",
        "going-back-with-database",
    ] {
        let mut machine = fetch::machine().await;
        let state = state(&machine);
        database(&state, HEAD - 1).await;
        let folder = tempfile::tempdir().unwrap();
        of_release(&package_with(folder.path(), "2222222", HEAD), "0.2.0");
        hub_with("0.2.0", packed(folder.path(), "talia-linux-x64")).serve(&mut machine);
        let server = Server::of(&machine).await;
        server.hour().await;
        let id = pressed(&machine, &server).await;
        let status = match killed {
            "going-back-with-database" => "going-back",
            status => status,
        };
        leave(&machine, status, Some(HEAD - 1));
        machine.set("bad-version", "2222222");
        let migrated = machine.bin().join("migrated");
        std::fs::create_dir(&migrated).unwrap();
        database(&StateDir::new(&migrated), HEAD).await;
        if killed == "begun" {
            // Killed before the new version was there: that changes it later.
            machine.set("migrated/number", &HEAD.to_string());
        } else {
            install(&machine, "2222222", "0.2.0", HEAD);
        }
        if ["installed", "going-back"].contains(&killed) {
            let data = machine.base_dir().join("userdata");
            let copy = data.join(format!("statev2.sqlite.before-{HEAD}"));
            std::fs::rename(state.database(), copy).unwrap();
            std::fs::copy(migrated.join("statev2.sqlite"), state.database()).unwrap();
            assert_eq!(last_migration(&state).unwrap(), Some(HEAD));
        }
        if killed != "begun" {
            std::fs::remove_dir_all(migrated).unwrap();
        }
        if status == "going-back" {
            machine.set("state", "ActiveState=inactive\n");
        }

        finish(&machine, &id).await.unwrap();
        assert_eq!(journal(&machine)["status"], "rolled-back", "{killed}");
        assert_eq!(installed(&machine), "1111111", "{killed}");
        assert_eq!(last_migration(&state).unwrap(), Some(HEAD - 1), "{killed}");
        let running = std::fs::read_to_string(machine.bin().join("state")).unwrap();
        assert!(running.contains("SubState=running"), "{killed}: {running}");
    }
}

const NOTHING: &str = "There is nothing to finish.\n";

/// Lets the way back fail once, or always.
#[tokio::test]
async fn a_way_back_that_fails_is_tried_again_and_ends_with_a_talia_that_was_started() {
    for once in [true, false] {
        let machine = machine().await;
        let server = Server::of(&machine).await;
        server.hour().await;
        let id = pressed(&machine, &server).await;
        machine.set("bad-version", "2222222");
        machine.set("at-stop", "rm -f \"$here/python3\"\n");
        let python = machine.bin().join("python3");
        let real = std::fs::read_link(&python).unwrap();
        let why = finish(&machine, &id).await.unwrap_err();
        assert!(why.contains("needs python3"), "{why}");
        assert_eq!(journal(&machine)["status"], "going-back");
        // Without it nothing is stopped once more.
        let stops = count(&machine, "stop talia.service");
        finish(&machine, &id).await.unwrap_err();
        assert_eq!(count(&machine, "stop talia.service"), stops);

        if once {
            std::fs::remove_file(machine.bin().join("at-stop")).unwrap();
            std::os::unix::fs::symlink(&real, &python).unwrap();
            let said = finish(&machine, &id).await.unwrap();
            assert_eq!(said, "The version before runs again.\n");
            assert_eq!(installed(&machine), "1111111");
            assert_eq!(journal(&machine)["status"], "rolled-back");
            assert_eq!(finish(&machine, &id).await.unwrap(), NOTHING);
            continue;
        }
        for _ in 2..4 {
            finish(&machine, &id).await.unwrap_err();
        }
        let starts = count(&machine, "restart talia.service");
        finish(&machine, &id).await.unwrap();
        let outcome = server.updates().outcome().unwrap();
        assert_eq!(outcome["status"], "failed");
        let why = outcome["reason"].as_str().unwrap();
        assert!(why.contains("That was tried 5 times."), "{why}");
        assert_eq!(count(&machine, "restart talia.service"), starts + 1);
        assert_eq!(finish(&machine, &id).await.unwrap(), NOTHING);
    }
}

/// A new version runs, badly, and nobody could go back from it.
#[tokio::test]
async fn without_python_nothing_is_stopped_for_a_way_back() {
    let machine = machine().await;
    let server = Server::of(&machine).await;
    server.hour().await;
    let id = pressed(&machine, &server).await;
    machine.set("bad-version", "2222222");
    machine.set("at-restart", "rm -f \"$here/python3\"\n");
    for _ in 1..5 {
        finish(&machine, &id).await.unwrap_err();
    }
    // The fifth is the last: launchd would go on for ever.
    finish(&machine, &id).await.unwrap();
    assert_eq!(count(&machine, "stop talia.service"), 0);
    assert_eq!(journal(&machine)["status"], "installed");
}

#[tokio::test]
async fn a_version_that_cannot_be_started_makes_room() {
    let machine = machine().await;
    let server = Server::of(&machine).await;
    server.hour().await;
    machine.set("unstartable", "2222222");
    server.update(&machine).await.1.unwrap();
    assert_eq!(installed(&machine), "1111111");
    let outcome = Server::of(&machine).await.updates().outcome().unwrap();
    assert_eq!(outcome["status"], "rolled-back");
    let why = outcome["reason"].as_str().unwrap();
    assert!(why.contains("it cannot be started"), "{why}");
}

/// The machine went down on the way back, and the new version starts with it.
#[tokio::test]
async fn no_server_says_that_the_version_before_runs_when_it_is_another() {
    let machine = machine().await;
    let server = Server::of(&machine).await;
    server.hour().await;
    pressed(&machine, &server).await;
    leave(&machine, "going-back", None);
    let before = server.updates().outcome().unwrap();
    assert_eq!(before["status"], "rolled-back");
    install(&machine, "2222222", "0.2.0", HEAD);
    let outcome = Server::of(&machine).await.updates().outcome().unwrap();
    assert_eq!(outcome["status"], "failed");
    let why = outcome["reason"].as_str().unwrap();
    assert!(why.ends_with("Now talia 0.2.0 runs."), "{why}");
}

#[tokio::test]
async fn an_update_that_is_over_or_of_another_id_is_not_done_again() {
    let machine = machine().await;
    let server = Server::of(&machine).await;
    server.hour().await;
    let id = pressed(&machine, &server).await;
    assert_eq!(finish(&machine, "another-id").await.unwrap(), NOTHING);
    assert_eq!(journal(&machine)["status"], "pending");

    // Went back, and then somebody installed a newer version in a terminal.
    leave(&machine, "rolled-back", None);
    install(&machine, "3333333", "0.3.0", HEAD);
    let calls = machine.calls().len();
    assert_eq!(finish(&machine, &id).await.unwrap(), NOTHING);
    let changes = |call: &String| !call.contains("show");
    assert!(!machine.calls()[calls..].iter().any(changes));

    // The same while it was not over.
    for status in ["begun", "installed", "going-back"] {
        leave(&machine, status, None);
        let said = finish(&machine, &id).await.unwrap();
        assert!(said.starts_with("Another version was installed"), "{said}");
        assert_eq!(journal(&machine)["status"], "failed", "{status}");
        assert_eq!(installed(&machine), "3333333", "{status}");
        assert!(!machine.calls()[calls..].iter().any(changes));
    }
}

#[tokio::test]
async fn a_second_program_outside_leaves_the_journal_of_the_first_alone() {
    let machine = machine().await;
    let server = Server::of(&machine).await;
    server.hour().await;
    let id = pressed(&machine, &server).await;
    let lock = std::fs::File::open(apps(&machine).join(".lock")).unwrap();
    lock.lock().unwrap();
    for status in ["begun", "installed", "going-back"] {
        leave(&machine, status, None);
        finish(&machine, &id).await.unwrap_err();
        assert_eq!(journal(&machine)["status"], status);
    }

    // The first is done while the second waits for its turn.
    let (around, waits, go_on) = held(&machine, Duration::from_millis(500));
    // The first server follows its update and asks systemd about it, when it
    // pleases: only what the second program asks counts.
    let (around, asked) = noted(&machine, around);
    let mut second = std::pin::pin!(finish_with(&around, &id));
    tokio::select! {
        done = &mut second => panic!("{done:?}"),
        () = waits.notified() => {}
    }
    leave(&machine, "committed", None);
    let calls = asked();
    assert!(!calls.is_empty());
    drop(lock);
    go_on.cancel();
    assert_eq!(second.await.unwrap(), NOTHING);
    assert_eq!(asked(), calls);
}

/// 0.1.0 runs, and somebody has installed 0.3.0 without a restart.
#[tokio::test]
async fn a_press_never_brings_an_older_version_than_the_installed_one() {
    let machine = machine().await;
    let server = Server::of(&machine).await;
    server.hour().await;
    let id = pressed(&machine, &server).await;
    let own = around(&machine);
    install(&machine, "3333333", "0.3.0", HEAD);
    finish(&machine, &id).await.unwrap();
    is_over(&machine);
    assert_eq!(installed(&machine), "3333333");
    let why = journal(&machine);
    assert_eq!(why["status"], "failed");
    assert_eq!(
        why["reason"],
        "talia 0.2.0 is not newer than the installed version."
    );
    assert_eq!(count(&machine, "restart talia.service"), 0);

    // Neither is it offered, by the one that runs or by its next start.
    let again = Server::with(&machine, own.clone(), true).await;
    assert_eq!(again.says(), None);
    while server.says().is_some() {
        tokio::task::yield_now().await;
    }
    server.hour().await;
    assert!(!waiting(&machine));
    // One of another channel is not, either.
    for (version, is_offered) in [("0.4.0-nightly.20261223.1", false), ("0.4.0", true)] {
        let about = json!({ "version": version, "speaks": SPEAKS, "files": {} });
        let folder = apps(&machine).join(".waiting");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("release.json"), about.to_string()).unwrap();
        let next = Server::with(&machine, own.clone(), true).await;
        assert_eq!(next.says().is_some(), is_offered, "{version}");
    }
}

/// Its makers took 0.2.0 back while it waited here.
#[tokio::test]
async fn a_withdrawn_release_is_neither_offered_nor_installed() {
    let older = fetch::hub("0.1.0").pages.remove(0);
    for after in [older, json!([])] {
        let withdrawn = |looks: usize| {
            let mut hub = hub("0.2.0");
            let there = hub.pages[0].clone();
            hub.pages = vec![there; looks];
            hub.pages.push(after.clone());
            hub
        };
        // The next look sees it.
        let mut machine = fetch::machine().await;
        withdrawn(1).serve(&mut machine);
        let server = Server::of(&machine).await;
        server.hour().await;
        assert!(server.says().is_some());
        server.hour().await;
        assert_eq!(server.says(), None);
        assert!(!waiting(&machine));
        assert_eq!(Server::of(&machine).await.says(), None);

        // Somebody presses before that.
        for stage_only in [false, true] {
            let mut machine = fetch::machine().await;
            withdrawn(1).serve(&mut machine);
            let server = Server::of(&machine).await;
            server.hour().await;
            let press = json!({ "targetVersion": SPEAKS, "stageOnly": stage_only });
            let refused = tokio::select! {
                asked = server.ask(press) => asked.unwrap_err(),
                id = handed(&machine) => panic!("{id} is installed"),
            };
            assert_eq!(
                refused,
                "talia 0.2.0 was withdrawn by its makers. Nothing was changed."
            );
            assert_eq!(server.says(), None);
            assert!(is_untouched(&machine));
        }
    }

    // GitHub that does not answer says nothing of it.
    let mut machine = machine().await;
    Server::of(&machine).await.hour().await;
    machine.around.stand_in = Some("http://127.0.0.1:9".to_owned());
    let server = Server::of(&machine).await;
    server.hour().await;
    assert!(server.says().is_some());
    server.update(&machine).await.1.unwrap();
    assert_eq!(installed(&machine), "2222222");
}

/// A power cut or a disk can do that.
#[tokio::test]
async fn a_file_that_changed_while_it_waited_is_not_installed_and_fetched_again() {
    for file in ["web/index.html", "talia"] {
        let machine = machine().await;
        let server = Server::of(&machine).await;
        server.hour().await;
        let path = apps(&machine).join(".waiting/package").join(file);
        std::fs::write(&path, "").unwrap();
        server.hour().await;
        assert!(server.says().is_some());
        assert_ne!(std::fs::read(&path).unwrap(), b"", "{file}");

        // Between the press and the program outside.
        let id = pressed(&machine, &server).await;
        std::fs::write(&path, "").unwrap();
        finish(&machine, &id).await.unwrap();
        is_over(&machine);
        assert_eq!(installed(&machine), "1111111");
        assert_eq!(count(&machine, "restart talia.service"), 0);
        let why = journal(&machine);
        assert_eq!(why["status"], "failed");
        let why = why["reason"].as_str().unwrap();
        assert!(why.contains("its files have changed"), "{why}");
        assert!(!waiting(&machine));
    }
}

#[tokio::test]
async fn nobody_stops_the_service_while_an_update_is_at_work() {
    let machine = machine().await;
    let server = Server::of(&machine).await;
    server.hour().await;
    let id = pressed(&machine, &server).await;
    leave(&machine, "installed", None);
    let calls = machine.calls().len();
    for command in [
        Command::Stop,
        Command::Restart,
        Command::Uninstall,
        Command::RemoveAll { yes: true },
        machine.install(),
    ] {
        let what = format!("{command:?}");
        let why = machine.run(command).await.unwrap_err().to_string();
        assert!(
            why.starts_with("talia 0.2.0 is being installed"),
            "{what}: {why}"
        );
    }
    let changes = |call: &String| !call.contains("show");
    assert!(!machine.calls()[calls..].iter().any(changes));

    // One that systemd has given up holds nobody up.
    is_over(&machine);
    machine.run(Command::Uninstall).await.unwrap();
    let said = finish(&machine, &id).await.unwrap();
    assert!(said.starts_with("talia is not installed as a service"));
}

#[tokio::test]
async fn a_server_with_other_data_than_the_service_updates_nothing() {
    let machine = machine().await;
    let server = Server::of(&machine).await;
    server.hour().await;
    let data = machine.home().join("other");
    let other = Server::with_data(&machine, data, around(&machine), true).await;
    let refused = other.ask(json!({ "targetVersion": SPEAKS })).await;
    assert_eq!(refused.unwrap_err(), CANNOT);
    assert_eq!(count(&machine, "systemd-run"), 0);
}

/// A database that could not be read for a moment says nothing of the release.
#[tokio::test]
async fn what_can_pass_does_not_count_against_a_release() {
    let machine = machine().await;
    let file = state(&machine).database();
    std::fs::write(&file, "x".repeat(5000)).unwrap();
    let server = Server::of(&machine).await;
    server.hour().await;
    assert_eq!(server.says(), None);
    std::fs::remove_file(file).unwrap();
    server.hour().await;
    assert!(server.says().is_some());
}

#[tokio::test]
async fn only_one_update_at_a_time() {
    let machine = machine().await;
    let server = Server::of(&machine).await;
    server.hour().await;

    // Somebody installs in a terminal.
    let lock = std::fs::File::open(apps(&machine).join(".lock")).unwrap();
    lock.lock().unwrap();
    let busy = server
        .ask(json!({ "targetVersion": SPEAKS }))
        .await
        .unwrap_err();
    assert!(!busy.contains("ended without"), "{busy}");
    assert_eq!(count(&machine, "systemd-run"), 0);
    drop(lock);

    // Two clients press.
    let second = async {
        let id = handed(&machine).await;
        for stage_only in [false, true] {
            let refused = server.ask(json!({ "targetVersion": SPEAKS, "stageOnly": stage_only }));
            assert_eq!(
                refused.await.unwrap_err(),
                "A server update is already in progress."
            );
        }
        finish(&machine, &id).await
    };
    let ((_, done), finished) = tokio::join!(server.press(), second);
    done.unwrap();
    finished.unwrap();
    assert_eq!(count(&machine, "systemd-run"), 1);
    assert_eq!(installed(&machine), "2222222");
}

#[tokio::test]
async fn a_client_cannot_choose_what_is_installed() {
    let machine = machine().await;
    let server = Server::of(&machine).await;
    server.hour().await;
    let nightly = "0.1.18-nightly.20261223.1";
    for target in [nightly, "0.0.9", "0.1.0", "../../x", "", "latest"] {
        let refused = server
            .ask(json!({ "targetVersion": target }))
            .await
            .unwrap_err();
        assert!(
            refused.starts_with("talia 0.2.0 is what is ready here, not "),
            "{refused}"
        );
    }
    // A package that was changed while it waited.
    let web = apps(&machine).join(".waiting/package/VERSION");
    std::fs::write(web, "talia 3333333\nrelease 0.3.0\n").unwrap();
    let refused = server
        .ask(json!({ "targetVersion": SPEAKS }))
        .await
        .unwrap_err();
    assert!(refused.contains("is not whole any more"), "{refused}");
    assert_eq!(count(&machine, "systemd-run"), 0);
    assert_eq!(installed(&machine), "1111111");
    // It is fetched again.
    server.hour().await;
    server.update(&machine).await.1.unwrap();
    assert_eq!(installed(&machine), "2222222");
}

#[tokio::test]
async fn systemd_that_does_not_take_it_is_said_and_the_next_press_works() {
    let machine = machine().await;
    let server = Server::of(&machine).await;
    server.hour().await;
    machine.set("no-run", "");
    let (seen, refused) = server.press().await;
    assert_eq!(
        refused.unwrap_err(),
        "systemd did not start the update: it is too busy"
    );
    assert_eq!(seen, stages(&machine)[..1]);
    assert_eq!(server.updates().outcome().unwrap()["status"], "failed");
    std::fs::remove_file(machine.bin().join("no-run")).unwrap();

    // Taken, and then it ends without having done anything, as when it was
    // killed too often.
    let gone = async {
        handed(&machine).await;
        machine.set("updater", "ActiveState=failed\n");
    };
    let ((_, refused), ()) = tokio::join!(server.press(), gone);
    let refused = refused.unwrap_err();
    assert!(
        refused.contains("ended before it was done. The version from before runs."),
        "{refused}"
    );
    assert_eq!(installed(&machine), "1111111");

    server.update(&machine).await.1.unwrap();
    assert_eq!(installed(&machine), "2222222");
}

/// The client was told that the server restarts, and it did not.
#[tokio::test]
async fn a_client_that_waits_for_the_restart_hears_when_there_is_none() {
    let machine = machine().await;
    let server = Server::of(&machine).await;
    server.hour().await;
    machine.set("fail-restart", "");
    server.update(&machine).await.1.unwrap();
    while server.heard.0.lock().unwrap().is_empty() {
        tokio::task::yield_now().await;
    }
    let heard = server.heard.0.lock().unwrap().clone();
    let (kind, ready) = &heard[0];
    assert_eq!(kind, "ready");
    assert_eq!(ready["environment"], json!({ "label": "here" }));
    let outcome = &ready["updateOutcome"];
    assert_eq!(outcome["status"], "rolled-back");
    let why = outcome["reason"].as_str().unwrap();
    assert!(why.contains("it is too busy"), "{why}");
    assert_eq!(installed(&machine), "1111111");
}

/// They were only told that an update is in progress: the next `ready` is all they get.
#[tokio::test]
async fn whoever_pressed_second_hears_that_the_update_failed() {
    let last = |server: &Server| server.heard.0.lock().unwrap().last().cloned();
    let machine = machine().await;
    let server = Server::of(&machine).await;
    server.hour().await;

    // Its program ended without having done anything.
    let gone = async {
        handed(&machine).await;
        let second = server.press().await.1.unwrap_err();
        assert_eq!(second, "A server update is already in progress.");
        assert_eq!(last(&server), None);
        machine.set("updater", "ActiveState=failed\n");
    };
    let ((_, refused), ()) = tokio::join!(server.press(), gone);
    let refused = refused.unwrap_err();
    let (kind, ready) = last(&server).expect("a word");
    assert_eq!(kind, "ready");
    assert_eq!(ready["updateOutcome"]["status"], "failed");
    assert_eq!(ready["updateOutcome"]["reason"], refused);

    // Before there was a program: the package was changed while it waited.
    let web = apps(&machine).join(".waiting/package/VERSION");
    std::fs::write(web, "talia 3333333\nrelease 0.3.0\n").unwrap();
    let refused = server.press().await.1.unwrap_err();
    assert!(refused.contains("is not whole any more"), "{refused}");
    let (_, next) = last(&server).expect("a word");
    assert_ne!(next["updateOutcome"]["id"], ready["updateOutcome"]["id"]);
    assert_eq!(next["updateOutcome"]["reason"], refused);
    assert_eq!(installed(&machine), "1111111");
}

async fn looked(change: impl FnOnce(&mut Hub)) -> (Machine, Server) {
    let mut machine = fetch::machine().await;
    let mut hub = hub("0.2.0");
    change(&mut hub);
    hub.serve(&mut machine);
    let server = Server::of(&machine).await;
    server.hour().await;
    (machine, server)
}

#[tokio::test]
async fn what_talia_update_refuses_is_never_offered_and_not_fetched_again() {
    // Another archive than GitHub and SHA256SUMS say.
    let (machine, server) = looked(|hub| {
        hub.files.get_mut(&1).unwrap()[100] ^= 1;
    })
    .await;
    assert_eq!(server.says(), None);
    assert!(is_untouched(&machine));

    // Another line in SHA256SUMS, which GitHub's digest fits.
    let asked = Arc::default();
    let (machine, server) = looked(|hub| {
        let archive = hub.files[&1].clone();
        let sums = fetch::sums_of(b"another archive");
        hub.pages = vec![fetch::listed("0.2.0", &archive, &sums)];
        hub.files.insert(2, sums.into_bytes());
        hub.asked = Arc::clone(&asked);
    })
    .await;
    assert_eq!(server.says(), None);
    assert!(is_untouched(&machine));
    let archives = |asked: &Arc<Mutex<Vec<fetch::Asked>>>| {
        let asked = asked.lock().unwrap();
        let archive = |one: &&fetch::Asked| one.path.ends_with("/assets/1");
        asked.iter().filter(archive).count()
    };
    let first = archives(&asked);
    server.hour().await;
    assert_eq!(archives(&asked), first, "refused once is enough");

    // An older one, and the same.
    for version in ["0.0.9", "0.1.0"] {
        let mut machine = fetch::machine().await;
        let hub = hub(version);
        let asked = Arc::clone(&hub.asked);
        hub.serve(&mut machine);
        let server = Server::of(&machine).await;
        server.hour().await;
        assert_eq!(server.says(), None, "{version}");
        assert_eq!(archives(&asked), 0, "{version}");
        assert!(is_untouched(&machine));
    }

    // One that cannot read the data that is here.
    let mut machine = fetch::machine().await;
    database(&state(&machine), HEAD).await;
    let folder = tempfile::tempdir().unwrap();
    of_release(&package_with(folder.path(), "2222222", HEAD - 1), "0.2.0");
    hub_with("0.2.0", packed(folder.path(), "talia-linux-x64")).serve(&mut machine);
    let server = Server::of(&machine).await;
    server.hour().await;
    assert_eq!(server.says(), None);
    assert!(is_untouched(&machine));
}

#[tokio::test]
async fn a_talia_that_nobody_may_update_offers_nothing_and_refuses() {
    let press = || json!({ "targetVersion": SPEAKS });
    let machine = machine().await;
    let release = around(&machine);
    // By hand; built from source; from a folder of its own; a preview.
    let by_hand = Server::with(&machine, release.clone(), false).await;
    let from_source = Around {
        own: "talia 1111111\nweb app 1234567\n".to_owned(),
        ..release.clone()
    };
    let elsewhere = package(&machine.home().join("elsewhere"), "1111111");
    let elsewhere = Around {
        program_file: Some(elsewhere.join("talia")),
        ..release.clone()
    };
    let in_app = package(&machine.home().join("talia.app/Contents/MacOS"), "1111111");
    let in_app = Around {
        program_file: Some(in_app.join("talia")),
        ..release.clone()
    };
    let preview = Around {
        own: "talia 1111111\nrelease 0.1.0-preview.20261222.1\n".to_owned(),
        ..release
    };
    let mut servers = vec![(by_hand, "started by hand")];
    for (around, why) in [
        (from_source, "built from source"),
        (elsewhere, "not the installed one"),
        (in_app, "part of the talia app"),
        (preview, "A preview does not"),
    ] {
        servers.push((Server::with(&machine, around, true).await, why));
    }
    for (server, why) in &servers {
        let installation = server.updates().installation();
        let said = installation["cannotUpdate"].as_str().unwrap();
        assert!(said.contains(why), "{said}");
        assert!(!installation.contains_key("updatesTo"));
        let named = server.ask(json!({ "targetVersion": "0.2.0" })).await;
        assert_eq!(named.unwrap_err(), CANNOT);
        assert!(server.app.start.is_empty(), "it does not even look");
        assert_eq!(server.says(), None);
        assert_eq!(server.ask(press()).await.unwrap_err(), CANNOT);
        let (seen, refused) = server.press().await;
        assert_eq!((seen, refused), (vec![], Err(CANNOT.to_owned())));
    }
    assert!(is_untouched(&machine));

    // The organisation of this machine.
    let policy = machine.around.root.join("etc/t3code");
    std::fs::create_dir_all(&policy).unwrap();
    let text = r#"{"organization":"Example","limits":{"updates":{"mode":"off"}}}"#;
    std::fs::write(policy.join("policy.json"), text).unwrap();
    let server = Server::of(&machine).await;
    server.hour().await;
    assert_eq!(server.says(), None);
    assert_eq!(
        server.ask(press()).await.unwrap_err(),
        "Example manages T3 Code updates."
    );
    let named = server.ask(json!({ "targetVersion": "0.2.0" })).await;
    assert_eq!(named.unwrap_err(), "Example manages T3 Code updates.");
    assert_eq!(
        server.updates().installation()["cannotUpdate"],
        "Example manages T3 Code updates."
    );
    assert!(is_untouched(&machine));
    // Its own address for updates, which has no talia.
    let mirror =
        r#"{"organization":"Example","limits":{"updates":{"feedUrl":"https://example.invalid/"}}}"#;
    std::fs::write(policy.join("policy.json"), mirror).unwrap();
    server.hour().await;
    assert_eq!(server.says(), None);
    assert!(is_untouched(&machine));
    // Also when it comes while a release waits.
    std::fs::rename(policy.join("policy.json"), policy.join("later")).unwrap();
    server.hour().await;
    assert!(server.says().is_some());
    std::fs::rename(policy.join("later"), policy.join("policy.json")).unwrap();
    server.hour().await;
    assert_eq!(server.says(), None);
}

/// Installed at a terminal while it waits: the package goes, and so it does
/// with the rest of talia.
#[tokio::test]
async fn what_waits_goes_when_nobody_needs_it() {
    let machine = machine().await;
    let server = Server::of(&machine).await;
    server.hour().await;
    assert!(waiting(&machine));
    told();
    fetch::update(&machine, fetch::asked_for()).await.unwrap();
    assert_eq!(installed(&machine), "2222222");
    let next = Server::of(&machine).await;
    assert_eq!(next.says(), None);
    next.hour().await;
    assert!(!waiting(&machine));

    let machine = self::machine().await;
    let server = Server::of(&machine).await;
    server.hour().await;
    assert!(waiting(&machine));
    let said = machine.run(Command::RemoveAll { yes: true }).await.unwrap();
    assert!(!apps(&machine).exists(), "{said}");
}

/// `offer.json` says what upstream's clients make of these sentences.
#[tokio::test]
async fn the_sentence_is_the_one_that_was_shown_to_upstreams_clients() {
    let recorded: Value = serde_json::from_str(include_str!("../upstream/offer.json")).unwrap();
    assert_eq!(recorded["app"], SPEAKS);
    let sentences: Vec<&str> = recorded["cases"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|case| case["version"].as_str()?.strip_prefix("talia "))
        .collect();
    assert_eq!(sentences.len(), 2);
    for sentence in sentences {
        let (own, waits) = sentence.split_once(" (").unwrap();
        let waits = waits.strip_suffix(" is ready)").unwrap();
        let mut machine = fetch::machine().await;
        let version = app(&machine).join("VERSION");
        std::fs::write(version, format!("talia 1111111\nrelease {own}\n")).unwrap();
        hub(waits).serve(&mut machine);
        let server = Server::of(&machine).await;
        server.hour().await;
        assert_eq!(server.says(), Some(format!("talia {sentence}")));
    }
}

/// `/proc` says that `parent` started this process, on this `terminal`.
async fn by_hand(machine: &Machine) -> Server {
    let arguments = vec!["serve".to_owned(), "--no-browser".to_owned()];
    let start = Start::new(arguments, machine.home().to_owned(), false);
    let serves = Serves::ByHand(start);
    Server::started(machine, machine.base_dir(), around(machine), serves).await
}

#[tokio::test]
async fn a_server_started_by_hand_updates_itself_only_where_nothing_else_holds_it() {
    let machine = fetch::machine_without_service();
    let own = std::process::id();
    let server = by_hand(&machine).await;
    let cannot = || {
        let said = server.updates().installation();
        let why = said
            .get("cannotUpdate")
            .map(|why| why.as_str().unwrap().to_owned());
        assert_eq!(
            why.is_none(),
            said.get("updatesTo") == Some(&json!("newest"))
        );
        why.unwrap_or_default()
    };
    let session = "/user.slice/user-1.slice/session-4.scope";
    // What cannot be read is no yes.
    assert!(cannot().starts_with("Something else"), "{}", cannot());
    for (parent, terminal, group, why) in [
        (1, 0, session, ""),
        // A machine without systemd.
        (1, 0, "/", ""),
        (
            1,
            34816,
            session,
            "talia was started by hand in a terminal there.",
        ),
        (
            77,
            0,
            session,
            "Something else on that machine started talia",
        ),
        (
            1,
            0,
            "/system.slice/mine.service",
            "Something else on that machine",
        ),
        (
            1,
            0,
            "/system.slice/docker-1f.scope",
            "Something else on that machine",
        ),
    ] {
        seen(&machine.around, own, parent, terminal, group);
        let said = cannot();
        assert!(
            said.starts_with(why) && said.is_empty() == why.is_empty(),
            "{group}: {said}"
        );
    }
    seen(&machine.around, own, 1, 0, session);
    let container = machine.around.root.join(".dockerenv");
    std::fs::write(&container, "").unwrap();
    assert!(
        cannot().starts_with("talia runs in a container"),
        "{}",
        cannot()
    );
    let refused = server
        .ask(json!({ "targetVersion": "0.2.0" }))
        .await
        .unwrap_err();
    assert!(
        refused.starts_with("talia runs in a container"),
        "{refused}"
    );
    std::fs::remove_file(&container).unwrap();
    // The program that has just put it there, for the moment that it still looks.
    let proc = machine.around.root.join("proc");
    seen(&machine.around, own, 77, 0, session);
    for other in ["supervisor\0talia\0", "/x/talia\0service\0status\0"] {
        std::fs::write(proc.join("77/cmdline"), other).unwrap();
        assert!(
            cannot().starts_with("Something else"),
            "{other}: {}",
            cannot()
        );
    }
    // Its mark is gone already.
    let words = "/x/talia\0service\0finish-by-hand\0one\0/x/.talia\0";
    std::fs::write(proc.join("77/cmdline"), words).unwrap();
    assert_eq!(cannot(), "");
    // An init that starts programs again itself.
    seen(&machine.around, own, 1, 0, "/");
    std::fs::write(proc.join("1/comm"), "init\n").unwrap();
    assert_eq!(cannot(), "");
    let table = machine.around.root.join("etc/inittab");
    std::fs::create_dir_all(table.parent().unwrap()).unwrap();
    let others = "::respawn:/sbin/getty\n#::respawn:/x/talia serve\ntl::once:/x/talia serve\n";
    std::fs::write(&table, others).unwrap();
    assert_eq!(cannot(), "");
    let ours = format!("{others}tl:2345:respawn:/x/talia serve\n");
    std::fs::write(&table, ours).unwrap();
    assert!(cannot().starts_with("Something else"), "{}", cannot());
    seen(&machine.around, own, 1, 0, session);
    std::fs::write(&container, "").unwrap();
    // The app's own note of what it started is enough.
    let note = machine.base_dir().join("ssh-launch/abc");
    std::fs::create_dir_all(&note).unwrap();
    std::fs::write(note.join("server.pid"), format!("{own}\n")).unwrap();
    assert_eq!(cannot(), "");
    // Two of them would share one installed version.
    let unit = machine.home().join(".config/systemd/user");
    std::fs::create_dir_all(&unit).unwrap();
    std::fs::write(unit.join("talia.service"), "").unwrap();
    assert!(
        cannot().contains("although its background service"),
        "{}",
        cannot()
    );
}

/// The server of release 0.1.0, which somebody started by hand and nothing else holds.
async fn of_somebody(there: &There) -> Server {
    let machine = &there.machine;
    let _ = std::fs::remove_dir_all(machine.base_dir().join("ssh-launch"));
    let own = std::process::id();
    machine.leave_record(own);
    seen(&machine.around, own, 1, 0, "/user.slice/session-4.scope");
    let of_new = std::fs::read_link(app(machine)).unwrap();
    link(machine, "talia-apps/1111111");
    let server = by_hand(machine).await;
    link(machine, of_new.to_str().unwrap());
    server
}

fn link(machine: &Machine, to: &str) {
    std::fs::remove_file(app(machine)).unwrap();
    std::os::unix::fs::symlink(to, app(machine)).unwrap();
}

/// A press, while the program outside does its part.
async fn press_by_hand(there: &There, server: &Server, target: &str) -> Vec<Value> {
    let machine = &there.machine;
    let outside = async {
        let file = machine.bin().join("handed");
        let words = loop {
            match std::fs::read_to_string(&file) {
                Ok(words) if words.ends_with('\n') => break words,
                _ => tokio::time::sleep(Duration::from_millis(5)).await,
            }
        };
        let (id, folder) = words.trim().split_once(' ').unwrap();
        assert_eq!(folder, machine.base_dir().display().to_string());
        let around = is_of(there);
        let finish = Command::FinishByHand {
            id: id.to_owned(),
            base_dir: folder.into(),
        };
        let done = talia_service::run(finish, &around).await;
        machine.set("done", "");
        done.map_err(|why| why.to_string())
    };
    let press = server.press_with(json!({ "targetVersion": target }));
    let ((seen, pressed), done) = tokio::join!(press, outside);
    done.unwrap();
    pressed.unwrap();
    assert_eq!(seen.last().unwrap()["type"], "complete");
    seen
}

fn last_started(machine: &Machine) -> String {
    let started = std::fs::read_to_string(machine.bin().join("started")).unwrap();
    started.lines().last().unwrap().to_owned()
}

/// As it was started, on the port that its clients know.
fn of_version(machine: &Machine, commit: &str) -> String {
    format!(
        "{commit} {} serve --no-browser --port 0 --port {}",
        machine.home().canonicalize().unwrap().display(),
        machine.port
    )
}

#[tokio::test]
async fn a_server_started_by_hand_is_replaced_by_a_press() {
    let mut there = There::new(READY).await;
    // Only 0.1.0 is installed, and 0.2.0 is at GitHub.
    link(&there.machine, "talia-apps/1111111");
    std::fs::remove_dir_all(apps(&there.machine).join("2222222")).unwrap();
    let new = there.machine.home().join("new");
    of_release(&package_with(&new, "2222222", HEAD), "0.2.0");
    program(&there.machine, &new, HEAD, READY);
    hub_with("0.2.0", packed(&new, "talia-linux-x64")).serve(&mut there.machine);
    let machine = &there.machine;
    let server = of_somebody(&there).await;
    press_by_hand(&there, &server, "0.2.0").await;
    assert_eq!(installed(machine), "2222222");
    assert_eq!(last_started(machine), of_version(machine, "2222222"));
    assert_eq!(journal(machine)["status"], "committed");
}

/// Somebody ran `talia update` there, which restarts nothing. GitHub does not answer, and does
/// not have to.
#[tokio::test]
async fn a_version_that_is_installed_already_is_restarted_into() {
    let there = There::new(READY).await;
    let machine = &there.machine;
    let server = of_somebody(&there).await;
    press_by_hand(&there, &server, "0.2.0").await;
    assert_eq!(installed(machine), "2222222");
    assert_eq!(last_started(machine), of_version(machine, "2222222"));
    let journal = journal(machine);
    assert_eq!(journal["status"], "committed");
    assert_eq!(journal["fromRelease"], "0.1.0");
}

#[tokio::test]
async fn an_installed_version_that_does_not_start_makes_room_for_the_one_that_ran() {
    let there = There::new("echo 'it is broken' >&2\nexit 1\n").await;
    let machine = &there.machine;
    let server = of_somebody(&there).await;
    press_by_hand(&there, &server, "0.2.0").await;
    assert_eq!(installed(machine), "1111111");
    assert_eq!(last_started(machine), of_version(machine, "1111111"));
    assert_eq!(journal(machine)["status"], "rolled-back");
}

#[tokio::test]
async fn an_installed_version_is_offered_and_refused_as_any_other() {
    let mut there = There::new(READY).await;
    hub("0.2.0").serve(&mut there.machine);
    let machine = &there.machine;
    let server = of_somebody(&there).await;
    server.hour().await;
    let offered = "talia 0.1.0 (0.2.0 is ready)";
    assert_eq!(server.says().as_deref(), Some(offered));
    // What nobody has.
    let ask = async |target: &str| server.ask(json!({ "targetVersion": target })).await;
    let why = ask("0.3.0").await.unwrap_err();
    assert!(why.starts_with("talia 0.3.0 is not among"), "{why}");
    assert_eq!(server.says().as_deref(), Some(offered));
    // One that does not run is not tried.
    let new = apps(machine).join("2222222/talia");
    let talia = std::fs::read(&new).unwrap();
    std::fs::write(&new, "#!/bin/sh\nexit 3\n").unwrap();
    let why = ask("0.2.0").await.unwrap_err();
    assert!(why.contains("does not run"), "{why}");
    std::fs::write(&new, talia).unwrap();

    let policy = machine.around.root.join("etc/t3code/policy.json");
    std::fs::create_dir_all(policy.parent().unwrap()).unwrap();
    let off = r#"{"organization":"Acme","limits":{"updates":{"mode":"off"}}}"#;
    std::fs::write(policy, off).unwrap();
    for target in ["0.2.0", SPEAKS] {
        let why = ask(target).await.unwrap_err();
        assert!(why.starts_with("Acme manages"), "{why}");
    }
    server.hour().await;
    assert_eq!(server.says(), None);
    assert!(!machine.bin().join("handed").exists());
    assert_eq!(installed(machine), "2222222");
}
