//! That the server was frozen (`observability/EventLoopMonitor.ts`): a timer
//! that comes late says so. A freeze of five seconds or more is in the config
//! (`lastEventLoopStall`) for five minutes, so that the app can say after
//! reconnecting why the server was away. Upstream also writes a file of them.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Map, Value, json};
use talia_app::{ClientSession, ConfigPart, Need, Phase, Registry};
use talia_kernel::Env;
use talia_prims::DateTimeUtc;

const TIMER: Duration = Duration::from_secs(1);
/// Looked at this often, and when a client asks for the config.
const SAMPLE_EVERY: u32 = 30;
const STALL_MS: u64 = 2000;
/// Long enough that users felt it.
const NOTICEABLE_MS: u64 = 5000;
/// Clients show what they get, so an old stall must not explain a new drop.
const NOTICEABLE_AGE_MS: i64 = 5 * 60_000;

#[derive(Default)]
struct State {
    /// When the timer last ran, on the monotonic clock.
    ticked: Option<Duration>,
    /// The longest lateness since the last sample.
    longest: Duration,
    /// When it was seen, in milliseconds since the epoch, and what the wire says.
    noticeable: Option<(i64, Value)>,
}

#[derive(Default)]
struct Stalls(Mutex<State>);

impl Stalls {
    fn tick(&self, now: Duration) {
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(before) = state.ticked.replace(now) {
            let late = now.saturating_sub(before).saturating_sub(TIMER);
            state.longest = state.longest.max(late);
        }
    }

    /// Takes the longest lateness, the one still going on included. `now` is
    /// on the monotonic clock and `at` since the epoch, in milliseconds.
    fn sample(&self, now: Duration, at: i64, load: Option<f64>, cpus: usize) {
        self.tick(now);
        let mut state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let late = std::mem::take(&mut state.longest);
        let late = u64::try_from(late.as_millis()).unwrap_or(u64::MAX);
        if late <= STALL_MS {
            return;
        }
        tracing::warn!("event loop stalled for {late} ms");
        if late < NOTICEABLE_MS {
            return;
        }
        let Some(seen) = DateTimeUtc::from_millis(at) else {
            return;
        };
        let mut stall = json!({"detectedAt": seen.format_iso(), "durationMs": late});
        if let Some(load) = load.filter(|load| *load > 0.0) {
            stall["loadAverage"] = json!((load * 10.0).round() / 10.0);
        }
        stall["cpuCount"] = json!(cpus);
        state.noticeable = Some((at, stall));
    }

    fn noticeable(&self, at: i64) -> Option<Value> {
        let state = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (seen, stall) = state.noticeable.as_ref()?;
        (at - seen <= NOTICEABLE_AGE_MS).then(|| stall.clone())
    }
}

struct Part {
    stalls: Arc<Stalls>,
    env: Need<Env>,
}

/// The machine's load and processors now.
fn sample(stalls: &Stalls, env: &Env) {
    let load = match cfg!(target_os = "macos") {
        true => Some(sysinfo::System::load_average().one),
        false => std::fs::read_to_string("/proc/loadavg")
            .ok()
            .and_then(|text| text.split(' ').next()?.parse().ok()),
    };
    let cpus = std::thread::available_parallelism().map_or(1, usize::from);
    stalls.sample(env.clock.monotonic(), env.clock.now_millis(), load, cpus);
}

impl ConfigPart for Part {
    fn current(&self, _: &ClientSession, _: &Value) -> Map<String, Value> {
        let env = self.env.get();
        // A stall that ended just before a client reconnected is in it.
        sample(&self.stalls, env);
        let stall = self.stalls.noticeable(env.clock.now_millis());
        stall
            .map(|stall| Map::from_iter([("lastEventLoopStall".to_owned(), stall)]))
            .unwrap_or_default()
    }
}

/// Watches from the server's start and puts what it saw into the config.
pub(crate) fn register(app: &mut Registry) {
    let stalls = Arc::new(Stalls::default());
    let env = app.needs::<Env>();
    app.slot::<talia_app::ConfigParts>().0.push(Arc::new(Part {
        stalls: Arc::clone(&stalls),
        env: env.clone(),
    }));
    app.on_start(Phase::Background, move |stop| {
        let (stalls, env) = (Arc::clone(&stalls), env.clone());
        async move {
            tokio::spawn(async move {
                let env = env.get();
                let mut ticks = 0;
                stalls.tick(env.clock.monotonic());
                loop {
                    tokio::select! {
                        () = env.clock.sleep(TIMER) => {}
                        () = stop.cancelled() => return,
                    }
                    ticks = (ticks + 1) % SAMPLE_EVERY;
                    if ticks == 0 {
                        sample(&stalls, env);
                    } else {
                        stalls.tick(env.clock.monotonic());
                    }
                }
            });
            Ok(())
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: i64 = 1_780_000_000_000;

    #[test]
    fn a_long_freeze_is_told_for_five_minutes() {
        let stalls = Stalls::default();
        let after = |seconds: u64| Duration::from_secs(seconds);
        stalls.tick(after(0));
        stalls.tick(after(1));
        // Two seconds late: a stall too short to speak of.
        stalls.tick(after(5));
        stalls.sample(after(6), AT, Some(1.0), 4);
        assert_eq!(stalls.noticeable(AT), None);

        // Late by seven seconds, then on time until it is looked at.
        stalls.tick(after(14));
        stalls.tick(after(15));
        stalls.sample(after(16), AT, Some(3.26), 4);
        assert_eq!(
            stalls.noticeable(AT + NOTICEABLE_AGE_MS),
            Some(json!({
                "detectedAt": "2026-05-28T20:26:40.000Z",
                "durationMs": 7000,
                "loadAverage": 3.3,
                "cpuCount": 4,
            }))
        );
        assert_eq!(stalls.noticeable(AT + NOTICEABLE_AGE_MS + 1), None);
        // A freeze that still runs when a client asks.
        stalls.sample(after(30), AT + 1, None, 2);
        assert_eq!(
            stalls
                .noticeable(AT + 1)
                .map(|stall| stall["durationMs"].clone()),
            Some(json!(13000))
        );
    }
}
