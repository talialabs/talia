//! When a check is made, and when `cloudflared` is started again, against what
//! upstream does (`tests/upstream/expected/reach.json`).

use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::Value;
use talia_prims::{Clock, ManualClock, SeededRandom, Uuids};
use talia_tunnel::State;

use super::*;
use crate::files::Tunnel;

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

async fn plays(host: &str, scenario: &Value) {
    let name = scenario["name"].as_str().unwrap();
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("secrets")).unwrap();
    let files = Files::of(dir.path());
    files.set_link(&link(host)).unwrap();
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
    let pid = Arc::new(AtomicU32::new(1));
    let (outside, tunnel) = (Arc::clone(&around), Arc::clone(&lent));
    let reach = Arc::new(Reach::new(files, tunnel, env, outside));

    // In place of talia-tunnel.
    let mut asked = lent.restarts();
    let restarts: Arc<Mutex<Vec<(u64, u32)>>> = Arc::default();
    let holds = {
        let (lent, pid, around) = (Arc::clone(&lent), Arc::clone(&pid), Arc::clone(&around));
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
    let watching = Arc::clone(&reach);
    let watches = tokio::spawn(async move { watching.watch().await });
    lent.tell(held(1, 4));
    for part in [SETTLES, GOOD - SETTLES] {
        idle(&clock).await;
        clock.advance(part).await;
    }
    idle(&clock).await;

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
        idle(&clock).await;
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
        idle(&clock).await;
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
