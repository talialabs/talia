//! When the log deletes what nothing reads any more (`DatabaseStorage.ts:159-214`,
//! `EffectOutbox.ts:1040-1052`). What it deletes is in `prune.rs` and `purge.rs`.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;

use talia_kernel::Env;
use talia_store::Store;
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

/// How much of the write-ahead log may wait to be copied back before a long
/// job waits for it, in frames: what makes the checkpoint thread act at once
/// (`CheckpointPolicy::frames`). Left to grow, the log reaches the size at which
/// the writer copies it inside a commit, and whoever writes waits for that.
const BACKLOG: i64 = 4_000;
/// How often it looks whether that is done, and how often at most. A reader
/// that holds the log cannot stop the job. Nor is it worth waiting long: the
/// checkpoint thread, held once, tries again only after `BACKLOG` new frames or
/// `CheckpointPolicy::max_age`, and a job that waits writes none.
const LOOK: Duration = Duration::from_millis(20);
const LOOKS: u32 = 50;

/// Leaves the database to others between the steps of a long job.
pub(crate) struct Pace {
    /// Without one it never rests.
    slow: Option<(Env, Store)>,
    /// What the writes since the last rest took, and whether there were any.
    wrote: Duration,
    written: bool,
    /// The backlog it waits at next, and the one it starts with.
    wait_at: i64,
    backlog: i64,
}

impl Pace {
    pub fn none() -> Self {
        Self {
            slow: None,
            wrote: Duration::ZERO,
            written: false,
            wait_at: 0,
            backlog: 0,
        }
    }

    fn slow(env: &Env, store: &Store) -> Self {
        Self {
            slow: Some((env.clone(), store.clone())),
            wait_at: BACKLOG,
            backlog: BACKLOG,
            ..Self::none()
        }
    }

    /// Submits a write and notes how long it took, the wait for the writer
    /// with it: the busier that is, the longer the rest.
    pub async fn write<F: Future>(&mut self, submit: impl FnOnce() -> F) -> F::Output {
        let Some((env, _)) = &self.slow else {
            return submit().await;
        };
        let began = env.clock.monotonic();
        let answer = submit().await;
        self.wrote += env.clock.monotonic().saturating_sub(began);
        self.written = true;
        answer
    }

    /// After a step.
    pub async fn rest(&mut self) {
        let Some((env, store)) = &self.slow else {
            return;
        };
        if self.wrote >= SLICE {
            env.clock.sleep(self.wrote * RESTS).await;
            self.wrote = Duration::ZERO;
        }
        if !std::mem::take(&mut self.written) {
            return;
        }
        let Some((log, copied)) = write_ahead_log(store).await else {
            return;
        };
        if log - copied < self.wait_at {
            if log - copied < self.backlog {
                self.wait_at = self.backlog;
            }
            return;
        }
        // What is there now has to be copied, or the log to begin again.
        let mut now = (log, copied);
        for _ in 0..LOOKS {
            env.clock.sleep(LOOK).await;
            now = match write_ahead_log(store).await {
                Some(now) => now,
                None => return,
            };
            if now.0 < log {
                // It began again with somebody's write.
                self.wait_at = self.backlog;
                return;
            }
            if now.1 >= log {
                // What somebody wrote meanwhile would keep the log from ever
                // beginning again. It is little, so it is copied here, with
                // the writer held, and the next write starts over.
                if now.1 < now.0 {
                    copy_back(env, store).await;
                }
                self.wait_at = self.backlog;
                return;
            }
        }
        // Held by a reader: go on until there is as much again.
        tracing::debug!(frames = now.0 - now.1, "the write-ahead log is held");
        self.wait_at = now.0 - now.1 + self.backlog;
    }
}

/// Copies the write-ahead log back on the writer's connection, between writes.
/// Passive: it waits for no reader, and what it leaves, or cannot do, stays for
/// the checkpoint thread.
async fn copy_back(env: &Env, store: &Store) {
    let clock = env.clock.clone();
    let copied = store.exclusive(move |conn| -> Result<Duration, Failure> {
        let began = clock.monotonic();
        conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()))?;
        Ok(clock.monotonic().saturating_sub(began))
    });
    match copied.await {
        Ok(held) => tracing::debug!(
            milliseconds = held.as_millis(),
            "copied the rest of the write-ahead log back"
        ),
        Err(error) => tracing::debug!(%error, "could not copy the write-ahead log back"),
    }
}

/// The frames in the write-ahead log, and how many of them are copied back.
async fn write_ahead_log(store: &Store) -> Option<(i64, i64)> {
    let look = store.exclusive(|conn| -> Result<(i64, i64), Failure> {
        Ok(conn.query_row("PRAGMA wal_checkpoint(NOOP)", [], |row| {
            Ok((row.get(1)?, row.get(2)?))
        })?)
    });
    look.await.ok()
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
        let mut pace = Pace::slow(self.0.env.get(), self.store());
        self.prune_with(&mut pace).await?;
        self.prune_steps_of_a_large_database(&mut pace).await?;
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
                let mut pace = Pace::slow(self.0.env.get(), self.store());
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

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use talia_kernel::testing::env;
    use talia_prims::Clock;
    use talia_prims::clock::Sleep;
    use talia_store::rusqlite::Connection;
    use talia_store::{CheckpointPolicy, Options, StateDir};

    use super::*;

    /// Every look at it is `SLICE` later. It notes what it is asked to wait
    /// and never does; `meanwhile` is what happens during the next look at the
    /// write-ahead log.
    #[derive(Default)]
    struct Noting {
        looks: Mutex<u32>,
        waits: Mutex<Vec<Duration>>,
        meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    }

    impl Clock for Noting {
        fn now_millis(&self) -> i64 {
            0
        }

        fn monotonic(&self) -> Duration {
            let mut looks = self.looks.lock().unwrap();
            *looks += 1;
            SLICE * *looks
        }

        fn sleep(&self, duration: Duration) -> Sleep {
            self.waits.lock().unwrap().push(duration);
            if duration == LOOK {
                let meanwhile = self.meanwhile.lock().unwrap().take();
                if let Some(meanwhile) = meanwhile {
                    meanwhile();
                }
            }
            Box::pin(std::future::ready(()))
        }
    }

    async fn write(pace: &mut Pace, store: &Store, bytes: i64) {
        let write = pace.write(|| {
            store.write(move |tx| -> Result<(), Failure> {
                tx.execute("INSERT INTO paced VALUES (randomblob(?1))", [bytes])?;
                Ok(())
            })
        });
        write.await.unwrap();
    }

    #[tokio::test]
    async fn a_job_waits_until_what_is_in_the_write_ahead_log_is_copied_back() {
        let directory = tempfile::tempdir().unwrap();
        let state = StateDir::new(directory.path());
        let database = state.database();
        // Nothing copies the log here unless the test does.
        let mut options = Options::new(state);
        options.checkpoint = CheckpointPolicy {
            frames: i64::MAX,
            max_age: Duration::from_secs(3600),
            writer_backstop_frames: 1_000_000,
            ..CheckpointPolicy::default()
        };
        let store = Store::open(options).await.unwrap();
        let table = store.exclusive(|conn| -> Result<(), Failure> {
            conn.execute_batch("CREATE TABLE paced (x)")?;
            Ok(())
        });
        table.await.unwrap();
        let beside = database.clone();
        let copy = move || {
            let other = Connection::open(&database).unwrap();
            other
                .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(()))
                .unwrap();
        };
        copy();

        let clock = Arc::new(Noting::default());
        let env = Env {
            clock: clock.clone(),
            uuids: env().uuids,
        };
        let mut pace = Pace::slow(&env, &store);
        // More than the log holds by now, and less than the rows below take.
        let (log, copied) = write_ahead_log(&store).await.unwrap();
        (pace.backlog, pace.wait_at) = (log - copied + 20, log - copied + 20);
        let waited = || std::mem::take(&mut *clock.waits.lock().unwrap());

        // Little in the log: it rests for its write and goes on.
        write(&mut pace, &store, 10).await;
        pace.rest().await;
        assert_eq!(waited(), [SLICE]);

        // Much, and it is copied while the job looks.
        write(&mut pace, &store, 200_000).await;
        *clock.meanwhile.lock().unwrap() = Some(Box::new(copy.clone()));
        pace.rest().await;
        assert_eq!(waited(), [SLICE, LOOK]);

        // Somebody writes while it is being copied, which no copy of the other
        // thread takes along: the job copies that itself, so that the next
        // write starts the log over.
        write(&mut pace, &store, 200_000).await;
        let while_copying = {
            let copy = copy.clone();
            move || {
                let reader = Connection::open(&beside).unwrap();
                reader.execute_batch("BEGIN").unwrap();
                let count = "SELECT COUNT(*) FROM paced";
                reader.query_row(count, [], |_| Ok(())).unwrap();
                let other = Connection::open(&beside).unwrap();
                other.execute("INSERT INTO paced VALUES (1)", []).unwrap();
                copy();
                reader.execute_batch("COMMIT").unwrap();
            }
        };
        *clock.meanwhile.lock().unwrap() = Some(Box::new(while_copying));
        pace.rest().await;
        assert_eq!(waited(), [SLICE, LOOK]);
        let (log, copied) = write_ahead_log(&store).await.unwrap();
        assert_eq!(log, copied);

        // Much, and nobody copies it: it gives up after a while.
        write(&mut pace, &store, 200_000).await;
        pace.rest().await;
        let waits = waited();
        assert_eq!(waits.len(), 1 + LOOKS as usize);
        assert!(waits[1..].iter().all(|wait| *wait == LOOK));
        // And does not wait again until there is as much again.
        write(&mut pace, &store, 10).await;
        pace.rest().await;
        assert_eq!(waited(), [SLICE]);
        write(&mut pace, &store, 200_000).await;
        pace.rest().await;
        assert_eq!(waited().len(), 1 + LOOKS as usize);

        // Nothing written, nothing to look at.
        pace.rest().await;
        assert_eq!(waited(), []);
        store.close().await;
    }
}
