//! When the log deletes what nothing reads any more (`DatabaseStorage.ts:159-214`,
//! `EffectOutbox.ts:1040-1052`). What it deletes is in `prune.rs` and `purge.rs`.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use talia_kernel::Env;
use tokio_util::sync::CancellationToken;

use crate::Log;
use crate::error::Failure;

const FIRST_PASS: Duration = Duration::from_secs(60);
const PASSES: Duration = Duration::from_secs(6 * 60 * 60);
const EFFECTS: Duration = Duration::from_secs(60 * 60);
/// When the last pass ended, beside the database: also a pass that deletes
/// nothing reads the whole log, so a restart does not begin another.
const LAST_PASS: &str = "compacted-at-v2";

/// A long job rests once its writes have taken this long since it last did.
const SLICE: Duration = Duration::from_millis(25);
/// How long it rests for the time they took. Upstream rests nine times as long,
/// after reading too, and a first pass over a large home takes hours that way.
/// A read holds nobody up, and a write of another waits for one of these at
/// most, however long the rest.
const RESTS: u32 = 1;
/// How often a long job says how far it is.
const SAYS: Duration = Duration::from_secs(5 * 60);

/// Leaves the database to others between the steps of a long job.
pub(crate) struct Pace {
    /// Without one it never rests.
    env: Option<Env>,
    /// What the writes since the last rest took.
    wrote: Duration,
}

impl Pace {
    pub fn none() -> Self {
        Self {
            env: None,
            wrote: Duration::ZERO,
        }
    }

    fn slow(env: &Env) -> Self {
        Self {
            env: Some(env.clone()),
            wrote: Duration::ZERO,
        }
    }

    /// Submits a write and notes how long it took, the wait for the writer
    /// with it: the busier that is, the longer the rest.
    pub async fn write<F: Future>(&mut self, submit: impl FnOnce() -> F) -> F::Output {
        let Some(env) = &self.env else {
            return submit().await;
        };
        let began = env.clock.monotonic();
        let answer = submit().await;
        self.wrote += env.clock.monotonic().saturating_sub(began);
        answer
    }

    pub async fn rest(&mut self) {
        let Some(env) = &self.env else { return };
        if self.wrote < SLICE {
            return;
        }
        env.clock.sleep(self.wrote * RESTS).await;
        self.wrote = Duration::ZERO;
    }
}

/// What a pass says at info level: that it begins to delete, how far it is
/// when nothing was said for a few minutes, whatever it was doing, and what a
/// walk that said something did. A short walk with nothing to delete is silent.
pub(crate) struct Report {
    /// Without one it says nothing.
    env: Option<Env>,
    what: &'static str,
    /// When the walk began, and when anything was last said.
    began: Duration,
    said: Duration,
    /// Whether anything was said of this walk, and that it deletes.
    spoke: bool,
    deleting: bool,
}

impl Report {
    pub fn new(env: Env) -> Self {
        let now = env.clock.monotonic();
        Self {
            env: Some(env),
            what: "",
            began: now,
            said: now,
            spoke: false,
            deleting: false,
        }
    }

    pub fn none() -> Self {
        Self {
            env: None,
            what: "",
            began: Duration::ZERO,
            said: Duration::ZERO,
            spoke: false,
            deleting: false,
        }
    }

    fn now(&self) -> Duration {
        match &self.env {
            Some(env) => env.clock.monotonic(),
            None => Duration::ZERO,
        }
    }

    /// The next walk of the pass. The time since something was said goes on.
    pub fn walk(&mut self, what: &'static str) {
        self.what = what;
        self.began = self.now();
        (self.spoke, self.deleting) = (false, false);
    }

    /// Before a row goes, once a walk.
    pub fn deletes(&mut self) {
        if self.env.is_none() || self.deleting {
            return;
        }
        (self.spoke, self.deleting) = (true, true);
        self.said = self.now();
        tracing::info!(what = self.what, "deleting what the log no longer needs");
    }

    /// Whether it is time to say how far the walk is.
    fn due(&mut self) -> bool {
        let now = self.now();
        let due = self.env.is_some() && now.saturating_sub(self.said) >= SAYS;
        if due {
            (self.said, self.spoke) = (now, true);
        }
        due
    }

    /// After a step that only reads what must stay: `at` of `of`.
    /// Without `of` nobody knows how much there is.
    pub fn looked(&mut self, step: &'static str, at: i64, of: Option<i64>) {
        if self.due() {
            let percent = of.map(|of| percent(at, of));
            tracing::info!(
                what = self.what,
                step,
                percent,
                "still finding what must stay"
            );
        }
    }

    /// After a step of the walk that deletes.
    pub fn so_far(&mut self, at: i64, of: i64, deleted: u64) {
        if self.due() {
            let percent = percent(at, of);
            tracing::info!(
                what = self.what,
                percent,
                deleted,
                "still going through the log"
            );
        }
    }

    pub fn end(&mut self, deleted: u64) {
        if !self.spoke {
            return;
        }
        let seconds = self.now().saturating_sub(self.began).as_secs();
        self.said = self.now();
        tracing::info!(
            what = self.what,
            rows = deleted,
            seconds,
            "deleted what the log no longer needs"
        );
    }
}

fn percent(at: i64, of: i64) -> i64 {
    at.clamp(0, of.max(0)).saturating_mul(100) / of.max(1)
}

impl Log {
    async fn last_pass_file(&self) -> Result<Option<PathBuf>, Failure> {
        let read = self.store().read(|conn| -> Result<_, Failure> {
            let folder = conn.path().map(Path::new).and_then(Path::parent);
            Ok(folder.map(|folder| folder.join(LAST_PASS)))
        });
        read.await
    }

    async fn until_first_pass(&self) -> Duration {
        let Ok(Some(file)) = self.last_pass_file().await else {
            return FIRST_PASS;
        };
        let last = tokio::fs::read_to_string(file).await.ok();
        let Some(last) = last.and_then(|text| text.trim().parse::<i64>().ok()) else {
            return FIRST_PASS;
        };
        let since = self.0.now().epoch_millis().saturating_sub(last);
        let left = i64::try_from(PASSES.as_millis()).unwrap_or(i64::MAX);
        let left = u64::try_from(left.saturating_sub(since)).unwrap_or(0);
        Duration::from_millis(left).clamp(FIRST_PASS, PASSES)
    }

    async fn pass(&self) -> Result<(), Failure> {
        let mut pace = Pace::slow(self.0.env.get());
        self.prune_with(&mut pace).await?;
        if let Some(file) = self.last_pass_file().await? {
            let at = self.0.now().epoch_millis().to_string();
            if let Err(error) = tokio::fs::write(file, at).await {
                tracing::debug!(%error, "could not note when the log was last made smaller");
            }
        }
        Ok(())
    }

    /// Runs until `stop`: a pass over the log every six hours, and the effects
    /// that ended every hour. What one could not do, the next one does.
    pub(crate) async fn maintain(&self, stop: CancellationToken) {
        let clock = &self.0.env.get().clock;
        let log = async {
            clock.sleep(self.until_first_pass().await).await;
            loop {
                if let Err(error) = self.pass().await {
                    tracing::warn!(%error, "could not delete what the log no longer needs");
                }
                clock.sleep(PASSES).await;
            }
        };
        let effects = async {
            loop {
                let mut pace = Pace::slow(self.0.env.get());
                if let Err(error) = self.prune_effects(&mut pace).await {
                    tracing::warn!(%error, "could not delete effects that ended");
                }
                clock.sleep(EFFECTS).await;
            }
        };
        let _: Option<((), ())> = stop
            .run_until_cancelled(async { tokio::join!(log, effects) })
            .await;
    }
}
