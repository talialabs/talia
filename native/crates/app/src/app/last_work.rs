//! What a quit has to wait for: the server of the app ends, a renewed sign-in is written, the ways
//! over SSH close. The window is gone meanwhile, and none of it is on the window's thread.

use std::thread::{Builder, JoinHandle};
use std::time::Duration;

use rune::{QuitCleanup, Tx};

use super::App;

/// How long the app stays for it. Longer than a server is given before it is killed.
pub const PATIENCE: Duration = Duration::from_secs(7);

type Job = Box<dyn FnOnce() + Send>;

/// Jobs that do not need each other. What is left when this is dropped is done then.
#[derive(Default)]
pub(super) struct LastWork {
    jobs: Vec<Job>,
    under_way: Option<JoinHandle<()>>,
}

impl LastWork {
    pub(super) fn add(&mut self, job: impl FnOnce() + Send + 'static) {
        self.jobs.push(Box::new(job));
    }

    /// Whether the app only waits for its end.
    pub(super) fn begun(&self) -> bool {
        self.under_way.is_some()
    }

    /// Does all of it, side by side, and then `after`.
    fn begin(&mut self, after: impl FnOnce() + Send + 'static) {
        let jobs = std::mem::take(&mut self.jobs);
        // Where no thread can be made the jobs are dropped here, and the server ends with its own.
        let thread = Builder::new().name("last-work".to_owned()).spawn(move || {
            std::thread::scope(|scope| {
                for job in jobs {
                    let _ = Builder::new().spawn_scoped(scope, job);
                }
            });
            after();
        });
        self.under_way = thread.ok();
    }

    /// Does all of it, and waits.
    pub(super) fn finish(&mut self) {
        if !self.jobs.is_empty() {
            self.begin(|| {});
        }
        if let Some(thread) = self.under_way.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for LastWork {
    fn drop(&mut self) {
        self.finish();
    }
}

/// After [`super::quit`], once the windows are hidden. Not at the end of the computer's session,
/// which gives no time for it: `quit` has done it all by then.
pub fn clean_up(app: &mut App, cleanup: QuitCleanup, _: &mut Tx) {
    app.last_work.begin(move || cleanup.finish());
}
