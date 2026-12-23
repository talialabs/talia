//! Extraction on demand (`DocumentText.ts`): one text file per document, two
//! at a time, each read in a process of its own ([`crate::child`]) that is
//! killed after 15 seconds.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process_group};
use talia_prims::{Clock, timeout};
use tokio::io::AsyncReadExt as _;
use tokio::process::Command;
use tokio::sync::Semaphore;

use crate::{Format, MAX_INPUT, child, extracted_text_path};

/// Upstream's number of readers at once, however many extractors there are.
static SLOTS: Semaphore = Semaphore::const_new(2);
const TIME_LIMIT: Duration = Duration::from_secs(15);
/// The most a reader may write (upstream's `maxBuffer`).
const MAX_ANSWER: u64 = 4 * 1024 * 1024 + 1024;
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

/// The program that reads one document: it is started with `args` and then the
/// file's extension, and has the document on its standard input.
#[derive(Debug, Clone)]
pub struct Reader {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

impl Default for Reader {
    /// This program, which has to answer [`child::COMMAND`] with
    /// [`child::run`].
    fn default() -> Self {
        // On Linux the name of the running program itself, which holds when an
        // update has replaced its file.
        let program = if cfg!(target_os = "linux") {
            PathBuf::from("/proc/self/exe")
        } else {
            std::env::current_exe().unwrap_or_default()
        };
        Self {
            program,
            args: vec![child::COMMAND.into()],
        }
    }
}

pub struct DocumentText {
    clock: Arc<dyn Clock>,
    reader: Reader,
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

/// Kills the reader's process group, unless the reader ended by itself.
struct Group(Option<Pid>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(group) = self.0 {
            let _ = kill_process_group(group, Signal::KILL);
        }
    }
}

impl DocumentText {
    #[must_use]
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self::with_reader(clock, Reader::default())
    }

    /// With another program to read the documents.
    #[must_use]
    pub fn with_reader(clock: Arc<dyn Clock>, reader: Reader) -> Self {
        Self {
            clock,
            reader,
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
        let _permit = slot?.ok()?;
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
        let result = match self.text_of(path, format).await {
            Ok(text) => {
                let (pending, sidecar) = (pending, sidecar.to_owned());
                // To its end, whether or not the caller waits for it.
                tokio::task::spawn_blocking(move || {
                    std::fs::write(&pending, text)
                        .and_then(|()| std::fs::rename(&pending, sidecar))
                        .inspect_err(|_| drop(std::fs::remove_file(&pending)))
                })
                .await
                .ok()
                .and_then(Result::ok)
                .ok_or(Failure::Passing)
            }
            Err(failure) => Err(failure),
        };
        match result {
            Ok(()) => Some(sidecar.to_owned()),
            Err(failure) => {
                self.remember(path, &failure);
                None
            }
        }
    }

    /// What the reader makes of the document. Its standard error is dropped:
    /// nothing of a document goes into a log.
    async fn text_of(&self, path: &Path, format: Format) -> Result<Vec<u8>, Failure> {
        let file = tokio::fs::File::open(path)
            .await
            .map_err(|_| Failure::Passing)?;
        let mut command = Command::new(&self.reader.program);
        command
            .args(&self.reader.args)
            .arg(format.extension())
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::from(file.into_std().await))
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0)
            .kill_on_drop(true);
        let mut reader = command.spawn().map_err(|_| Failure::Passing)?;
        let id = reader.id().and_then(|id| i32::try_from(id).ok());
        let mut group = Group(id.and_then(Pid::from_raw));
        let stdout = reader.stdout.take().ok_or(Failure::Passing)?;
        let ended = async {
            let mut answer = Vec::new();
            let mut limited = stdout.take(MAX_ANSWER + 1);
            limited.read_to_end(&mut answer).await.ok()?;
            if answer.len() as u64 > MAX_ANSWER {
                return None;
            }
            Some((reader.wait().await.ok()?, answer))
        };
        let (status, answer) = timeout(self.clock.as_ref(), TIME_LIMIT, ended)
            .await
            .flatten()
            .ok_or(Failure::Passing)?;
        group.0 = None;
        match status.code() {
            Some(0) => Ok(answer),
            // Refused, or a panic of the parser: the document's doing.
            Some(code) if code == i32::from(child::REFUSED) || code == 101 => Err(Failure::Refused),
            // A signal: memory, processor time, a stack, or the machine.
            _ => Err(Failure::Passing),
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
