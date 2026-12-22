//! Extraction on demand (`DocumentText.ts`): one text file per document, two
//! parses at a time, each off the async threads and stopped after 15 seconds.

use std::collections::HashMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use talia_prims::{Clock, timeout};
use tokio::sync::Semaphore;

use crate::{Cancel, Error, Format, MAX_INPUT, extract, extracted_text_path};

/// A part's tree is held to 200,000 elements and a million attributes and runs
/// of text, and a part is parsed with few others held, so a document takes
/// some hundreds of megabytes at worst: two at a time, however many extractors
/// there are.
static SLOTS: Semaphore = Semaphore::const_new(2);
const TIME_LIMIT: Duration = Duration::from_secs(15);
/// A failure of the machine is tried again after this.
const RETRY_AFTER: Duration = Duration::from_secs(1);
const REMEMBERED_FAILURES: usize = 1024;
/// Makes the unfinished files distinct, among all the extractors there are.
static ATTEMPTS: AtomicU64 = AtomicU64::new(0);

#[derive(Default)]
struct State {
    /// Until when a path is not read again; `None` is for good.
    failed: indexmap::IndexMap<PathBuf, Option<Duration>>,
    /// One parse of a path at a time; the others wait for it.
    running: HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>,
}

/// Why no text was written.
enum Failure {
    /// The document: never read again.
    Refused,
    /// The machine or the time limit: tried again later.
    Passing,
}

pub struct DocumentText {
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
}

/// A caller's hold on the one parse of a path. The last one out takes the
/// path's entry with it, however it leaves.
struct Running<'a> {
    service: &'a DocumentText,
    path: &'a Path,
    one: Arc<tokio::sync::Mutex<()>>,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        let mut state = self.service.state();
        // Given up while the map is held, so the count is true.
        drop(std::mem::take(&mut self.one));
        if state
            .running
            .get(self.path)
            .is_some_and(|one| Arc::strong_count(one) == 1)
        {
            state.running.remove(self.path);
        }
    }
}

/// Stops the parse when its caller goes away.
struct StopOnDrop(Cancel);

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

fn parse(path: &Path, format: Format, pending: &Path, cancel: &Cancel) -> Result<(), Failure> {
    let file = std::fs::File::open(path).map_err(|_| Failure::Passing)?;
    let mut data = Vec::new();
    // The size may have changed since it was looked at.
    file.take(MAX_INPUT + 1)
        .read_to_end(&mut data)
        .map_err(|_| Failure::Passing)?;
    let text = extract(&data, format, cancel).map_err(|error| match error {
        Error::Cancelled => Failure::Passing,
        Error::NoText | Error::Invalid(_) => Failure::Refused,
    })?;
    std::fs::write(pending, text).map_err(|_| Failure::Passing)
}

impl DocumentText {
    #[must_use]
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The text of the document at `path`, extracted if it was not yet.
    /// `None` when the file is no document or none could be had.
    pub async fn ensure(&self, path: &Path) -> Option<PathBuf> {
        let format = Format::of(path.extension()?.to_str()?)?;
        let sidecar = extracted_text_path(path);
        if exists(&sidecar).await {
            return Some(sidecar);
        }
        if !format.supported() {
            return None;
        }
        let running = Running {
            service: self,
            path,
            one: Arc::clone(self.state().running.entry(path.to_owned()).or_default()),
        };
        let _one = running.one.lock().await;
        self.make(path, format, &sidecar).await
    }

    async fn make(&self, path: &Path, format: Format, sidecar: &Path) -> Option<PathBuf> {
        // A message is not held up for good by documents that do not end.
        let slot = timeout(self.clock.as_ref(), TIME_LIMIT, SLOTS.acquire()).await;
        let permit = slot?.ok()?;
        if exists(sidecar).await {
            return Some(sidecar.to_owned());
        }
        match self.state().failed.get(path) {
            Some(None) => return None,
            Some(Some(until)) if *until > self.clock.monotonic() => return None,
            _ => {}
        }
        let size = tokio::fs::metadata(path).await.ok()?.len();
        if size > MAX_INPUT {
            return None;
        }
        let pending = {
            let mut name = sidecar.as_os_str().to_owned();
            let attempt = ATTEMPTS.fetch_add(1, Ordering::Relaxed);
            name.push(format!(".{attempt}.part"));
            PathBuf::from(name)
        };
        let cancel = Cancel::default();
        let _stop = StopOnDrop(cancel.clone());
        let task = {
            let (path, pending, cancel) = (path.to_owned(), pending.clone(), cancel.clone());
            tokio::task::spawn_blocking(move || {
                // Held until the parse has really ended, so the bound holds.
                let _permit = permit;
                let result = parse(&path, format, &pending, &cancel);
                // A caller that gave up does not come back for the file.
                if cancel.check().is_err() {
                    let _ = std::fs::remove_file(&pending);
                }
                result
            })
        };
        let result = match timeout(self.clock.as_ref(), TIME_LIMIT, task).await {
            Some(Ok(result)) => result,
            // A panic in the parser is the document's doing.
            Some(Err(_)) => Err(Failure::Refused),
            None => {
                cancel.cancel();
                Err(Failure::Passing)
            }
        };
        let result = match result {
            Ok(()) => tokio::fs::rename(&pending, sidecar)
                .await
                .map_err(|_| Failure::Passing),
            Err(failure) => Err(failure),
        };
        match result {
            Ok(()) => Some(sidecar.to_owned()),
            Err(failure) => {
                let _ = tokio::fs::remove_file(&pending).await;
                self.remember(path, &failure);
                None
            }
        }
    }

    fn remember(&self, path: &Path, failure: &Failure) {
        let until = match failure {
            Failure::Refused => None,
            Failure::Passing => Some(self.clock.monotonic() + RETRY_AFTER),
        };
        tracing::warn!(
            extension = %path.extension().unwrap_or_default().to_string_lossy(),
            "Document text extraction failed."
        );
        let mut state = self.state();
        if state.failed.len() >= REMEMBERED_FAILURES {
            state.failed.shift_remove_index(0);
        }
        state.failed.insert(path.to_owned(), until);
    }
}

async fn exists(path: &Path) -> bool {
    tokio::fs::try_exists(path).await.unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use talia_prims::ManualClock;

    use super::*;

    #[tokio::test]
    async fn a_caller_that_goes_away_leaves_nothing_behind() {
        let service = DocumentText::new(Arc::new(ManualClock::default()));
        let path = Path::new("/nonexistent/talia-documents/a.docx");
        // Another caller has the path, so this one waits.
        let held = Arc::new(tokio::sync::Mutex::new(()));
        service
            .state()
            .running
            .insert(path.to_owned(), Arc::clone(&held));
        let other = Arc::clone(&held).lock_owned().await;
        {
            let mut gone = std::pin::pin!(service.ensure(path));
            // The map, this test's two and the waiting caller's.
            while Arc::strong_count(&held) < 4 {
                tokio::select! {
                    biased;
                    _ = &mut gone => panic!("it did not wait for the other caller"),
                    () = tokio::task::yield_now() => {}
                }
            }
            drop(other);
            drop(held);
        }
        assert_eq!(service.state().running.len(), 0);
    }
}
