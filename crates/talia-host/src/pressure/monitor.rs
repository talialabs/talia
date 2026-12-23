//! `HostResources.pressure`: one sampler for everybody who listens, every five
//! seconds, and none while nobody does. A new listener gets the latest reading;
//! after that only changes are sent.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures_util::stream::{BoxStream, StreamExt as _};
use serde_json::{Value, json};
use talia_app::{Need, ServerOptions};
use talia_kernel::Env;
use tokio::sync::watch;

use super::sampler::Sampler;

const INTERVAL: Duration = Duration::from_secs(5);

type Readings = watch::Sender<Option<Value>>;

#[derive(Clone)]
pub(crate) struct Monitor {
    sampler: Arc<Sampler>,
    env: Need<Env>,
    options: Need<ServerOptions>,
    /// While a sampling task runs.
    running: Arc<Mutex<Option<Readings>>>,
}

impl Monitor {
    pub(crate) fn new(sampler: Sampler, env: Need<Env>, options: Need<ServerOptions>) -> Self {
        Self {
            sampler: Arc::new(sampler),
            env,
            options,
            running: Arc::default(),
        }
    }

    fn listen(&self) -> watch::Receiver<Option<Value>> {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(readings) = running.as_ref() {
            return readings.subscribe();
        }
        let (readings, listener) = watch::channel(None);
        *running = Some(readings.clone());
        let monitor = self.clone();
        tokio::spawn(async move { monitor.run(readings).await });
        listener
    }

    async fn run(self, readings: Readings) {
        let base = self.options.get().base_dir.clone();
        let folders = [base.clone(), base.join("worktrees")];
        loop {
            let clock = Arc::clone(&self.env.get().clock);
            let reading = self.sampler.sample(clock.as_ref(), &folders).await;
            readings.send_if_modified(|last| {
                let changed = last.as_ref() != Some(&reading);
                if changed {
                    *last = Some(reading);
                }
                changed
            });
            tokio::select! {
                () = clock.sleep(INTERVAL) => {}
                () = readings.closed() => {}
            }
            let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
            // Somebody may have come in between.
            if readings.receiver_count() == 0 {
                *running = None;
                return;
            }
        }
    }

    /// The reading now and each that differs from the one before.
    pub(crate) fn readings(&self) -> BoxStream<'static, Value> {
        let listener = self.listen();
        futures_util::stream::unfold(
            (listener, None::<Value>),
            |(mut listener, last)| async move {
                loop {
                    let now = listener.borrow_and_update().clone();
                    if let Some(now) = now.filter(|now| last.as_ref() != Some(now)) {
                        return Some((now.clone(), (listener, Some(now))));
                    }
                    listener.changed().await.ok()?;
                }
            },
        )
        .boxed()
    }

    /// `readPressure`: the latest reading, taking one when nobody listens.
    pub(crate) async fn read(&self) -> Value {
        let first = self.readings().next().await;
        first.unwrap_or_else(|| {
            json!({
                "memory": "none", "cpu": "none", "io": "none", "disk": "none",
                "diskFreeBytes": null, "heaviestAgents": [],
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use talia_prims::{ManualClock, SeededRandom, Uuids};

    use super::super::sampler::{Agent, Agents, Disks};
    use super::*;
    use crate::limits::Files;

    /// Memory pressure on every second reading of the machine.
    #[derive(Default)]
    struct Flapping(AtomicUsize);

    impl Files for Flapping {
        fn read(&self, path: &str) -> String {
            if path != "/proc/pressure/memory" {
                return String::new();
            }
            // Two calm samples, then a stall.
            let stalled = self.0.fetch_add(1, Ordering::SeqCst) >= 2;
            let full = if stalled { "50.00" } else { "0.00" };
            format!("full avg10={full} avg60=0.00\n")
        }
    }

    struct Nothing;

    impl Disks for Nothing {
        fn space(&self, _: &Path) -> Option<(u64, u64)> {
            None
        }
    }

    #[async_trait::async_trait]
    impl Agents for Nothing {
        async fn groups(&self) -> Option<talia_agent_scope::AgentGroups> {
            None
        }

        fn read(&self, _: Option<&str>) -> Vec<Agent> {
            Vec::new()
        }
    }

    /// Lets the intervals pass until the machine has been read `samples` times.
    /// A sample also sleeps, to bound its look at the disk, so the sleepers
    /// cannot be counted.
    async fn sampled(clock: &ManualClock, read: &Flapping, samples: usize) {
        while read.0.load(Ordering::SeqCst) < samples {
            if clock.sleepers() > 0 {
                clock.advance(INTERVAL).await;
            }
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn samples_only_while_somebody_listens_and_sends_changes() {
        let files = Arc::new(Flapping::default());
        let read = Arc::clone(&files);
        let sampler = Sampler::new(files, Arc::new(Nothing), Arc::new(Nothing));
        let clock = ManualClock::default();
        let random = Arc::new(SeededRandom::from_number(1));
        let env = Env {
            uuids: Arc::new(Uuids::new(random, Arc::new(clock.clone()))),
            clock: Arc::new(clock.clone()),
        };
        let options = ServerOptions {
            host: None,
            port: 0,
            base_dir: "/data".into(),
            state_dir: "/data/userdata".into(),
            cwd: "/".into(),
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        };
        let monitor = Monitor::new(
            sampler,
            Need::ready(Arc::new(env)),
            Need::ready(Arc::new(options)),
        );
        assert_eq!(read.0.load(Ordering::SeqCst), 0, "nobody listens yet");

        let mut listener = monitor.readings();
        let first = listener.next().await.expect("a reading");
        assert_eq!(first["memory"], "none");
        // The same again is not sent: the next one to arrive is the stall.
        sampled(&clock, &read, 3).await;
        let second = listener.next().await.expect("a change");
        assert_eq!(second["memory"], "severe");
        // Another listener gets the latest without a sample of its own.
        let samples = read.0.load(Ordering::SeqCst);
        assert_eq!(monitor.read().await, second);
        assert_eq!(read.0.load(Ordering::SeqCst), samples);

        drop(listener);
        while monitor.running.lock().expect("not poisoned").is_some() {
            tokio::task::yield_now().await;
        }
        assert_eq!(clock.sleepers(), 0, "and stops when all have gone");
    }
}
