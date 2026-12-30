//! The limits right after a reset: read again until a reading is newer, while
//! somebody looks, and no more often than that. The clock is moved by hand.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::Want;
use talia_contracts::ProviderInstanceId;
use talia_kernel::{BackgroundWork, Cause, DriverFactory, DriverList, ProviderStatus, cause};
use talia_prims::{Clock, ManualClock};
use talia_provider::ProviderAdapter;
use talia_providers::{Providers, Timeouts};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::machine::Machine;

const MINUTE: i64 = 60_000;
/// The first reset.
const RESET: i64 = 30 * MINUTE;

fn iso(millis: i64) -> String {
    talia_prims::datetime::DateTimeUtc::from_millis(millis)
        .unwrap()
        .format_iso()
}

/// What a reading finds: the share used and the reset it names.
#[derive(Clone, Copy, Debug)]
enum Finds {
    Fails,
    Window(u8, Option<i64>),
    /// A reset this long after the reading, or before it.
    Near(fn(i64) -> i64),
}

struct Script {
    /// Each answer once; the last one stays.
    finds: Mutex<VecDeque<Finds>>,
    /// When the limits alone were read.
    asked: Mutex<Vec<i64>>,
    /// The driver reads its limits alone.
    alone: bool,
}

impl Script {
    fn limits(&self, now: i64) -> Value {
        let mut finds = self.finds.lock().unwrap();
        let found = if finds.len() > 1 {
            finds.pop_front().unwrap()
        } else {
            finds[0]
        };
        let found = match found {
            Finds::Near(after) => Finds::Window(100, Some(now + after(now))),
            other => other,
        };
        match found {
            Finds::Near(_) => unreachable!("it was made a window"),
            Finds::Fails => json!({"checkedAt": iso(now), "windows": [],
                "unavailable": {"reason": "probeFailed"}}),
            Finds::Window(used, resets) => {
                let mut window = json!({"id": "w", "kind": "session", "label": "Session",
                    "usedPercent": used, "windowDurationMins": 300});
                if let Some(at) = resets {
                    window["resetsAt"] = json!(iso(at));
                }
                json!({"checkedAt": iso(now), "windows": [window]})
            }
        }
    }
}

struct Scripted(Arc<Script>);

#[async_trait]
impl ProviderStatus for Scripted {
    fn pending(&self, now: i64) -> Value {
        json!({"instanceId": "kiro", "driver": "kiro", "enabled": true, "installed": true,
            "version": "1.0.0", "status": "ready", "auth": {"status": "authenticated"},
            "checkedAt": iso(now), "models": [], "slashCommands": [], "skills": []})
    }

    async fn check(&self, now: i64) -> Value {
        let mut entry = self.pending(now);
        entry["usageLimits"] = self.0.limits(now);
        entry
    }

    async fn limits(&self, now: i64) -> Option<Value> {
        self.0.asked.lock().unwrap().push(now);
        self.0.alone.then(|| self.0.limits(now))
    }

    /// No periodic check comes between.
    fn checks_on_interval(&self, _shown: &Value) -> bool {
        false
    }
}

struct Driver(Arc<Script>);

impl DriverFactory for Driver {
    fn driver(&self) -> &'static str {
        "kiro"
    }
    fn adapter(
        &self,
        _instance: &ProviderInstanceId,
        _config: &Value,
    ) -> Result<Arc<dyn ProviderAdapter>, Cause> {
        Err(cause(std::io::Error::other("no threads here")))
    }
    fn status(
        &self,
        _instance: &ProviderInstanceId,
        _config: &Value,
    ) -> Result<Option<Arc<dyn ProviderStatus>>, Cause> {
        Ok(Some(Arc::new(Scripted(Arc::clone(&self.0)))))
    }
}

/// Whether a client is looked at.
struct Looks {
    on: AtomicBool,
    told: watch::Sender<u64>,
}

impl BackgroundWork for Looks {
    fn host_work(&self) -> bool {
        true
    }
    fn status_work(&self, _: &str) -> bool {
        true
    }
    fn provider_work(&self, _: Option<&str>) -> bool {
        self.on.load(Ordering::SeqCst)
    }
    fn looks(&self) -> Option<watch::Receiver<u64>> {
        Some(self.told.subscribe())
    }
}

struct Server {
    _machine: Machine,
    providers: Arc<Providers>,
    clock: Arc<ManualClock>,
    script: Arc<Script>,
    looks: Arc<Looks>,
    network: Arc<Mutex<Option<String>>>,
    stop: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

async fn settle() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

impl Server {
    async fn start(alone: bool, looked_at: bool, finds: &[Finds]) -> Self {
        Self::with(alone, looked_at, finds, |_| ()).await
    }

    async fn with(
        alone: bool,
        looked_at: bool,
        finds: &[Finds],
        alter: impl FnOnce(&mut Value),
    ) -> Self {
        let machine = Machine::new();
        machine.configure(|instances| {
            instances.clear();
            instances.insert(
                "claudeAgent".to_owned(),
                json!({"driver": "claudeAgent", "enabled": false}),
            );
            instances.insert("kiro".to_owned(), json!({"driver": "kiro"}));
        });
        let mut settings = json!(&**machine.settings.lock().unwrap());
        alter(&mut settings);
        *machine.settings.lock().unwrap() = Arc::new(serde_json::from_value(settings).unwrap());
        let script = Arc::new(Script {
            finds: Mutex::new(finds.iter().copied().collect()),
            asked: Mutex::default(),
            alone,
        });
        let clock = Arc::new(ManualClock::at(0));
        let settings = Arc::clone(&machine.settings);
        let drivers = DriverList(vec![Arc::new(Driver(Arc::clone(&script)))]);
        let time = Arc::clone(&clock);
        let providers = Providers::new(
            machine.host(Timeouts::default()),
            Arc::new(move || Arc::clone(&settings.lock().unwrap())),
            Arc::new(move || drivers.clone()),
            move || Arc::clone(&time) as Arc<dyn Clock>,
            Want::absent(),
        );
        let looks = Arc::new(Looks {
            on: AtomicBool::new(looked_at),
            told: watch::Sender::new(0),
        });
        providers.follow_policy(Arc::clone(&looks) as _);
        let network = Arc::new(Mutex::new(Some("home".to_owned())));
        let place = Arc::clone(&network);
        providers.watch_network(Arc::new(move || place.lock().unwrap().clone()));
        let stop = CancellationToken::new();
        let task = tokio::spawn(Arc::clone(&providers).run(None, stop.clone()));
        settle().await;
        Self {
            _machine: machine,
            providers,
            clock,
            script,
            looks,
            network,
            stop,
            task,
        }
    }

    async fn at(&self, millis: i64) {
        self.clock.set_millis(millis).await;
        settle().await;
    }

    /// When it was read since the last call, in seconds after the first reset.
    fn asked(&self) -> Vec<i64> {
        let asked = std::mem::take(&mut *self.script.asked.lock().unwrap());
        asked.into_iter().map(|at| (at - RESET) / 1000).collect()
    }

    fn used(&self) -> Value {
        let list = self.providers.current();
        let shown = list.iter().find(|one| one["instanceId"] == "kiro").unwrap();
        shown["usageLimits"]["windows"][0]["usedPercent"].clone()
    }

    async fn look(&self, on: bool) {
        self.looks.on.store(on, Ordering::SeqCst);
        if on {
            self.looks.told.send_modify(|count| *count += 1);
        }
        settle().await;
    }

    async fn end(self) {
        self.stop.cancel();
        self.task.await.unwrap();
    }
}

#[tokio::test]
async fn a_reading_that_failed_after_a_reset_is_made_again_until_one_is_newer() {
    use Finds::{Fails, Window};
    let next = RESET + 300 * MINUTE;
    let finds = [
        Window(100, Some(RESET)),
        Fails,
        Fails,
        Fails,
        Window(1, Some(next)),
    ];
    let server = Server::start(true, true, &finds).await;
    server.at(RESET).await;
    assert_eq!(server.asked(), [0; 0], "nothing before the reset");
    server.at(RESET + 30_000).await;
    assert_eq!(server.asked(), [5, 10, 25]);
    assert_eq!(server.used(), 100, "the wire says what was read last");
    server.at(RESET + 200 * MINUTE).await;
    assert_eq!(server.asked(), [55]);
    assert_eq!(server.used(), 1);
    // And the next window's reset is seen to as well.
    server.at(next + 5_000).await;
    assert_eq!(server.asked(), [300 * 60 + 5]);
    server.end().await;
}

#[tokio::test]
async fn it_is_read_at_once_when_the_network_is_back() {
    use Finds::{Fails, Window};
    let finds = [Window(100, Some(RESET)), Fails, Window(2, None)];
    let server = Server::start(true, true, &finds).await;
    *server.network.lock().unwrap() = None;
    server.at(RESET + 60 * MINUTE).await;
    assert_eq!(
        server.asked(),
        [0; 0],
        "nothing is started without a network"
    );
    *server.network.lock().unwrap() = Some("train".to_owned());
    server.at(RESET + 60 * MINUTE + 5_000).await;
    assert_eq!(server.asked(), [3605]);
    // Names may be found only a moment later: that is a failure like any other.
    server.at(RESET + 61 * MINUTE).await;
    assert_eq!(server.asked(), [3610]);
    assert_eq!(server.used(), 2);
    server.end().await;
}

#[tokio::test]
async fn another_network_does_not_wait_for_the_old_ones_failures() {
    let finds = [Finds::Window(100, Some(RESET)), Finds::Fails];
    let server = Server::start(true, true, &finds).await;
    server.at(RESET + 30 * MINUTE).await;
    let last = *server.asked().last().unwrap();
    *server.network.lock().unwrap() = Some("train".to_owned());
    server.at(RESET + (last + 60) * 1000).await;
    let asked = server.asked();
    assert!(asked[0] <= 30 * 60 + 15, "{asked:?}");
    assert!(asked.len() >= 3, "soon again on the new one: {asked:?}");
    server.end().await;
}

#[tokio::test]
async fn a_reset_without_a_new_time_is_read_once() {
    use Finds::Window;
    // Claude names none for a window that has not begun.
    let server = Server::start(true, true, &[Window(100, Some(RESET)), Window(0, None)]).await;
    server.at(RESET + 600 * MINUTE).await;
    assert_eq!(server.asked(), [5]);
    server.end().await;
}

/// An hour in which every reading comes to nothing: the bound of what one account costs, as each
/// may start a program.
#[tokio::test]
async fn an_hour_of_readings_that_bring_nothing_has_a_bound() {
    use Finds::{Fails, Window};
    let first = Window(100, Some(RESET));
    for finds in [[first, Fails], [first, first]] {
        let server = Server::start(true, true, &finds).await;
        server.at(RESET + 60 * MINUTE - 1).await;
        let asked = server.asked();
        assert_eq!(asked[..8], [5, 10, 25, 55, 115, 175, 295, 595], "{finds:?}");
        assert_eq!(asked.len(), 18, "{finds:?}");
        server.at(RESET + 120 * MINUTE - 1).await;
        assert_eq!(server.asked().len(), 12, "{finds:?}");
        server.end().await;
    }
}

/// Whatever time a provider names each time, near to the reading.
#[tokio::test]
async fn no_time_a_provider_names_makes_it_go_round() {
    let swings: fn(i64) -> i64 = |now| {
        if now / 1000 % 2 == 0 {
            -MINUTE
        } else {
            -25 * MINUTE
        }
    };
    let ahead: fn(i64) -> i64 = |_| 3_000;
    let ago: fn(i64) -> i64 = |_| -3_000;
    for (names, near) in [
        ("a moment ahead", ahead),
        ("a moment ago", ago),
        ("to and fro", swings),
    ] {
        let first = Finds::Window(100, Some(RESET));
        let server = Server::start(true, true, &[first, Finds::Near(near)]).await;
        server.at(RESET + 60 * MINUTE - 1).await;
        let asked = server.asked();
        assert!((12..=19).contains(&asked.len()), "{names}: {asked:?}");
        server.end().await;
    }
}

#[tokio::test]
async fn nobody_looks_and_nothing_is_read_until_somebody_does() {
    use Finds::Window;
    let finds = [Window(100, Some(RESET)), Window(3, None)];
    let server = Server::start(true, false, &finds).await;
    server.at(RESET + 60 * MINUTE).await;
    assert_eq!(server.asked(), [0; 0]);
    server.look(true).await;
    assert_eq!(server.asked(), [3600], "at once");
    assert_eq!(server.used(), 3);
    server.end().await;
}

#[tokio::test]
async fn a_driver_that_reads_no_limits_alone_is_asked_once() {
    let finds = [Finds::Window(100, Some(RESET))];
    let server = Server::start(false, true, &finds).await;
    server.at(RESET + 60 * MINUTE).await;
    assert_eq!(server.asked(), [5]);
    server.end().await;
}

/// `providerHealthRefreshInterval` of nothing: the person wants no work by itself.
#[tokio::test]
async fn nothing_is_read_while_the_periodic_checks_are_off() {
    let finds = [Finds::Window(100, Some(RESET)), Finds::Window(0, None)];
    let server = Server::with(true, true, &finds, |settings| {
        settings["providerHealthRefreshInterval"] = json!(0);
    })
    .await;
    server.at(RESET + 60 * MINUTE).await;
    assert_eq!(server.asked(), [0; 0]);
    server.end().await;
}
