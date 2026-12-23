//! Calls of the store that may wait, for the user to answer the system or for another app that
//! holds the lock: made on a thread of their own, one at a time and in the order they were asked
//! for, so that the window goes on drawing. A store that asks nobody is called at once while the
//! lock is free.

use std::sync::mpsc::{self, Receiver, Sender};

use rune::{Tx, Waker};
use talia_native_client::Store;

use super::App;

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
