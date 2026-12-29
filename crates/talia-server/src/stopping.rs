//! The stop hooks at the end of the server: which run side by side, which wait
//! for others, and how long anybody waits.
//!
//! The desktop app kills its server 5 seconds after it asked it to stop. All of
//! this ends well before that, so that the store is closed whatever hangs.

use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::time::Duration;

use futures_util::FutureExt as _;
use futures_util::future::join_all;
use talia_app::StopHook;
use talia_prims::{Clock, timeout};
use tokio_util::sync::CancellationToken;

/// When the hooks of a feature run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Turn {
    /// From the start, next to everything else.
    Beside,
    /// In this step. The steps follow one another, the hooks of one run side by
    /// side.
    Step(usize),
}

use Turn::{Beside, Step};

/// For each step, how long after the start of the stopping the next one begins
/// at the latest. What has not ended by then goes on beside it.
const STEPS: [Duration; 9] = [
    // What gives the agents work.
    Duration::from_millis(500),
    // What those start threads with.
    Duration::from_millis(600),
    // The workers, and what they use.
    Duration::from_millis(700),
    Duration::from_millis(800),
    Duration::from_millis(900),
    Duration::from_secs(1),
    // The agents. Claude's program gets 2 seconds to end by itself, and is told
    // to end then.
    Duration::from_millis(3500),
    // What the agents used.
    Duration::from_millis(3900),
    END,
];

/// How long after the start of the stopping nobody waits for a hook any more.
const END: Duration = Duration::from_secs(4);

/// A hook that takes longer is named in the log.
const SLOW: Duration = Duration::from_millis(500);

/// Every feature that has a stop hook. One that is missing here runs beside the
/// others; a test and the log name it.
const TURNS: &[(&str, Turn)] = &[
    ("handoff", Step(0)),
    ("schedules", Step(0)),
    ("settlement", Step(0)),
    ("triage", Step(0)),
    ("workflows", Step(0)),
    ("launch", Step(1)),
    ("engine", Step(2)),
    ("cmd-queue", Step(3)),
    ("run", Step(4)),
    ("checkpoints", Step(5)),
    // Ends the sessions, and writes down what they left open.
    ("recovery", Step(6)),
    ("antigravity", Step(7)),
    ("mcp", Step(7)),
    // An agent may still have one renewed.
    ("mcp-sign-ins", Step(7)),
    ("opencode", Step(7)),
    ("provider-logs", Step(7)),
    ("sessions", Step(7)),
    // Holds the agents of all others.
    ("agent-scope", Step(8)),
    ("connect", Beside),
    ("devices", Beside),
    ("host", Beside),
    ("install", Beside),
    ("notices", Beside),
    ("pages", Beside),
    ("preview", Beside),
    ("projects", Beside),
    ("providers", Beside),
    ("pull-requests", Beside),
    ("sign-ins", Beside),
    ("speech", Beside),
    ("storage", Beside),
    ("terminal", Beside),
    ("tunnel", Beside),
    ("usage", Beside),
    ("vcs", Beside),
    ("web", Beside),
];

fn named(feature: &str) -> Option<Turn> {
    let mut turns = TURNS.iter();
    turns
        .find(|(name, _)| *name == feature)
        .map(|(_, turn)| *turn)
}

fn turn(feature: &str) -> Turn {
    named(feature).unwrap_or(Beside)
}

/// A hook under way. It is never dropped half done: only the waiting ends.
struct Running {
    feature: &'static str,
    ended: CancellationToken,
}

/// The time since the server began to stop.
pub struct Stopping {
    clock: Arc<dyn Clock>,
    begun: Duration,
}

impl Stopping {
    pub fn begin(clock: Arc<dyn Clock>) -> Self {
        let begun = clock.monotonic();
        Self { clock, begun }
    }

    /// Waits for `work`, but not past the end of the stopping.
    pub async fn wait<F: Future>(&self, work: F) -> Option<F::Output> {
        self.wait_until(END, work).await
    }

    async fn wait_until<F: Future>(&self, limit: Duration, work: F) -> Option<F::Output> {
        let gone = self.clock.monotonic().saturating_sub(self.begun);
        timeout(&*self.clock, limit.saturating_sub(gone), work).await
    }

    fn start(&self, feature: &'static str, hook: StopHook) -> Running {
        let ended = CancellationToken::new();
        let (clock, guard) = (Arc::clone(&self.clock), ended.clone().drop_guard());
        tokio::spawn(async move {
            let _ended = guard;
            tracing::debug!(feature, "stop");
            let begun = clock.monotonic();
            match AssertUnwindSafe(async { hook().await })
                .catch_unwind()
                .await
            {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::error!(feature, %error, "stopping failed"),
                Err(_) => tracing::error!(feature, "stopping panicked"),
            }
            let took = clock.monotonic().saturating_sub(begun);
            if took > SLOW {
                let ms = took.as_millis();
                tracing::info!(feature, ms, "stopping took long");
            }
        });
        Running { feature, ended }
    }

    fn start_all(&self, hooks: &[(&'static str, StopHook)], of: Turn) -> Vec<Running> {
        let hooks = hooks.iter().filter(|(name, _)| turn(name) == of);
        hooks
            .map(|(feature, hook)| self.start(feature, Arc::clone(hook)))
            .collect()
    }

    /// Runs the hooks. Returns when all have ended, or at the end of the time.
    pub async fn run(&self, hooks: &[(&'static str, StopHook)]) {
        for (feature, _) in hooks.iter().filter(|(name, _)| named(name).is_none()) {
            tracing::warn!(feature, "has no turn among the stop hooks");
        }
        let mut running = self.start_all(hooks, Beside);
        for (step, limit) in STEPS.into_iter().enumerate() {
            let begun = running.len();
            running.extend(self.start_all(hooks, Step(step)));
            self.wait_until(limit, all(&running[begun..])).await;
        }
        self.wait(all(&running)).await;
        for hook in running.iter().filter(|hook| !hook.ended.is_cancelled()) {
            tracing::warn!(feature = hook.feature, "did not stop in time");
        }
    }
}

async fn all(running: &[Running]) {
    join_all(running.iter().map(|hook| hook.ended.cancelled())).await;
}

#[cfg(test)]
pub mod tests {
    use std::sync::{Mutex, PoisonError};

    use talia_app::{HookError, HookFuture};
    use talia_prims::ManualClock;

    use super::*;

    /// Whoever adds a hook decides what it waits for. Some features have theirs
    /// only with some settings, so a turn without a hook is no fault; one of a
    /// feature that is not among `features` is.
    pub fn every_hook_has_a_turn(hooks: &[(&'static str, StopHook)], features: &[&str]) {
        for (name, _) in hooks {
            assert!(named(name).is_some(), "{name} needs a line in TURNS");
        }
        for (name, _) in TURNS {
            assert!(features.contains(name), "no feature is called {name}");
        }
    }

    #[tokio::test]
    async fn a_hook_without_a_turn_runs_too() {
        let bench = Bench::default();
        let said = bench.stop(vec![bench.hook("a new one", Some(1))]).await;
        assert_eq!(said, ["0 a new one begins", "1 a new one ends", "1 closed"]);
    }

    #[derive(Clone, Default)]
    struct Bench {
        clock: ManualClock,
        said: Arc<Mutex<Vec<String>>>,
    }

    impl Bench {
        fn say(&self, text: String) {
            let at = self.clock.monotonic().as_millis();
            let mut said = self.said.lock().unwrap_or_else(PoisonError::into_inner);
            said.push(format!("{at} {text}"));
        }

        fn said(&self) -> Vec<String> {
            self.said
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        }

        /// A hook that takes `ms`, or for ever.
        fn hook(&self, feature: &'static str, ms: Option<u64>) -> (&'static str, StopHook) {
            let bench = self.clone();
            let hook = move || {
                let bench = bench.clone();
                Box::pin(async move {
                    bench.say(format!("{feature} begins"));
                    match ms {
                        Some(ms) => bench.clock.sleep(Duration::from_millis(ms)).await,
                        None => std::future::pending().await,
                    }
                    bench.say(format!("{feature} ends"));
                    Ok::<_, HookError>(())
                }) as HookFuture
            };
            (feature, Arc::new(hook))
        }

        /// Runs them, and says "closed" where the server closes its store.
        async fn stop(&self, hooks: Vec<(&'static str, StopHook)>) -> Vec<String> {
            let bench = self.clone();
            let stopped = tokio::spawn(async move {
                let stopping = Stopping::begin(Arc::new(bench.clock.clone()));
                stopping.run(&hooks).await;
                bench.say("closed".to_owned());
            });
            self.clock.advance(Duration::from_secs(20)).await;
            stopped.await.unwrap();
            self.said()
        }
    }

    #[tokio::test]
    async fn slow_hooks_run_side_by_side() {
        let bench = Bench::default();
        let hooks = ["tunnel", "connect", "terminal", "devices"];
        let hooks = hooks.map(|name| bench.hook(name, Some(1400)));
        let said = bench.stop(hooks.into()).await;
        assert!(said[..4].iter().all(|line| line.starts_with("0 ")));
        assert!(said[4..8].iter().all(|line| line.starts_with("1400 ")));
        assert_eq!(said[8..], ["1400 closed"]);
    }

    #[tokio::test]
    async fn what_needs_another_waits_for_it() {
        let bench = Bench::default();
        let hooks = vec![
            bench.hook("agent-scope", Some(10)),
            bench.hook("provider-logs", Some(10)),
            bench.hook("recovery", Some(2000)),
            bench.hook("engine", Some(100)),
            bench.hook("launch", Some(50)),
            bench.hook("schedules", Some(50)),
            bench.hook("tunnel", Some(1400)),
        ];
        let said = bench.stop(hooks).await;
        assert_eq!(
            said,
            [
                "0 tunnel begins",
                "0 schedules begins",
                "50 schedules ends",
                "50 launch begins",
                "100 launch ends",
                "100 engine begins",
                "200 engine ends",
                "200 recovery begins",
                "1400 tunnel ends",
                "2200 recovery ends",
                "2200 provider-logs begins",
                "2210 provider-logs ends",
                "2210 agent-scope begins",
                "2220 agent-scope ends",
                "2220 closed",
            ]
        );
    }

    #[tokio::test]
    async fn hooks_that_hang_keep_neither_the_others_nor_the_end() {
        let bench = Bench::default();
        let names = TURNS.iter().map(|(name, _)| *name);
        let hooks = names.map(|name| bench.hook(name, None)).collect();
        let said = bench.stop(hooks).await;
        assert_eq!(said.len(), TURNS.len() + 1);
        assert_eq!(said.last().unwrap(), "4000 closed");
        assert!(
            said.contains(&"1000 recovery begins".to_owned()),
            "{said:?}"
        );
    }

    /// A slow agent, and a worker that ends late: it is finished, not dropped.
    #[tokio::test]
    async fn a_hook_past_its_step_goes_on() {
        let bench = Bench::default();
        let hooks = vec![
            bench.hook("checkpoints", Some(2500)),
            bench.hook("recovery", Some(200)),
        ];
        let said = bench.stop(hooks).await;
        assert_eq!(
            said,
            [
                "0 checkpoints begins",
                "1000 recovery begins",
                "1200 recovery ends",
                "2500 checkpoints ends",
                "2500 closed",
            ]
        );
    }

    #[tokio::test]
    async fn a_hook_that_fails_or_panics_stops_nothing() {
        let bench = Bench::default();
        let fails: StopHook =
            Arc::new(|| Box::pin(async { Err(HookError::from("no")) }) as HookFuture);
        let panics: StopHook = Arc::new(|| -> HookFuture { panic!("a broken hook") });
        let hooks = vec![
            ("engine", fails),
            ("run", panics),
            bench.hook("recovery", Some(1)),
        ];
        let said = bench.stop(hooks).await;
        assert_eq!(said, ["0 recovery begins", "1 recovery ends", "1 closed"]);
    }
}
