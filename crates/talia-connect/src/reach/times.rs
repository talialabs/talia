//! When a check is made, and when `cloudflared` is started again, against what
//! upstream does (`tests/upstream/expected/reach.json`).

use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::Value;
use talia_prims::{Clock, ManualClock, SeededRandom, Uuids};
use talia_tunnel::State;

use super::*;
use crate::files::{FileError, Tunnel};
use crate::uptime::History;

const TUNNEL: &str = "then";
/// Each scenario begins with some good minutes, up to a regular check.
const GOOD: Duration = EVERY;

const GOOD_ANSWER: Endpoint = Endpoint::Status {
    status: 200,
    cloudflare: None,
};

/// Cloudflare in front of a tunnel, and the machine's clock.
struct Around {
    clock: ManualClock,
    answer: Mutex<Endpoint>,
    /// When the machine's address was asked for, after the good minutes.
    looks: Mutex<Vec<u64>>,
}

impl Around {
    fn now(&self) -> u64 {
        let since = self.clock.monotonic().saturating_sub(GOOD);
        since.as_millis().try_into().unwrap()
    }
}

#[async_trait]
impl Outside for Around {
    async fn endpoint(&self, _host: &str) -> Endpoint {
        if self.now() > 0 {
            self.looks.lock().unwrap().push(self.now());
        }
        *self.answer.lock().unwrap()
    }
    async fn edge(&self) -> bool {
        unreachable!("the program has connections")
    }
    async fn has_name(&self, _host: &str) -> Option<bool> {
        Some(true)
    }
}

fn link(host: &str) -> Link {
    Link {
        service: "https://connect.example".to_owned(),
        issuer: "https://connect.example".to_owned(),
        user: "user_1".to_owned(),
        credential: "the-credential".to_owned(),
        service_key: String::new(),
        host: Some(host.to_owned()),
        tunnel: Some(Tunnel {
            id: "tunnel-1".to_owned(),
            port: 3773,
            since: TUNNEL.to_owned(),
        }),
        wish: TUNNEL.to_owned(),
        revoked: false,
    }
}

fn held(pid: u32, connections: u32) -> Option<Held> {
    Some(Held {
        id: TUNNEL.to_owned(),
        state: State::Connected,
        program: Some(Program {
            pid,
            connections,
            connected: true,
            protocol: Some("quic"),
        }),
    })
}

fn times(list: &Value) -> Vec<u64> {
    let list = list.as_array().unwrap().iter();
    list.map(|one| one["at"].as_u64().or(one.as_u64()).unwrap())
        .collect()
}

/// Until the only thing that goes on is the wait for the next look. A check
/// reads the link in another thread.
async fn idle(clock: &ManualClock) {
    let waiting = async {
        clock.advance(Duration::ZERO).await;
        while clock.sleepers() != 1 {
            tokio::task::yield_now().await;
            clock.advance(Duration::ZERO).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(20), waiting).await;
    assert!(waited.is_ok(), "{} sleeps", clock.sleepers());
}

/// The part of a server that looks, on a clock that the test moves.
struct Minutes {
    clock: ManualClock,
    around: Arc<Around>,
    lent: Arc<Lent>,
    reach: Arc<Reach>,
    files: Files,
    dir: tempfile::TempDir,
}

impl Minutes {
    fn new(link: Option<&Link>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        for folder in ["secrets", "connect"] {
            std::fs::create_dir(dir.path().join(folder)).unwrap();
        }
        let files = Files::of(dir.path());
        if let Some(link) = link {
            files.set_link(link).unwrap();
        }
        let clock = ManualClock::at(0);
        let around = Arc::new(Around {
            clock: clock.clone(),
            answer: Mutex::new(GOOD_ANSWER),
            looks: Mutex::default(),
        });
        let shared: Arc<dyn Clock> = Arc::new(clock.clone());
        let random = Arc::new(SeededRandom::from_number(1));
        let env = Env {
            uuids: Arc::new(Uuids::new(random, Arc::clone(&shared))),
            clock: shared,
        };
        let lent = Arc::new(Lent::default());
        let outside: Arc<dyn Outside> = around.clone();
        let reach = Reach::new(files.clone(), Arc::clone(&lent), env, outside);
        Self {
            clock,
            around,
            lent,
            reach: Arc::new(reach),
            files,
            dir,
        }
    }

    /// Lets it run for so many regular checks.
    async fn pass(&self, checks: u32) {
        let watching = Arc::clone(&self.reach);
        let watches = tokio::spawn(async move { watching.watch().await });
        for _ in 0..checks {
            idle(&self.clock).await;
            self.clock.advance(EVERY).await;
        }
        idle(&self.clock).await;
        watches.abort();
    }

    fn kept(&self) -> Result<Value, FileError> {
        Ok(serde_json::to_value(self.files.uptime()?).unwrap())
    }
}

async fn plays(host: &str, scenario: &Value) {
    let name = scenario["name"].as_str().unwrap();
    let server = Minutes::new(Some(&link(host)));
    let (clock, around) = (&server.clock, &server.around);
    let (lent, reach) = (&server.lent, &server.reach);
    let pid = Arc::new(AtomicU32::new(1));

    // In place of talia-tunnel.
    let mut asked = lent.restarts();
    let restarts: Arc<Mutex<Vec<(u64, u32)>>> = Arc::default();
    let holds = {
        let (lent, pid, around) = (Arc::clone(lent), Arc::clone(&pid), Arc::clone(around));
        let restarts = Arc::clone(&restarts);
        let is_stuck = scenario["stuck"] == true;
        tokio::spawn(async move {
            while asked.changed().await.is_ok() {
                let which = asked.borrow_and_update().unwrap();
                restarts.lock().unwrap().push((around.now(), which));
                if !is_stuck {
                    let next = pid.fetch_add(1, Ordering::Relaxed) + 1;
                    lent.tell(held(next, 4));
                }
            }
        })
    };
    let watching = Arc::clone(reach);
    let watches = tokio::spawn(async move { watching.watch().await });
    lent.tell(held(1, 4));
    for part in [SETTLES, GOOD - SETTLES] {
        idle(clock).await;
        clock.advance(part).await;
    }
    idle(clock).await;

    let events = scenario["events"].as_array().unwrap();
    let mut points = times(&scenario["events"]);
    for recorded in ["looks", "restarts", "said"] {
        points.extend(times(&scenario[recorded]));
    }
    points.push(scenario["until"].as_u64().unwrap());
    points.sort_unstable();
    points.dedup();
    let mut said: Vec<Value> = Vec::new();
    let mut connections = 4;
    for at in points {
        clock
            .advance(Duration::from_millis(at - around.now()))
            .await;
        idle(clock).await;
        for event in events.iter().filter(|event| event["at"] == at) {
            let answers = &event["answers"];
            if answers["network"] == false {
                *around.answer.lock().unwrap() = Endpoint::NoNetwork;
            } else if let Some(status) = answers["status"].as_u64() {
                let cloudflare = answers["cloudflare"].as_u64();
                *around.answer.lock().unwrap() = Endpoint::Status {
                    status: status.try_into().unwrap(),
                    cloudflare: cloudflare.map(|code| code.try_into().unwrap()),
                };
            }
            if event["changes"] == true {
                // Upstream's says only that something changed.
                connections -= 1;
                lent.tell(held(pid.load(Ordering::Relaxed), connections));
            }
            if event["asks"] == true {
                reach.check().await;
            }
        }
        idle(clock).await;
        let latest = reach.latest(Some(&link(host)));
        let latest = serde_json::to_value(latest).unwrap();
        let status = latest["status"].as_str().unwrap_or("none");
        let now = serde_json::json!({
            "at": at, "status": status, "cause": latest["cause"],
        });
        let is_new = said.last().is_none_or(|last| {
            (&last["status"], &last["cause"]) != (&now["status"], &now["cause"])
        });
        if is_new {
            said.push(now);
        }
    }
    let theirs = &scenario["restarts"];
    let ours = restarts.lock().unwrap().clone();
    let ours: Vec<Value> = ours
        .into_iter()
        .map(|(at, pid)| serde_json::json!({ "at": at, "pid": pid }))
        .collect();
    assert_eq!(&Value::from(ours), theirs, "{name}");
    let looks = around.looks.lock().unwrap().clone();
    assert_eq!(looks, times(&scenario["looks"]), "{name}");
    assert_eq!(Value::from(said), scenario["said"], "{name}");
    watches.abort();
    holds.abort();
}

#[tokio::test]
async fn looks_and_restarts_come_when_upstreams_do() {
    let recorded = include_str!("../../tests/upstream/expected/reach.json");
    let recorded: Value = serde_json::from_str(recorded).unwrap();
    let scenarios = recorded["scenarios"].as_array().unwrap();
    assert_eq!(scenarios.len(), 9);
    for scenario in scenarios {
        plays(recorded["host"].as_str().unwrap(), scenario).await;
    }
}

fn history(since: i64, slots: impl IntoIterator<Item = i64>) -> Value {
    let slots: Vec<i64> = slots.into_iter().collect();
    serde_json::json!({ "since": since, "slots": slots })
}

#[tokio::test]
async fn a_machine_without_a_tunnel_is_on_while_its_server_runs() {
    let mut without = link("unused");
    without.tunnel = None;
    for link in [None, Some(&without)] {
        let server = Minutes::new(link);
        server.pass(3).await;
        assert_eq!(server.kept().unwrap(), history(1, 1..4));
        // It did not look: nobody asked, and there is nothing to look at.
        assert_eq!(server.reach.latest(link), None);
    }
}

#[tokio::test]
async fn one_with_a_tunnel_is_on_while_others_get_here() {
    let link = link("one.example");
    let server = Minutes::new(Some(&link));
    // Nothing holds the tunnel open.
    server.pass(2).await;
    assert_eq!(server.kept().unwrap(), Value::Null);
    server.lent.tell(held(1, 4));
    server.pass(1).await;
    let reached = server.kept().unwrap();
    assert_eq!(reached["slots"].as_array().unwrap().last().unwrap(), 3);
    *server.around.answer.lock().unwrap() = Endpoint::Late;
    server.pass(2).await;
    assert_eq!(server.kept().unwrap(), reached);
}

#[tokio::test]
async fn what_was_written_down_counts_after_a_start() {
    const TWO_DAYS: i64 = 576;
    let server = Minutes::new(None);
    let uptime = &server.reach.uptime;
    let path = server.dir.path().join("connect/uptime.json");
    uptime.load().await;
    assert_eq!(uptime.always_on(), None);

    let days: History = serde_json::from_value(history(0, 0..TWO_DAYS)).unwrap();
    server.files.set_uptime(&days).unwrap();
    let on = EVERY * u32::try_from(TWO_DAYS).unwrap();
    server.clock.advance(on).await;
    uptime.load().await;
    assert_eq!(uptime.always_on(), Some(true));

    // A file that cannot be read stays, and what is known too.
    let aside = path.with_extension("aside");
    std::fs::rename(&path, &aside).unwrap();
    std::fs::create_dir(&path).unwrap();
    uptime.is_on().await;
    assert!(server.kept().is_err());
    assert_eq!(uptime.always_on(), Some(true));
    std::fs::remove_dir(&path).unwrap();
    std::fs::rename(&aside, &path).unwrap();
    uptime.is_on().await;
    assert_eq!(server.kept().unwrap(), history(0, 0..=TWO_DAYS));

    // Two days off.
    server.clock.advance(on).await;
    assert_eq!(uptime.always_on(), Some(false));

    // One that makes no sense begins anew.
    std::fs::write(&path, "half of i").unwrap();
    uptime.is_on().await;
    assert_eq!(
        server.kept().unwrap(),
        history(2 * TWO_DAYS, [2 * TWO_DAYS])
    );
    assert_eq!(uptime.always_on(), None);
}
