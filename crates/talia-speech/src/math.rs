//! The words of formulas (`MathSpeech.ts`), for clients that cannot say them
//! themselves: upstream's own code over KaTeX and Speech Rule Engine, under
//! the machine's Node.js (`host/build.mjs`). Upstream ships those packages
//! with its server; here they are fetched with the first formula. Where
//! anything fails, a formula has no words and is read as its TeX, as upstream
//! does when its engine fails.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use serde_json::{Value, json};
use talia_prims::{Clock, clock};
use tokio_util::sync::CancellationToken;

use crate::engine::child::{self, Child, ChildError};
use crate::engine::install::{Engine, Installer};
use crate::fetch::{Fetcher, Progress};

const SCRIPT: &str = "upstream-math.mjs";
/// How long a request waits for the packages, and then for the words.
const INSTALL_WAIT: Duration = Duration::from_secs(60);
const WAIT: Duration = Duration::from_secs(60);
/// How long after a failed or late download it is not tried again.
const AGAIN_MILLIS: i64 = 10 * 60_000;

/// What the words are made with.
pub(crate) struct Place {
    pub node: OsString,
    /// Where the host's files are written.
    pub host: PathBuf,
    pub packages: Engine,
    /// Whether this server fetches them when they are missing.
    pub fetches: bool,
    pub fetcher: Arc<Fetcher>,
    pub clock: Arc<dyn Clock>,
}

/// One engine serves every request and its language is switched per request,
/// so they take turns.
#[derive(Default)]
pub(crate) struct Formulas {
    held: tokio::sync::Mutex<Option<Child>>,
    installer: Installer,
    retry_at: AtomicI64,
    closing: CancellationToken,
}

impl Formulas {
    /// Words for each of `formulas` in order, or nothing when none can be made.
    pub(crate) async fn speak(
        &self,
        place: &Place,
        formulas: &Value,
        language: &str,
    ) -> Option<Value> {
        tokio::select! {
            biased;
            () = self.closing.cancelled() => None,
            words = self.words(place, formulas, language) => words,
        }
    }

    async fn words(&self, place: &Place, formulas: &Value, language: &str) -> Option<Value> {
        let mut held = self.held.lock().await;
        if !place.packages.installed() {
            let now = place.clock.now_millis();
            if !place.fetches || now < self.retry_at.load(Ordering::Relaxed) {
                return None;
            }
            *held = None;
            let progress = Progress::default();
            let installed = self
                .installer
                .install(&place.packages, &place.fetcher, &progress);
            let installed = clock::timeout(place.clock.as_ref(), INSTALL_WAIT, installed).await;
            if !matches!(installed, Some(Ok(()))) {
                tracing::warn!(?installed, "formula speech could not be installed");
                let again = place.clock.now_millis() + AGAIN_MILLIS;
                self.retry_at.store(again, Ordering::Relaxed);
                return None;
            }
        }
        let spoken = async {
            if !held.as_mut().is_some_and(Child::alive) {
                let stopped = |error: std::io::Error| ChildError::Stopped(error.to_string());
                child::put_host(&place.host).map_err(stopped)?;
                let started = Child::start(&place.node, &place.host, SCRIPT, &[]);
                *held = Some(started.map_err(stopped)?);
            }
            let message = json!({
                "kind": "math",
                "packages": place.packages.root().join("package.json"),
                "formulas": formulas,
                "language": language,
            });
            match held.as_mut() {
                Some(child) => child.request(message, None).await,
                None => Err(ChildError::Stopped("no process".to_owned())),
            }
        };
        let spoken = clock::timeout(place.clock.as_ref(), WAIT, spoken).await;
        if let Some(Ok(mut reply)) = spoken {
            return reply.get_mut("words").map(Value::take);
        }
        tracing::warn!(?spoken, "formula speech failed; formulas are read as TeX");
        // An engine that said why it could not is asked again, as upstream's
        // is; one that stopped or hangs is started anew.
        if !matches!(spoken, Some(Err(ChildError::Said(_)))) {
            *held = None;
        }
        None
    }

    /// The server is ending: nobody waits for words any more.
    pub(crate) async fn close(&self) {
        self.closing.cancel();
        *self.held.lock().await = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_servers_end_does_not_wait_for_words() {
        let formulas = Arc::new(Formulas::default());
        let state = tempfile::tempdir().unwrap();
        let env = talia_kernel::testing::env();
        let need = talia_app::Need::ready(Arc::new(talia_kernel::testing::env()));
        let place = Place {
            node: OsString::from("node"),
            host: state.path().join("host"),
            packages: Engine::new(state.path(), "math".to_owned(), Vec::new(), env.uuids),
            fetches: true,
            fetcher: Arc::new(Fetcher::new(None, need)),
            clock: env.clock,
        };
        // One request is at work, and another waits for its turn.
        let working = formulas.held.lock().await;
        let formula = json!([]);
        let waits = formulas.speak(&place, &formula, "en");
        tokio::pin!(waits);
        tokio::select! {
            biased;
            _ = &mut waits => panic!("words before its turn"),
            () = tokio::task::yield_now() => {}
        }
        let close = formulas.close();
        tokio::pin!(close);
        tokio::select! {
            biased;
            () = &mut close => panic!("closed while a process is held"),
            () = tokio::task::yield_now() => {}
        }
        assert_eq!(waits.await, None);
        drop(working);
        close.await;
    }
}
