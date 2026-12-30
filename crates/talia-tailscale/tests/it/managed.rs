//! `manageTailscaleServe` against the scripted program: the calls of the start
//! and of the way out are upstream's.

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::Value;
use talia_prims::{Clock, ManualClock};
use talia_tailscale::parse::Target;
use talia_tailscale::serve::{Publication, manage};
use talia_tailscale::{Error, RootHolder, Tailscale};
use tokio::sync::oneshot;
use tokio_util::sync::CancellationToken;

use crate::rows;

/// The port the server is said to listen on, one with a live listener and one
/// with none.
pub(crate) struct Ports {
    pub ours: u16,
    pub live: u16,
    pub dead: u16,
    _listeners: [TcpListener; 2],
}

pub(crate) fn ports() -> Ports {
    let listen = || TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = |listener: &TcpListener| listener.local_addr().expect("an address").port();
    let (ours, live, dead) = (listen(), listen(), listen());
    Ports {
        ours: port(&ours),
        live: port(&live),
        dead: port(&dead),
        _listeners: [ours, live],
    }
}

fn fill(text: &str, ports: &Ports) -> String {
    text.replace("{PORT}", &ports.ours.to_string())
        .replace("{LIVE}", &ports.live.to_string())
        .replace("{DEAD}", &ports.dead.to_string())
}

/// Two routes of the https port 8443: one under the machine's former name, one
/// under the current one.
fn two_names(former: &str, current: &str) -> String {
    let route = |name: &str, port: &str| {
        format!(r#""{name}:8443":{{"Handlers":{{"/":{{"Proxy":"http://127.0.0.1:{port}"}}}}}}"#)
    };
    format!(
        r#"{{"Web":{{{},{}}}}}"#,
        route("old.tail.ts.net", former),
        route("desktop.tail.ts.net", current)
    )
}

pub(crate) struct Machine {
    pub folder: tempfile::TempDir,
    pub program: PathBuf,
}

impl Machine {
    pub fn new(scenario: &Value, ports: &Ports) -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        let program = folder.path().join("tailscale");
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/it/fake-tailscale.sh");
        std::os::unix::fs::symlink(script, &program).expect("a link");
        let fill = |text: &str| fill(text, ports);
        let write = |name: &str, text: &str| {
            fs::write(folder.path().join(name), text).expect("written");
        };
        let status = r#"{"BackendState":"Running","Self":{"DNSName":"desktop.tail.ts.net.","CapMap":{"https":null}}}"#;
        write("status.json", scenario["status"].as_str().unwrap_or(status));
        write(
            "serve.json",
            &fill(scenario["serve"].as_str().expect("routes")),
        );
        if let Some(after) = scenario["after"].as_str() {
            write("after.json", &fill(after));
        }
        if let Some(complaint) = scenario["bg"].as_str() {
            write("bg.stderr", complaint);
        }
        if scenario["serveFails"].as_bool() == Some(true) {
            write("serve.fails", "");
        }
        Self { folder, program }
    }

    pub fn calls(&self, ports: &Ports) -> Vec<String> {
        let calls = fs::read_to_string(self.folder.path().join("calls")).unwrap_or_default();
        calls
            .lines()
            .map(|line| line.replace(&ports.ours.to_string(), "{PORT}"))
            .collect()
    }

    pub fn publication(&self, ports: &Ports) -> Publication {
        Publication {
            url_host: "127.0.0.1".to_owned(),
            local_port: ports.ours,
            serve_port: 8443,
            note: self.folder.path().join("tailscale-serve.json"),
        }
    }
}

fn list(value: &Value) -> Vec<String> {
    let words = value.as_array().expect("a list");
    words
        .iter()
        .map(|word| word.as_str().expect("text").to_owned())
        .collect()
}

/// Upstream's calls as talia makes them: the status without the other machines,
/// which upstream has asked for since the version that the answers are of.
fn talias(calls: &Value) -> Vec<String> {
    let calls = list(calls).into_iter();
    let ours = calls.map(|call| match call.as_str() {
        "status --json" => "status --json --peers=false".to_owned(),
        _ => call,
    });
    ours.collect()
}

#[tokio::test]
async fn a_program_from_before_the_option_is_asked_without_it() {
    let ports = ports();
    let machine = Machine::new(&serde_json::json!({ "serve": "{}" }), &ports);
    fs::write(machine.folder.path().join("old"), "").expect("written");
    let clock = Arc::new(ManualClock::default());
    let tailscale = Tailscale::with_program(machine.program.clone(), clock);
    let status = tailscale.status().await.expect("a status");
    assert_eq!(
        status.magic_dns_name.as_deref(),
        Some("desktop.tail.ts.net")
    );
    let both = ["status --json --peers=false", "status --json"];
    assert_eq!(machine.calls(&ports), both);
}

#[tokio::test]
async fn the_calls_are_upstreams() {
    let ports = ports();
    for scenario in rows("managed") {
        let name = scenario["name"].as_str().expect("a name");
        let machine = Machine::new(scenario, &ports);
        let clock = ManualClock::default();
        let tailscale = Tailscale::with_program(machine.program.clone(), Arc::new(clock));
        let (published, up) = oneshot::channel();
        let stop = CancellationToken::new();
        let publication = machine.publication(&ports);
        let managed = tokio::spawn({
            let stop = stop.clone();
            async move { manage(&tailscale, publication, published, stop).await }
        });
        assert_eq!(
            up.await.expect("told"),
            scenario["published"] == true,
            "{name}"
        );
        let started = machine.calls(&ports);
        assert_eq!(started, talias(&scenario["started"]), "{name}");
        stop.cancel();
        managed.await.expect("ends");
        let mut stopped = machine.calls(&ports).split_off(started.len());
        stopped.sort();
        assert_eq!(stopped, talias(&scenario["stopped"]), "{name}");
    }
}

/// A [`ManualClock`] that counts the waits between two repairs: only those
/// say that a repair is over, as the calls of the program have waits too.
pub(crate) struct Counting {
    pub clock: ManualClock,
    pub repairs: Arc<AtomicUsize>,
}

impl Clock for Counting {
    fn now_millis(&self) -> i64 {
        self.clock.now_millis()
    }

    fn monotonic(&self) -> Duration {
        self.clock.monotonic()
    }

    fn sleep(&self, duration: Duration) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        let sleep = self.clock.sleep(duration);
        if duration == Duration::from_secs(30) {
            self.repairs.fetch_add(1, Ordering::SeqCst);
        }
        sleep
    }
}

/// Waits for another process; the clock of the code under test stands still.
pub(crate) async fn until(what: &str, done: impl Fn() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(60), "no {what}");
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_port_that_is_left_by_the_other_is_taken() {
    let ports = ports();
    let live = TcpListener::bind("127.0.0.1:0").expect("a port");
    let other = live.local_addr().expect("an address").port();
    let held = format!(
        r#"{{"Web":{{"desktop.tail.ts.net:8443":{{"Handlers":{{"/":{{"Proxy":"http://127.0.0.1:{other}"}}}}}}}}}}"#
    );
    let mine = r#"{"Web":{"desktop.tail.ts.net:8443":{"Handlers":{"/":{"Proxy":"http://127.0.0.1:{PORT}"}}}}}"#;
    let scenario = serde_json::json!({ "serve": held, "after": mine });
    let machine = Machine::new(&scenario, &ports);
    let clock = ManualClock::default();
    let repairs = Arc::new(AtomicUsize::new(0));
    let counting = Counting {
        clock: clock.clone(),
        repairs: Arc::clone(&repairs),
    };
    let tailscale = Tailscale::with_program(machine.program.clone(), Arc::new(counting));
    let waiting = |count| repairs.load(Ordering::SeqCst) == count;
    let (published, up) = oneshot::channel();
    let stop = CancellationToken::new();
    let publication = machine.publication(&ports);
    let managed = tokio::spawn({
        let stop = stop.clone();
        async move { manage(&tailscale, publication, published, stop).await }
    });
    assert!(!up.await.expect("told"));
    let publishes = || {
        let calls = machine.calls(&ports);
        calls.iter().filter(|call| call.contains("--bg")).count()
    };
    // While the other listens, its route stays.
    until("wait for a repair", || waiting(1)).await;
    clock.advance(Duration::from_secs(30)).await;
    until("second wait", || waiting(2)).await;
    assert_eq!(publishes(), 0);
    drop(live);
    clock.advance(Duration::from_secs(30)).await;
    until("third wait", || waiting(3)).await;
    assert_eq!(publishes(), 1);
    stop.cancel();
    managed.await.expect("ends");
    let calls = machine.calls(&ports);
    let last = "serve --https=8443 --set-path=/ off".to_owned();
    assert!(calls.contains(&last), "{calls:?}");
}

/// Somebody opens the port to the internet while the server runs.
#[tokio::test]
async fn a_port_that_funnel_opens_later_is_given_up_until_that_is_over() {
    let ports = ports();
    let mine = route_to("{PORT}");
    let scenario = serde_json::json!({ "serve": "{}", "after": mine });
    let machine = Machine::new(&scenario, &ports);
    let clock = ManualClock::default();
    let repairs = Arc::new(AtomicUsize::new(0));
    let counting = Counting {
        clock: clock.clone(),
        repairs: Arc::clone(&repairs),
    };
    let tailscale = Tailscale::with_program(machine.program.clone(), Arc::new(counting));
    let waiting = |count| repairs.load(Ordering::SeqCst) == count;
    let (published, up) = oneshot::channel();
    let stop = CancellationToken::new();
    let publication = machine.publication(&ports);
    let note = publication.note.clone();
    let managed = tokio::spawn({
        let stop = stop.clone();
        async move { manage(&tailscale, publication, published, stop).await }
    });
    assert!(up.await.expect("told"));
    until("wait for a repair", || waiting(1)).await;
    let count = |words: &str| {
        let calls = machine.calls(&ports);
        calls.iter().filter(|call| call.contains(words)).count()
    };
    let (publishes, ends) = (|| count("--bg"), || count(" off"));
    let routes = machine.folder.path().join("serve.json");
    let open = fill(&mine, &ports).replacen(
        '{',
        r#"{"AllowFunnel":{"desktop.tail.ts.net:8443":true},"#,
        1,
    );
    fs::write(&routes, open).expect("written");
    clock.advance(Duration::from_secs(30)).await;
    until("second wait", || waiting(2)).await;
    assert_eq!((publishes(), ends()), (1, 1));
    assert!(!note.exists());

    // Funnel is still on, and the route is gone: there is nothing more to do.
    let still = r#"{"AllowFunnel":{"desktop.tail.ts.net:8443":true}}"#;
    fs::write(&routes, still).expect("written");
    clock.advance(Duration::from_secs(30)).await;
    until("third wait", || waiting(3)).await;
    assert_eq!((publishes(), ends()), (1, 1));

    fs::write(&routes, "{}").expect("written");
    clock.advance(Duration::from_secs(30)).await;
    until("fourth wait", || waiting(4)).await;
    assert_eq!((publishes(), ends()), (2, 1));
    stop.cancel();
    managed.await.expect("ends");
    assert_eq!(ends(), 2);
}

/// A route at `desktop.tail.ts.net:8443` that leads to `port` here.
pub(crate) fn route_to(port: &str) -> String {
    format!(
        r#"{{"Web":{{"desktop.tail.ts.net:8443":{{"Handlers":{{"/":{{"Proxy":"http://127.0.0.1:{port}"}}}}}}}}}}"#
    )
}

/// A `tailscale` on `PATH` can be a script that runs the real one: with only
/// the script killed, that one could publish long after talia is gone.
#[tokio::test]
async fn a_call_that_is_out_of_time_takes_what_it_started_along() {
    let ports = ports();
    let machine = Machine::new(&serde_json::json!({ "serve": "{}" }), &ports);
    fs::write(machine.folder.path().join("bg.wrapper"), "").expect("written");
    let clock = ManualClock::default();
    let tailscale = Tailscale::with_program(machine.program.clone(), Arc::new(clock.clone()));
    let publishing =
        tokio::spawn(async move { tailscale.ensure_serve("127.0.0.1", 1, 8443).await });
    let real = machine.folder.path().join("real.pid");
    let started = || fs::read_to_string(&real).is_ok_and(|text| text.ends_with('\n'));
    until("the real program", started).await;
    let pid = fs::read_to_string(&real).expect("its id");
    let pid = rustix::process::Pid::from_raw(pid.trim().parse().expect("a number"));
    let pid = pid.expect("a process");

    clock.advance(Duration::from_secs(10)).await;
    // Well before the program would end by itself.
    let ended = tokio::time::timeout(Duration::from_secs(30), publishing).await;
    let ended = ended.expect("the call gives up");
    let error = ended.expect("ends").expect_err("out of time");
    assert!(matches!(error, Error::Timeout { .. }), "{error}");
    until("its end", || {
        rustix::process::test_kill_process(pid).is_err()
    })
    .await;
}

/// Cut in the middle, the release would look before the repair's route is
/// there, and it would stay.
#[tokio::test]
async fn a_repair_under_way_ends_before_the_release_looks() {
    let ports = ports();
    let scenario = serde_json::json!({ "serve": "{}", "after": route_to("{PORT}") });
    let machine = Machine::new(&scenario, &ports);
    let clock = ManualClock::default();
    let repairs = Arc::new(AtomicUsize::new(0));
    let counting = Counting {
        clock: clock.clone(),
        repairs: Arc::clone(&repairs),
    };
    let tailscale = Tailscale::with_program(machine.program.clone(), Arc::new(counting));
    let (published, up) = oneshot::channel();
    let stop = CancellationToken::new();
    let publication = machine.publication(&ports);
    let managed = tokio::spawn({
        let stop = stop.clone();
        async move { manage(&tailscale, publication, published, stop).await }
    });
    assert!(up.await.expect("told"));
    until("wait for a repair", || repairs.load(Ordering::SeqCst) == 1).await;

    // The route is gone, and setting it again takes a while.
    let gate = machine.folder.path().join("bg.gate");
    fs::write(&gate, "").expect("written");
    fs::write(machine.folder.path().join("serve.json"), "{}").expect("written");
    clock.advance(Duration::from_secs(30)).await;
    let publishes = || {
        let calls = machine.calls(&ports);
        calls.iter().filter(|call| call.contains("--bg")).count()
    };
    until("repair", || publishes() == 2).await;
    stop.cancel();
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
    fs::remove_file(&gate).expect("removed");
    managed.await.expect("ends");
    let calls = machine.calls(&ports);
    let off = "serve --https=8443 --set-path=/ off".to_owned();
    assert_eq!(calls.last(), Some(&off), "{calls:?}");
}

/// What the code under test logs on this thread.
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().expect("the log").extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn a_dead_route_that_is_replaced_is_named_in_the_log() {
    let ports = ports();
    let scenario = serde_json::json!({ "serve": route_to("{DEAD}"), "after": route_to("{PORT}") });
    let machine = Machine::new(&scenario, &ports);
    let log = Log::default();
    let sink = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(move || sink.clone())
        .with_ansi(false)
        .finish();
    let _logging = tracing::subscriber::set_default(subscriber);
    let tailscale =
        Tailscale::with_program(machine.program.clone(), Arc::new(ManualClock::default()));
    let (published, up) = oneshot::channel();
    let stop = CancellationToken::new();
    let publication = machine.publication(&ports);
    let managed = tokio::spawn({
        let stop = stop.clone();
        async move { manage(&tailscale, publication, published, stop).await }
    });
    assert!(up.await.expect("told"));
    stop.cancel();
    managed.await.expect("ends");
    let said = String::from_utf8_lossy(&log.0.lock().expect("the log")).into_owned();
    let old = format!(
        "replaced the route to http://127.0.0.1:{}, where nothing answered",
        ports.dead
    );
    assert!(said.contains(&old), "{said}");
}

/// After the machine got a new name, a route under the former one can sit
/// beside another's under the current one.
#[tokio::test]
async fn the_current_name_decides_a_port_that_two_hold() {
    let ports = ports();
    let dead = format!("127.0.0.1:{}", ports.dead);
    for (former, current, holder) in [
        ("{PORT}", "{LIVE}", RootHolder::Other),
        ("{LIVE}", "{PORT}", RootHolder::Ours),
        // The dead one under the current name is replaced, and so is named.
        ("{PORT}", "{DEAD}", RootHolder::Dead(dead)),
        ("{DEAD}", "{PORT}", RootHolder::Ours),
    ] {
        let serve = two_names(former, current);
        let machine = Machine::new(&serde_json::json!({ "serve": serve }), &ports);
        let clock = Arc::new(ManualClock::default());
        let tailscale = Tailscale::with_program(machine.program.clone(), clock);
        let target = Target {
            host: "127.0.0.1".to_owned(),
            port: ports.ours,
        };
        let held = tailscale.root_holder(8443, &target).await;
        assert_eq!(held.expect("read"), holder, "{former} then {current}");
    }
}

/// A route of ours under a former name serves nobody. Where the name cannot be
/// had it still counts, as for upstream.
#[tokio::test]
async fn a_route_under_a_former_name_alone_is_nobodys() {
    let ports = ports();
    let former = route_to("{PORT}").replace("desktop.", "old.");
    let machine = Machine::new(&serde_json::json!({ "serve": former }), &ports);
    let clock = Arc::new(ManualClock::default());
    let tailscale = Tailscale::with_program(machine.program.clone(), clock);
    let target = Target {
        host: "127.0.0.1".to_owned(),
        port: ports.ours,
    };
    let held = tailscale.root_holder(8443, &target).await;
    assert_eq!(held.expect("read"), RootHolder::Nobody);
    fs::remove_file(machine.folder.path().join("status.json")).expect("removed");
    let held = tailscale.root_holder(8443, &target).await;
    assert_eq!(held.expect("read"), RootHolder::Ours);
}

/// The machine is renamed while the server runs: the route is set under the new
/// name at the next look, once.
#[tokio::test]
async fn a_new_name_of_the_machine_gets_the_route() {
    let ports = ports();
    let old = route_to("{PORT}");
    let scenario = serde_json::json!({ "serve": "{}", "after": old });
    let machine = Machine::new(&scenario, &ports);
    let clock = ManualClock::default();
    let repairs = Arc::new(AtomicUsize::new(0));
    let counting = Counting {
        clock: clock.clone(),
        repairs: Arc::clone(&repairs),
    };
    let tailscale = Tailscale::with_program(machine.program.clone(), Arc::new(counting));
    let waiting = |count| repairs.load(Ordering::SeqCst) == count;
    let (published, up) = oneshot::channel();
    let stop = CancellationToken::new();
    let publication = machine.publication(&ports);
    let managed = tokio::spawn({
        let stop = stop.clone();
        async move { manage(&tailscale, publication, published, stop).await }
    });
    assert!(up.await.expect("told"));
    until("wait for a repair", || waiting(1)).await;
    let publishes = || {
        let calls = machine.calls(&ports);
        calls.iter().filter(|call| call.contains("--bg")).count()
    };
    let write = |name: &str, text: &str| {
        fs::write(machine.folder.path().join(name), fill(text, &ports)).expect("written");
    };
    // What `serve --bg` makes of it: the route under the former name stays.
    let both = two_names("{PORT}", "{PORT}").replace("desktop.", "laptop.");
    write("after.json", &both);
    write(
        "status.json",
        r#"{"BackendState":"Running","Self":{"DNSName":"laptop.tail.ts.net.","CapMap":{"https":null}}}"#,
    );
    clock.advance(Duration::from_secs(30)).await;
    until("second wait", || waiting(2)).await;
    assert_eq!(publishes(), 2);
    clock.advance(Duration::from_secs(30)).await;
    until("third wait", || waiting(3)).await;
    assert_eq!(publishes(), 2);
    stop.cancel();
    managed.await.expect("ends");
    let calls = machine.calls(&ports);
    let off = "serve --https=8443 --set-path=/ off".to_owned();
    assert!(calls.contains(&off), "{calls:?}");
}

/// Without the machine's name it cannot be told which of two routes is under
/// it: that is said, and ours is not taken for absent.
#[tokio::test]
async fn a_port_that_two_hold_is_not_decided_without_the_name() {
    let ports = ports();
    let serve = two_names("{PORT}", "{LIVE}");
    let machine = Machine::new(&serde_json::json!({ "serve": serve }), &ports);
    fs::remove_file(machine.folder.path().join("status.json")).expect("removed");
    let clock = Arc::new(ManualClock::default());
    let tailscale = Tailscale::with_program(machine.program.clone(), clock);
    let target = Target {
        host: "127.0.0.1".to_owned(),
        port: ports.ours,
    };
    let held = tailscale.root_holder(8443, &target).await;
    assert!(matches!(held, Err(Error::Unnamed)), "{held:?}");
}

/// A server whose route is up takes it down, also when the name cannot be had
/// on the way out; another's route on the port keeps it.
#[tokio::test]
async fn the_release_takes_down_its_route_without_the_name() {
    let ports = ports();
    let off = "serve --https=8443 --set-path=/ off".to_owned();
    for (there, taken_down) in [
        (route_to("{PORT}"), true),
        (two_names("{PORT}", "{LIVE}"), false),
    ] {
        let scenario = serde_json::json!({ "serve": "{}", "after": there });
        let machine = Machine::new(&scenario, &ports);
        let clock = Arc::new(ManualClock::default());
        let tailscale = Tailscale::with_program(machine.program.clone(), clock);
        let (published, up) = oneshot::channel();
        let stop = CancellationToken::new();
        let publication = machine.publication(&ports);
        let managed = tokio::spawn({
            let stop = stop.clone();
            async move { manage(&tailscale, publication, published, stop).await }
        });
        assert!(up.await.expect("told"));
        fs::remove_file(machine.folder.path().join("status.json")).expect("removed");
        stop.cancel();
        managed.await.expect("ends");
        let calls = machine.calls(&ports);
        assert_eq!(calls.contains(&off), taken_down, "{calls:?}");
    }
}

/// Published before the name could be had again, as after a restart while
/// `tailscale status` fails: the route is still looked for on the way out.
#[tokio::test]
async fn a_start_that_cannot_tell_still_releases_its_route() {
    let ports = ports();
    let off = "serve --https=8443 --set-path=/ off".to_owned();
    let serve = two_names("{PORT}", "{DEAD}");
    let machine = Machine::new(&serde_json::json!({ "serve": serve }), &ports);
    let status = machine.folder.path().join("status.json");
    let named = fs::read_to_string(&status).expect("a status");
    fs::remove_file(&status).expect("removed");
    let clock = Arc::new(ManualClock::default());
    let tailscale = Tailscale::with_program(machine.program.clone(), clock);
    let (published, up) = oneshot::channel();
    let stop = CancellationToken::new();
    let publication = machine.publication(&ports);
    let managed = tokio::spawn({
        let stop = stop.clone();
        async move { manage(&tailscale, publication, published, stop).await }
    });
    assert!(!up.await.expect("told"));
    // The route under the current name is ours by the time the server ends.
    fs::write(&status, named).expect("written");
    let routes = fill(&two_names("{DEAD}", "{PORT}"), &ports);
    fs::write(machine.folder.path().join("serve.json"), routes).expect("written");
    stop.cancel();
    managed.await.expect("ends");
    let calls = machine.calls(&ports);
    assert!(calls.contains(&off), "{calls:?}");
}
