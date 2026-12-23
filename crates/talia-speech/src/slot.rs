//! At most one model of a kind downloads, and at most one operation changes or
//! uses the models at a time (`SpeechService.ts` and
//! `LocalSpeechSynthesis.ts` alike).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::fetch::Progress;

/// How a download ended.
#[derive(Clone, Debug)]
pub(crate) enum Outcome {
    Installed,
    Cancelled,
    /// With what a person is told, if there is anything to say, and what the
    /// log gets.
    Failed(Option<String>, String),
}

/// A download that runs.
#[derive(Clone)]
pub(crate) struct Transfer {
    pub model: String,
    /// The model's files.
    pub progress: Arc<Progress>,
    /// The engine's part, when it is fetched with the model.
    pub engine: Arc<Progress>,
    pub engine_size: u64,
    /// The bytes it all comes to, where the download finds that out.
    pub size: Arc<AtomicU64>,
    cancel: CancellationToken,
    done: watch::Receiver<Option<Outcome>>,
}

impl Transfer {
    /// How many bytes have come.
    pub(crate) fn downloaded(&self) -> u64 {
        self.progress.downloaded.load(Ordering::Relaxed)
            + self.engine.downloaded.load(Ordering::Relaxed)
    }

    /// Whether only a check is left.
    pub(crate) fn verifying(&self) -> bool {
        let engine = self.engine.downloaded.load(Ordering::Relaxed);
        self.engine.verifying.load(Ordering::Relaxed)
            || self.progress.verifying.load(Ordering::Relaxed) && engine >= self.engine_size
    }

    /// Waits for the download to end.
    pub(crate) async fn outcome(mut self) -> Outcome {
        let ended = self.done.wait_for(Option::is_some).await;
        let ended = ended.ok().and_then(|outcome| outcome.clone());
        // Nothing was told: the task that ran it panicked.
        ended.unwrap_or_else(|| Outcome::Failed(None, "the download broke off".to_owned()))
    }

    /// Stops it and waits until it has. What it received is kept for later.
    pub(crate) async fn stop(self) {
        self.cancel.cancel();
        self.outcome().await;
    }
}

#[derive(Default)]
struct State {
    download: Option<Transfer>,
    busy: bool,
    closing: bool,
}

#[derive(Default)]
pub(crate) struct Slot {
    state: Mutex<State>,
}

/// Frees the slot of the download that runs, however its task ends.
struct Release(Arc<Slot>);

impl Drop for Release {
    fn drop(&mut self) {
        self.0.state().download = None;
    }
}

/// The one operation that may run; another is refused until this is dropped.
pub(crate) struct Busy(Arc<Slot>);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.state().busy = false;
    }
}

impl Slot {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The download that runs.
    pub(crate) fn transfer(&self) -> Option<Transfer> {
        self.state().download.clone()
    }

    pub(crate) fn busy(&self) -> bool {
        self.state().busy
    }

    /// The claim for one operation, unless one runs or a download that
    /// `blocks` it does.
    pub(crate) fn claim(self: &Arc<Self>, blocks: impl Fn(&str) -> bool) -> Option<Busy> {
        let mut state = self.state();
        let downloading = state.download.as_ref().is_some_and(|d| blocks(&d.model));
        if state.closing || state.busy || downloading {
            return None;
        }
        state.busy = true;
        Some(Busy(Arc::clone(self)))
    }

    /// Starts downloading the model `id` with `run`, or joins the download of
    /// it that runs. `None` when something else is in the way. The download
    /// goes on when whoever asked for it leaves.
    pub(crate) fn download<F, Fut>(
        self: &Arc<Self>,
        id: &str,
        engine_size: u64,
        run: F,
    ) -> Option<Transfer>
    where
        F: FnOnce(Transfer) -> Fut,
        Fut: Future<Output = Outcome> + Send + 'static,
    {
        let mut state = self.state();
        match &state.download {
            Some(running) if running.model == id => return Some(running.clone()),
            Some(_) => return None,
            None if state.busy || state.closing => return None,
            None => {}
        }
        let (tell, done) = watch::channel(None);
        let transfer = Transfer {
            model: id.to_owned(),
            progress: Arc::default(),
            engine: Arc::default(),
            engine_size,
            size: Arc::default(),
            cancel: CancellationToken::new(),
            done,
        };
        state.download = Some(transfer.clone());
        drop(state);
        let (this, cancel) = (Arc::clone(self), transfer.cancel.clone());
        let running = run(transfer.clone());
        tokio::spawn(async move {
            // Dropped in a panic too, which must not keep the slot.
            let release = Release(this);
            let outcome = tokio::select! {
                () = cancel.cancelled() => Outcome::Cancelled,
                outcome = running => outcome,
            };
            drop(release);
            let _ = tell.send(Some(outcome));
        });
        Some(transfer)
    }

    /// The server is ending.
    pub(crate) fn close(&self) {
        let mut state = self.state();
        state.closing = true;
        if let Some(download) = &state.download {
            download.cancel.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_download_that_panics_leaves_the_slot_free() -> anyhow::Result<()> {
        let slot = Arc::new(Slot::default());
        let broken = slot.download("one", 0, |_| async { panic!("made up") });
        let broken = broken.ok_or_else(|| anyhow::anyhow!("not started"))?;
        assert!(matches!(broken.outcome().await, Outcome::Failed(None, _)));
        assert!(slot.transfer().is_none());
        assert!(slot.claim(|_| true).is_some());
        Ok(())
    }
}
