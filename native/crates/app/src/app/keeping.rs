//! Calls of the store that may wait, for the user to answer the system or for another app that
//! holds the lock: made on a thread of their own, one at a time and in the order they were asked
//! for, so that the window goes on drawing. A store that asks nobody is called at once while the
//! lock is free.

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use rune::{Tx, Waker};
use talia_native_client::Store;

use super::App;

/// How long the app that closes waits for these calls: the system may be asking, and nobody answers.
const LAST_CALLS: Duration = Duration::from_secs(2);

/// What is done with an answer, on the window's thread.
type Done = Box<dyn FnOnce(&mut App, Option<&mut Tx>) + Send>;
type Job = Box<dyn FnOnce(&Store) -> Done + Send>;

pub(super) struct Keeper {
    jobs: Sender<Job>,
    done: Receiver<Done>,
    /// The calls that are not answered yet: what comes later goes behind them.
    waiting: usize,
}

impl Keeper {
    fn start(store: Store, waker: Option<Waker>) -> Self {
        let (jobs, asked) = mpsc::channel::<Job>();
        let (answer, done) = mpsc::channel();
        std::thread::spawn(move || {
            for job in asked {
                if answer.send(job(&store)).is_err() {
                    return;
                }
                if let Some(waker) = &waker {
                    waker();
                }
            }
        });
        Self {
            jobs,
            done,
            waiting: 0,
        }
    }

    /// Disconnected once every call that was asked for until now is through.
    fn all_done(&mut self) -> Receiver<()> {
        let (over, told) = mpsc::channel::<()>();
        self.waiting += 1;
        let _ = self.jobs.send(Box::new(move |_: &Store| {
            drop(over);
            let nothing: Done = Box::new(|_, _| ());
            nothing
        }));
        told
    }
}

impl App {
    /// Does `work` with the store and then `then` with what came of it.
    pub(super) fn keep<T: Send + 'static>(
        &mut self,
        tx: Option<&mut Tx>,
        work: impl FnOnce(&Store) -> T + Send + 'static,
        then: impl FnOnce(&mut App, T, Option<&mut Tx>) + Send + 'static,
    ) {
        let idle = { self.keeper.as_ref() }.is_none_or(|keeper| keeper.waiting == 0);
        if !self.store.asks()
            && idle
            && let Some(store) = self.store.try_hold()
        {
            let result = work(&store);
            drop(store);
            then(self, result, tx);
            return;
        }
        let keeper = self
            .keeper
            .get_or_insert_with(|| Keeper::start(self.store.clone(), self.waker.clone()));
        keeper.waiting += 1;
        // The thread ends only with the app.
        let _ = keeper.jobs.send(Box::new(move |store: &Store| {
            let result = work(store);
            Box::new(move |app: &mut App, tx: Option<&mut Tx>| then(app, result, tx))
        }));
    }

    /// The app closes: what was asked of the store is written, as a new pairing, whose code is used
    /// up, or a removal. The answers are not heard any more.
    pub(super) fn finish_keeping(&mut self) {
        self.save_again_at_last();
        if let Some(keeper) = self.keeper.as_mut().filter(|keeper| keeper.waiting > 0) {
            let _ = keeper.all_done().recv_timeout(LAST_CALLS);
        }
    }

    /// Takes the answers that have come. True when there was one.
    pub(super) fn hear_keeper(&mut self, tx: &mut Tx) -> bool {
        let mut heard = false;
        while let Some(done) = { self.keeper.as_mut() }.and_then(|keeper| {
            let done = keeper.done.try_recv().ok()?;
            keeper.waiting -= 1;
            Some(done)
        }) {
            done(self, Some(&mut *tx));
            heard = true;
        }
        heard
    }
}

#[cfg(test)]
impl App {
    /// Waits until all that was asked of the store is through, and does not hear it yet.
    pub(super) fn store_is_through(&mut self) {
        let keeper = self.keeper.as_mut().expect("something was asked");
        let all = keeper.all_done().recv_timeout(Duration::from_secs(60));
        assert_eq!(all, Err(mpsc::RecvTimeoutError::Disconnected));
    }

    /// Waits until all that was asked of the store is through, and hears it. A test that then reads
    /// the store needs this: a process that another test starts has a copy of the lock's file for a
    /// moment, and a call that finds the lock taken goes to the thread.
    pub(super) fn hear_all_kept(&mut self) {
        while let Some(keeper) = { self.keeper.as_mut() }.filter(|keeper| keeper.waiting > 0) {
            let done = keeper.done.recv_timeout(Duration::from_secs(60));
            keeper.waiting -= 1;
            done.expect("the store answers")(self, Some(&mut Tx::default()));
        }
    }
}

/// Another running app holds the lock.
#[cfg(test)]
pub(super) fn hold(store: &Store) -> Store {
    let mut tries = (0..1_000_000).map(|_| {
        std::thread::yield_now();
        store.try_hold()
    });
    tries.find_map(|held| held).expect("the lock")
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::mpsc::TryRecvError;

    use super::*;

    /// The Keychain asks, or another running app holds the lock.
    #[test]
    fn the_app_that_closes_hears_of_the_end_only_when_every_call_is_through() {
        let folder = tempfile::tempdir().expect("a folder");
        let mut keeper = Keeper::start(Store::new(folder.path().join("app")), None);
        let (answers, asks) = mpsc::channel::<()>();
        let is_kept = Arc::new(AtomicBool::new(false));
        let kept = Arc::clone(&is_kept);
        let call: Job = Box::new(move |_| {
            let _ = asks.recv();
            kept.store(true, Ordering::SeqCst);
            Box::new(|_, _| ())
        });
        keeper.jobs.send(call).expect("a thread");
        let over = keeper.all_done();
        assert_eq!(over.try_recv(), Err(TryRecvError::Empty));
        assert!(!is_kept.load(Ordering::SeqCst));
        drop(answers);
        assert!(over.recv().is_err());
        assert!(is_kept.load(Ordering::SeqCst));
    }

    #[test]
    fn a_sign_in_that_finds_the_lock_taken_is_kept_once_it_is_free() {
        let folder = tempfile::tempdir().expect("a folder");
        let store = Store::new(folder.path());
        let mut app = App::new(store.clone(), || 0);
        let held = hold(&store);
        app.save(talia_native_client::Session {
            origin: "http://127.0.0.1:1".to_owned(),
            environment_id: "one".to_owned(),
            label: "Studio".to_owned(),
            token: "made-up".into(),
        });
        assert!(store.open("one").is_none());
        drop(held);
        app.hear_all_kept();
        assert!(store.open("one").is_some_and(|opened| opened.is_ok()));
        assert!(!app.machines.unsaved());
    }
}
