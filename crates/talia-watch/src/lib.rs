//! The system's file watcher on a thread of its own.
//!
//! To watch a folder, to leave it and to drop a watcher are calls that wait for
//! the system: on a Mac each ends a thread and starts another, and a folder on
//! a network disk that is gone can hold any of them for good. On a thread of
//! the async runtime one such call takes that thread away, and with a lock held
//! soon all of them. So the watcher lives on a [`WatchThread`]: who wants
//! something of it waits without a thread and not for ever, and who is done
//! with it does not wait at all.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use notify::RecommendedWatcher;
use talia_prims::clock::{Clock, timeout};
use tokio::sync::oneshot;

/// How long the thread may take for one job. A watcher answers within milliseconds.
pub const LIMIT: Duration = Duration::from_secs(5);

/// Gives back what hands the answer over.
type Job<S> = Box<dyn FnOnce(&mut S) -> Option<Hand> + Send>;
type Hand = Box<dyn FnOnce()>;

/// The jobs are numbered in the order they are done.
struct Queue<S> {
    jobs: Option<mpsc::Sender<Job<S>>>,
    sent: u64,
}

/// By the numbers of the jobs, so that a job that ends just as it is given up
/// does not count as one that hangs.
#[derive(Default)]
struct Progress {
    done: AtomicU64,
    /// The last job that was given up.
    overdue: AtomicU64,
}

impl Progress {
    fn done(&self) -> u64 {
        self.done.load(Ordering::SeqCst)
    }

    fn hangs(&self) -> bool {
        self.done() < self.overdue.load(Ordering::SeqCst)
    }

    /// Whether this is news.
    fn give_up(&self, job: u64) -> bool {
        let hung = self.hangs();
        self.overdue.fetch_max(job, Ordering::SeqCst);
        !hung && self.hangs()
    }

    fn finished(&self) {
        let hung = self.hangs();
        self.done.fetch_add(1, Ordering::SeqCst);
        if hung && !self.hangs() {
            tracing::info!("the file watcher answers again");
        }
    }
}

/// `S`, which holds the watcher, on a thread that does one job after another.
/// The thread starts with the first job. It ends some time after this is
/// dropped, and `S` is dropped on it; nobody waits for that, the end of the
/// program neither.
pub struct WatchThread<S> {
    clock: Arc<dyn Clock>,
    queue: Mutex<Queue<S>>,
    progress: Arc<Progress>,
}

impl<S: Default + 'static> WatchThread<S> {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self {
            clock,
            queue: Mutex::new(Queue {
                jobs: None,
                sent: 0,
            }),
            progress: Arc::default(),
        }
    }

    /// Has `job` done and waits for what it gives, until the thread has ended no
    /// job for [`LIMIT`]: behind many others it only takes longer. While an
    /// earlier job hangs the answer is an error at once.
    ///
    /// Of a caller that has gone away the job is not begun, or what it gave is
    /// dropped: a job that leaves something behind returns what takes it back
    /// when dropped.
    pub async fn ask<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut S) -> notify::Result<T> + Send + 'static,
    ) -> notify::Result<T> {
        if self.progress.hangs() {
            return Err(silent());
        }
        let (answer, mut answered) = oneshot::channel();
        let number = self.send(Box::new(move |state| {
            if answer.is_closed() {
                return None;
            }
            let gave = job(state);
            Some(Box::new(move || drop(answer.send(gave))) as Hand)
        }))?;
        let mut done = self.progress.done();
        loop {
            if let Some(answered) = timeout(&*self.clock, LIMIT, &mut answered).await {
                // Without an answer the job panicked.
                return answered.unwrap_or_else(|_| Err(silent()));
            }
            let before = std::mem::replace(&mut done, self.progress.done());
            if done == before {
                break;
            }
        }
        if self.progress.give_up(number) {
            tracing::warn!(
                "the file watcher does not answer: until it does, changes on disk are not noticed at once"
            );
        }
        Err(silent())
    }

    /// Has `job` done some time, after those that were sent before.
    pub fn tell(&self, job: impl FnOnce(&mut S) + Send + 'static) {
        let job = |state: &mut S| {
            job(state);
            None
        };
        if let Err(error) = self.send(Box::new(job)) {
            tracing::warn!(%error, "the file watcher is gone");
        }
    }

    fn send(&self, job: Job<S>) -> notify::Result<u64> {
        // Never held during a job.
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        let jobs = match &mut queue.jobs {
            Some(jobs) => jobs,
            none => none.insert(start(Arc::clone(&self.progress))?),
        };
        jobs.send(job).map_err(|_| silent())?;
        queue.sent += 1;
        Ok(queue.sent)
    }
}

/// One watcher, for those who only make it and let go of it.
impl WatchThread<Option<RecommendedWatcher>> {
    /// Has what `make` gives in the place of the watcher there was. After an
    /// error because no answer came, the watcher is still put there if it is
    /// made in the end.
    pub async fn put(
        &self,
        make: impl FnOnce() -> notify::Result<RecommendedWatcher> + Send + 'static,
    ) -> notify::Result<()> {
        self.ask(move |watcher| {
            // First, as a user has only so many.
            *watcher = None;
            *watcher = Some(make()?);
            Ok(())
        })
        .await
    }

    /// Lets go of the watcher.
    pub fn clear(&self) {
        self.tell(|watcher| *watcher = None);
    }
}

fn silent() -> notify::Error {
    notify::Error::generic("the file watcher does not answer")
}

fn start<S: Default + 'static>(progress: Arc<Progress>) -> std::io::Result<mpsc::Sender<Job<S>>> {
    let (sender, jobs) = mpsc::channel::<Job<S>>();
    // Not one of the runtime's threads for blocking work: the runtime waits for those when it ends.
    std::thread::Builder::new()
        .name("file watcher".into())
        .spawn(move || {
            let mut state = S::default();
            for job in jobs {
                let hand = catch_unwind(AssertUnwindSafe(|| job(&mut state)));
                // Before the answer: who has it and asks on would else take this job for one that
                // was done while it waited for the next, and wait twice as long.
                progress.finished();
                // An answer that nobody waits for any more is dropped there, which can panic too.
                let handed = hand.and_then(|hand| {
                    catch_unwind(AssertUnwindSafe(|| {
                        hand.into_iter().for_each(|hand| hand())
                    }))
                });
                if handed.is_err() {
                    tracing::error!("the file watcher panicked");
                }
            }
        })?;
    Ok(sender)
}

#[cfg(test)]
mod tests {
    use talia_prims::{ManualClock, SystemClock};
    use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

    use super::*;

    /// A thread whose jobs note what was done, and the clock it waits by.
    struct World {
        clock: ManualClock,
        thread: WatchThread<Vec<u32>>,
    }

    /// Tells when it is dropped.
    struct Kept(UnboundedSender<()>);

    impl Drop for Kept {
        fn drop(&mut self) {
            let _ = self.0.send(());
        }
    }

    fn world() -> World {
        let clock = ManualClock::default();
        World {
            thread: WatchThread::new(Arc::new(clock.clone())),
            clock,
        }
    }

    impl World {
        /// Sends a job that hangs until the sender is dropped, and waits until
        /// it is at work.
        async fn hang(&self) -> mpsc::Sender<()> {
            let (go_on, wait) = mpsc::channel::<()>();
            let (begun, mut beginning) = unbounded_channel();
            self.thread.tell(move |_| {
                let _ = begun.send(());
                let _ = wait.recv();
            });
            beginning.recv().await.unwrap();
            go_on
        }

        /// Asks while the time runs out.
        async fn asks_in_vain(&self) {
            let ask = self.thread.ask(|done| {
                done.push(1);
                Ok(())
            });
            let (answer, ()) = tokio::join!(ask, self.clock.advance(LIMIT));
            assert!(answer.is_err());
        }
    }

    async fn heard(told: &mut UnboundedReceiver<()>) {
        let told = tokio::time::timeout(Duration::from_secs(20), told.recv()).await;
        told.expect("in time").expect("told");
    }

    #[tokio::test]
    async fn jobs_are_done_in_order() {
        let thread = WatchThread::<Vec<u32>>::new(Arc::new(SystemClock::new()));
        thread.tell(|done| done.push(1));
        thread.tell(|done| done.push(2));
        let done = thread.ask(|done| Ok(done.clone())).await.unwrap();
        assert_eq!(done, [1, 2]);
    }

    #[tokio::test]
    async fn a_job_counts_as_done_before_its_answer_is_there() {
        let world = world();
        for number in 1..=500 {
            world.thread.ask(|_| Ok(())).await.unwrap();
            assert_eq!(world.thread.progress.done(), number);
        }
    }

    #[tokio::test]
    async fn an_answer_that_panics_when_it_is_dropped_ends_no_thread() {
        struct Spoilt;
        impl Drop for Spoilt {
            fn drop(&mut self) {
                panic!("dropped");
            }
        }
        let world = world();
        let (go_on, wait) = mpsc::channel::<()>();
        let (begun, mut beginning) = unbounded_channel();
        let ask = world.thread.ask(move |_| {
            let _ = begun.send(());
            let _ = wait.recv();
            Ok(Spoilt)
        });
        let time = async {
            beginning.recv().await.unwrap();
            world.clock.advance(LIMIT).await;
        };
        let (answer, ()) = tokio::join!(ask, time);
        assert!(answer.is_err());
        drop(go_on);
        let (ended, mut end) = unbounded_channel();
        world.thread.tell(move |_| drop(Kept(ended)));
        heard(&mut end).await;
    }

    #[tokio::test]
    async fn a_job_that_hangs_is_given_up_and_the_next_are_refused_until_it_ends() {
        let world = world();
        let go_on = world.hang().await;
        world.asks_in_vain().await;
        // No time passes.
        assert!(world.thread.ask(|_| Ok(())).await.is_err());
        let (ended, mut end) = unbounded_channel();
        world.thread.tell(move |_| drop(Kept(ended)));
        drop(go_on);
        heard(&mut end).await;
        // What was given up was not done later.
        let done = world.thread.ask(|done| Ok(done.clone())).await.unwrap();
        assert!(done.is_empty());
    }

    /// Each job is quick enough, all together are not.
    #[tokio::test]
    async fn a_thread_that_is_slow_but_goes_on_loses_no_job() {
        let world = world();
        let slow = world.hang().await;
        let others = async {
            let ask = || world.thread.ask(|_| Ok(()));
            tokio::join!(ask(), ask(), ask())
        };
        // At work behind the first, before the others.
        let (go_on, wait) = mpsc::channel::<()>();
        let (begun, mut beginning) = unbounded_channel();
        world.thread.tell(move |_| {
            let _ = begun.send(());
            let _ = wait.recv();
        });
        let time = async {
            world.clock.advance(LIMIT * 3 / 4).await;
            drop(slow);
            beginning.recv().await.unwrap();
            world.clock.advance(LIMIT * 3 / 4).await;
            drop(go_on);
        };
        let ((one, two, three), ()) = tokio::join!(others, time);
        assert!(one.is_ok() && two.is_ok() && three.is_ok());
    }

    #[tokio::test]
    async fn what_a_job_gives_to_nobody_is_dropped() {
        let world = world();
        let (go_on, wait) = mpsc::channel::<()>();
        let (dropped, mut drops) = unbounded_channel();
        let (begun, mut beginning) = unbounded_channel();
        let ask = world.thread.ask(move |_| {
            let _ = begun.send(());
            let _ = wait.recv();
            Ok(Kept(dropped))
        });
        // Not before the job is at work: one that is given up earlier is never begun and gives nothing.
        let time = async {
            beginning.recv().await.unwrap();
            world.clock.advance(LIMIT).await;
        };
        let (answer, ()) = tokio::join!(ask, time);
        assert!(answer.is_err());
        drop(go_on);
        heard(&mut drops).await;
    }

    #[tokio::test]
    async fn a_job_that_panics_is_an_error_and_the_next_is_done() {
        let world = world();
        let panics = world
            .thread
            .ask(|_| -> notify::Result<()> { panic!("asked to") });
        assert!(panics.await.is_err());
        assert!(world.thread.ask(|_| Ok(())).await.is_ok());
    }

    #[tokio::test]
    async fn dropping_it_does_not_wait_for_a_job_that_hangs() {
        let world = world();
        let _go_on = world.hang().await;
        drop(world);
    }
}
