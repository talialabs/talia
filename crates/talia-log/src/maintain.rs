//! When the log deletes what nothing reads any more (`DatabaseStorage.ts:159-214`,
//! `EffectOutbox.ts:1040-1052`). What it deletes is in `prune.rs` and `purge.rs`.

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

const SLICE: Duration = Duration::from_millis(25);
/// How long it rests for the time it worked: a tenth of the time is work.
const RESTS: u32 = 9;

/// Leaves the database to others between the steps of a long job.
pub(crate) struct Pace {
    /// Without one it never rests.
    env: Option<Env>,
    since: Duration,
}

impl Pace {
    pub fn none() -> Self {
        Self {
            env: None,
            since: Duration::ZERO,
        }
    }

    fn slow(env: &Env) -> Self {
        Self {
            since: env.clock.monotonic(),
            env: Some(env.clone()),
        }
    }

    pub async fn rest(&mut self) {
        let Some(env) = &self.env else { return };
        let worked = env.clock.monotonic().saturating_sub(self.since);
        if worked < SLICE {
            return;
        }
        env.clock.sleep(worked * RESTS).await;
        self.since = env.clock.monotonic();
    }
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
        let pruned = self.prune_with(&mut pace).await?;
        if let Some(file) = self.last_pass_file().await? {
            let at = self.0.now().epoch_millis().to_string();
            if let Err(error) = tokio::fs::write(file, at).await {
                tracing::debug!(%error, "could not note when the log was last made smaller");
            }
        }
        if pruned.purged > 0 {
            tracing::info!(rows = pruned.purged, "purged deleted threads");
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
