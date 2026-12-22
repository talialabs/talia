//! `server.getDatabaseStorage` and `server.reclaimDatabaseSpace` (upstream
//! `persistence/DatabaseStorage.ts`). A database talia made gives freed pages
//! back on its own. One from before automatic shrinking, which `talia import`
//! can bring, is rewritten once when asked: upstream restarts to do it, talia
//! does it while running, and writes wait (`talia-store`'s `reclaim.rs`).

use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Need, RpcError, RpcRequest, RpcSink, ServerOptions, Streaming};
use talia_store::{RewriteError, StateDir, Store};
use tokio::sync::watch;

pub(crate) fn compact_command(state: &StateDir) -> String {
    let database = state.database().to_string_lossy().replace('\'', r"'\''");
    format!("sqlite3 '{database}' 'PRAGMA auto_vacuum = INCREMENTAL; VACUUM'")
}

#[derive(Clone)]
pub(crate) struct DatabaseStorage {
    store: Need<Store>,
    options: Need<ServerOptions>,
    /// Told when the status may have changed.
    changed: Arc<watch::Sender<()>>,
    rewriting: Arc<AtomicBool>,
}

/// Why the last rewrite failed, for the status until the next one.
fn failure_path(state: &StateDir) -> PathBuf {
    state.path().join("reclaim-failed")
}

fn refuse(reason: &str) -> RpcError {
    RpcError::Fail(json!({"_tag": "DatabaseReclaimError", "reason": reason}))
}

fn gibibytes(count: u64) -> String {
    format!("{:.1} GiB", count as f64 / 1_073_741_824.0)
}

impl DatabaseStorage {
    pub(crate) fn new(store: Need<Store>, options: Need<ServerOptions>) -> Self {
        DatabaseStorage {
            store,
            options,
            changed: Arc::new(watch::Sender::new(())),
            rewriting: Arc::new(AtomicBool::new(false)),
        }
    }

    fn state(&self) -> StateDir {
        StateDir::new(&self.options.get().state_dir)
    }

    async fn status(&self) -> Result<Value, talia_store::Error> {
        let size = self.store.get().size().await?;
        let state = self.state();
        let mut status = json!({
            "databaseBytes": size.database_bytes,
            "reclaimableBytes": size.free_bytes,
            "incrementalVacuumEnabled": size.auto_vacuum == 2,
            "compactCommand": compact_command(&state),
            "canReclaim": size.needs_rewrite(),
        });
        // A database that shrinks by now has nothing left to say about it.
        if size.needs_rewrite()
            && let Ok(failure) = std::fs::read_to_string(failure_path(&state))
        {
            status["reclaimFailure"] = json!(failure);
        }
        Ok(status)
    }

    /// Checks that the rewrite can be done, answers, and does it afterwards.
    pub(crate) async fn reclaim(&self) -> Result<Value, RpcError> {
        let store = self.store.get().clone();
        let checked = store.check_rewrite().await;
        if matches!(checked, Err(RewriteError::ShrinksByItself)) {
            // Left by an attempt before the database was repaired.
            drop(std::fs::remove_file(failure_path(&self.state())));
        }
        checked.map_err(|error| match error {
            RewriteError::NoRoom { needed, free, .. } => refuse(&format!(
                "Reclaiming needs {} of free disk space on this machine. {} is free.",
                gibibytes(needed),
                gibibytes(free)
            )),
            RewriteError::Store(error) => {
                tracing::warn!(%error, "could not prepare the database rewrite");
                refuse("Could not prepare the repair. Try again.")
            }
            error => refuse(&error.to_string()),
        })?;
        // A second request while one runs has nothing to add.
        if self.rewriting.swap(true, Ordering::SeqCst) {
            return Ok(Value::Null);
        }
        let failure = failure_path(&self.state());
        if let Err(error) = std::fs::remove_file(&failure)
            && error.kind() != ErrorKind::NotFound
        {
            self.rewriting.store(false, Ordering::SeqCst);
            tracing::warn!(%error, "could not remove the last rewrite's failure");
            return Err(refuse("Could not prepare the repair. Try again."));
        }
        self.changed.send_replace(());
        let this = self.clone();
        tokio::spawn(async move {
            tracing::info!("reclaiming database space; writes wait until it is done");
            match store.rewrite().await {
                Ok(()) => tracing::info!("reclaimed database space"),
                Err(error) => this.report(&failure, &error),
            }
            this.rewriting.store(false, Ordering::SeqCst);
            this.changed.send_replace(());
        });
        Ok(Value::Null)
    }

    fn report(&self, failure: &std::path::Path, error: &RewriteError) {
        tracing::warn!(%error, "database space reclamation failed");
        let reason = match error {
            RewriteError::NoRoom { .. }
            | RewriteError::SpaceUnknown(_)
            | RewriteError::AgentsWorking => error.to_string(),
            RewriteError::ShrinksByItself => {
                "The database changed. Check storage and try again.".to_owned()
            }
            RewriteError::Store(_) => "Database compaction failed. Check that no other process \
                 has the database open and enough disk space is available."
                .to_owned(),
        };
        if let Err(error) = std::fs::write(failure, reason) {
            tracing::warn!(%error, "could not record the failed rewrite");
        }
    }
}

#[async_trait]
impl Streaming for DatabaseStorage {
    /// The status, then the status again after each change.
    async fn run(&self, request: RpcRequest, sink: &mut dyn RpcSink) -> Result<(), RpcError> {
        // Before the first read, so that no change is missed.
        let mut changes = self.changed.subscribe();
        let mut last = None;
        loop {
            let status = self.status().await;
            let status = status.map_err(|error| RpcError::Die(error.to_string()))?;
            if last.as_ref() != Some(&status) {
                sink.send(vec![status.clone()]).await?;
                last = Some(status);
            }
            tokio::select! {
                () = request.cancelled.cancelled() => return Err(RpcError::Interrupted),
                changed = changes.changed() => {
                    changed.map_err(|_| RpcError::Interrupted)?;
                }
            }
        }
    }
}
