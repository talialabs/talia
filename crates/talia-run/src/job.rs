//! What stays the same while a run is executed, and the one write that must
//! happen before it is let go: whoever starts a run ends it.

use std::any::Any;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::FutureExt;
use talia_app::{Need, Want};
use talia_kernel::{
    Cause, CheckpointScopes, DelegateLaunches, Env, EventSink, MediaSizes, ReadError, RunControls,
    Sessions, SettingsReader, SinkError, TimedRetries, Write, cause,
};
use talia_model::*;
use talia_provider::failure::{FailureInput, FailurePlace, known_message, provider_failure};
use talia_provider::{AppContextNotes, SessionRuntime};
use talia_rules::database_error_message;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

use crate::finish::{Finish, RunRecords, if_running, reduced};
use crate::ingest::{Ingestor, Origin, mentions};

/// What every run uses.
pub(crate) struct Services {
    pub ingestor: Arc<Ingestor>,
    pub sessions: Need<dyn Sessions>,
    pub settings: Need<dyn SettingsReader>,
    pub checkpoints: Want<dyn CheckpointScopes>,
    /// What MCP apps told the model, which goes with each turn.
    pub app_notes: Want<dyn AppContextNotes>,
    pub launches: Want<dyn DelegateLaunches>,
    pub media_sizes: Want<dyn MediaSizes>,
    pub tasks: TaskTracker,
    /// The server is stopping: runs are left as they are, and the recovery at
    /// the next start settles them.
    pub stopping: CancellationToken,
}

impl Services {
    pub fn sink(&self) -> &Arc<dyn EventSink> {
        self.ingestor.sink.get()
    }
    pub fn env(&self) -> &Env {
        self.ingestor.env.get()
    }
}

/// `RunExecutionIngestError`.
#[derive(Clone, Debug, thiserror::Error)]
#[error("Failed while ingesting orchestration V2 run execution {run}.")]
pub(crate) struct Fault {
    pub run: RunId,
    #[source]
    pub cause: Cause,
}

/// A bug in this server. The text is for the log only.
#[derive(Debug, thiserror::Error)]
#[error("panicked: {0}")]
struct Panicked(String);

/// Runs `work`; a panic in it becomes an error, so that its run still ends.
pub(crate) async fn caught<T>(work: impl Future<Output = Result<T, Cause>>) -> Result<T, Cause> {
    match AssertUnwindSafe(work).catch_unwind().await {
        Ok(result) => result,
        Err(payload) => Err(panicked(&*payload)),
    }
}

pub(crate) fn panicked(payload: &(dyn Any + Send)) -> Cause {
    let text = payload.downcast_ref::<String>().cloned();
    let text = text.or_else(|| {
        payload
            .downcast_ref::<&str>()
            .map(|text| (*text).to_owned())
    });
    cause(Panicked(text.unwrap_or_default()))
}

/// `userFacingDatabaseErrorMessage`: what to do about a failed database
/// request, by SQLite's result code where the error has one.
fn database_message(error: &(dyn std::error::Error + 'static)) -> Option<&'static str> {
    let mut next = Some(error);
    let mut database = false;
    while let Some(mut error) = next {
        // A cause is held in an `Arc`, which is an error of its own.
        while let Some(shared) = error.downcast_ref::<Cause>() {
            error = &**shared;
        }
        if let Some(sqlite) = error.downcast_ref::<rusqlite::ffi::Error>() {
            return Some(database_error_message(Some(sqlite.extended_code)));
        }
        next = error.source();
        match error.downcast_ref::<ReadError>() {
            Some(ReadError::Failed { cause }) => {
                database = true;
                next = Some(&**cause);
            }
            _ => {
                database |= matches!(
                    error.downcast_ref(),
                    Some(
                        SinkError::Write { cause: Some(_), .. }
                            | SinkError::Stream { cause: Some(_), .. }
                    )
                );
            }
        }
    }
    database.then(|| database_error_message(None))
}

/// The failure row's text for an error of this server.
pub(crate) fn server_failure(error: &(dyn std::error::Error + 'static)) -> ProviderFailure {
    let known = known_message(error);
    let message = known.as_deref().or_else(|| database_message(error));
    provider_failure(FailureInput {
        cause: Some(error),
        message,
        ..FailureInput::default()
    })
}

const FIRST_RETRY: Duration = Duration::from_secs(1);
const LONGEST_RETRY: Duration = Duration::from_secs(30);

pub(crate) struct Job {
    pub services: Arc<Services>,
    pub records: RunRecords,
    pub origin: Origin,
    pub session_id: ProviderSessionId,
    pub session: Arc<dyn SessionRuntime>,
    pub controls: Arc<dyn RunControls>,
    /// Stands for a turn that failed before the agent named one.
    pub failed_turn: ProviderTurnId,
    pub first_item_ordinal: u64,
    /// Retries of this run whose delay the launches of its account know.
    pub retries: TimedRetries,
    thread: Mutex<ProviderThread>,
}

impl Job {
    pub fn new(
        services: Arc<Services>,
        records: RunRecords,
        thread: ProviderThread,
        session: (ProviderSessionId, Arc<dyn SessionRuntime>),
        controls: Arc<dyn RunControls>,
        provider_turn_ordinal: u64,
    ) -> Self {
        let run = &records.run;
        let failed_turn = records.attempt.provider_turn_id.clone().unwrap_or_else(|| {
            derive::provider_turn(&thread.driver, &format!("failed:{}", records.attempt.id))
        });
        Self {
            origin: Origin {
                driver: thread.driver.clone(),
                instance: run.provider_instance_id.clone(),
                thread: run.thread_id.clone(),
                run: run.id.clone(),
                run_ordinal: run.ordinal,
                attempt: records.attempt.id.clone(),
                node: records.root_node.id.clone(),
                provider_thread: thread.id.clone(),
            },
            services,
            records,
            session_id: session.0,
            session: session.1,
            controls,
            failed_turn,
            first_item_ordinal: provider_turn_ordinal * 100,
            retries: TimedRetries::default(),
            thread: Mutex::new(thread),
        }
    }

    fn lock_thread(&self) -> MutexGuard<'_, ProviderThread> {
        self.thread.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The latest stored snapshot of the run's native thread.
    pub fn thread(&self) -> ProviderThread {
        self.lock_thread().clone()
    }

    pub fn set_thread(&self, thread: ProviderThread) {
        *self.lock_thread() = thread;
    }

    pub fn now(&self) -> Timestamp {
        self.services.env().now()
    }

    /// `None` when the server stops first.
    pub async fn unless_stopping<T>(&self, work: impl Future<Output = T>) -> Option<T> {
        tokio::select! {
            biased;
            () = self.services.stopping.cancelled() => None,
            output = work => Some(output),
        }
    }

    /// Writes the last events. False when the run is no longer this attempt's
    /// to end, because it was stopped, for example.
    pub async fn write(
        &self,
        finish: &Finish<'_>,
        unless_interrupted: bool,
    ) -> Result<bool, SinkError> {
        let env = self.services.env();
        let sink = self.services.sink();
        let written = sink
            .write(Write {
                guard: if_running(&self.records, unless_interrupted),
                ..self.records.finish(env, finish)
            })
            .await?;
        if !written.committed && !finish.handoffs.is_empty() {
            let events = self
                .records
                .restored_handoffs(env, finish.handoffs, finish.at);
            let write = Write {
                events,
                ..Write::default()
            };
            sink.write(write).await?;
        }
        Ok(written.committed)
    }

    /// Ends the run as failed, for as long as it takes. Each attempt that
    /// cannot succeed as it is leaves out more of what the agent sent.
    pub async fn fail(&self, finish: &Finish<'_>) {
        let run = &self.records.run.id;
        let without_turn = Finish {
            abandoned_turn: None,
            ..finish.clone()
        };
        let without_agent_data = reduced(finish);
        let mut versions = [&without_agent_data, &without_turn, finish].to_vec();
        if finish.abandoned_turn.is_none() {
            versions.remove(1);
        }
        let mut delay = FIRST_RETRY;
        loop {
            let version = versions.last().copied().unwrap_or(&without_agent_data);
            let written = caught(async { self.write(version, false).await.map_err(cause) }).await;
            let Err(error) = written else {
                return;
            };
            tracing::warn!(%run, %error, source = ?error, "the end of a failed run could not be stored");
            // These two repeat with the same data.
            let repeats = mentions(&*error, "UNIQUE constraint failed") || error.is::<Panicked>();
            if versions.len() > 1 && repeats {
                versions.pop();
                continue;
            }
            let pause = self.services.env().clock.sleep(delay);
            if self.unless_stopping(pause).await.is_none() {
                return;
            }
            delay = (delay * 2).min(LONGEST_RETRY);
        }
    }

    pub fn failure_place(&self, turn: ProviderTurnId, ordinal: u64) -> FailurePlace {
        FailurePlace {
            id: None,
            driver: self.origin.driver.clone(),
            thread: self.origin.thread.clone(),
            run: Some(self.origin.run.clone()),
            node: Some(self.origin.node.clone()),
            provider_thread: self.origin.provider_thread.clone(),
            provider_turn: turn,
            ordinal,
        }
    }

    pub fn fault(&self, cause: Cause) -> Fault {
        Fault {
            run: self.origin.run.clone(),
            cause,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `rusqlite` behind a transparent error of its own, as the log's writes
    /// report it.
    #[derive(Debug, thiserror::Error)]
    #[error(transparent)]
    struct Wrapped(#[from] rusqlite::Error);

    fn shown(cause_of_the_write: Cause) -> String {
        let fault = Fault {
            run: "run:1".try_into().expect("an id"),
            cause: cause(SinkError::Write {
                event_count: 1,
                cause: Some(cause_of_the_write),
            }),
        };
        server_failure(&fault).message.to_string()
    }

    #[test]
    fn a_full_disk_says_what_to_do_about_it() {
        // `SQLITE_FULL`, and an extended code of `SQLITE_IOERR`.
        for (code, advice) in [(13, "(SQLITE_FULL)"), (3338, "(SQLITE_IOERR)")] {
            let sqlite = rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), None);
            assert!(shown(cause(Wrapped(sqlite))).contains(advice), "{advice}");
        }
        assert!(shown(cause("no code")).starts_with("The T3 Code server could not complete"));
    }
}
