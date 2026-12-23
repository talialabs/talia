//! Downloading a dictation model (`SpeechService.ts`): the model, the model
//! that finds silence, and with the first one the engine.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use talia_prims::{Clock, clock};

use crate::engine::install::{Engine, Installer};
use crate::fetch::Fetcher;
use crate::slot::{Outcome, Transfer};
use crate::store::{ModelFile, Store};

/// How long the download of the model that finds silence may take.
const SILENCE_WAIT: Duration = Duration::from_secs(120);

/// Everything a download needs.
pub(crate) struct Job {
    pub store: Store,
    pub model: ModelFile,
    pub silence: ModelFile,
    /// `None` when the engine is here already, or is not this server's to get.
    pub engine: Option<Engine>,
    pub installer: Arc<Installer>,
    pub fetcher: Arc<Fetcher>,
    pub clock: Arc<dyn Clock>,
}

impl Job {
    /// The model and the engine come side by side; the failure of one ends the
    /// other and is told at once.
    pub(crate) async fn run(self, transfer: Transfer) -> Outcome {
        let model = async {
            let found = self
                .store
                .download(&self.model, &self.fetcher, &transfer.progress)
                .await;
            found.map_err(|error| Outcome::Failed(error.detail(), error.to_string()))?;
            let size = self.model.size;
            transfer.progress.downloaded.store(size, Ordering::Relaxed);
            Ok(())
        };
        // A model works without it, so its failure is not one.
        let silence = async {
            let ignored = Arc::default();
            let fetched = self.store.download(&self.silence, &self.fetcher, &ignored);
            let fetched = clock::timeout(self.clock.as_ref(), SILENCE_WAIT, fetched).await;
            if !matches!(fetched, Some(Ok(_))) {
                tracing::warn!("the model that finds silence could not be downloaded");
            }
            Ok(())
        };
        let engine = async {
            let Some(engine) = &self.engine else {
                return Ok(());
            };
            let installed = self
                .installer
                .install(engine, &self.fetcher, &transfer.engine);
            let installed = installed.await;
            installed.map_err(|error| Outcome::Failed(error.engine_detail(), error.to_string()))
        };
        match tokio::try_join!(model, silence, engine) {
            Ok(_) => Outcome::Installed,
            Err(failed) => failed,
        }
    }
}
