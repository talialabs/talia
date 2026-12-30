//! A whole list needs a few rows of each thread, and they lie all over the
//! database. Where that is not in memory, the one reader waits for the disk
//! thousands of times, one after another. So once a list takes long, others read
//! the same rows from its end towards it, for the system to have them in memory
//! when the list gets there. What they read is thrown away: the answer comes from
//! one reader and one state of the database, as ever.

use std::convert::Infallible;
use std::future::{Future, pending};
use std::pin::pin;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use tokio::sync::oneshot;

/// With the database in memory thousands of threads take a little longer than
/// this, and a small home never does.
const SLOW: Duration = Duration::from_millis(100);
/// How many threads are read at once. After each part another read has its turn.
const PART: usize = 32;

/// The outcome of `list`, which tells `order`, its threads in the order in which
/// it reads them. `read` reads some of them; when it fails nothing is read ahead
/// any more.
pub(crate) async fn read<T, R>(
    list: impl Future<Output = T>,
    order: oneshot::Receiver<Vec<String>>,
    read: impl Fn(Vec<String>) -> R,
) -> T
where
    R: Future<Output = bool>,
{
    let mut list = pin!(list);
    if let Ok(done) = tokio::time::timeout(SLOW, &mut list).await {
        return done;
    }
    let ahead = async {
        let left = Mutex::new(order.await.unwrap_or_default());
        let last = || {
            let mut left = left.lock().unwrap_or_else(PoisonError::into_inner);
            let from = left.len().saturating_sub(PART);
            left.split_off(from)
        };
        let one = || async {
            loop {
                let part = last();
                if part.is_empty() || !read(part).await {
                    break;
                }
            }
        };
        // Of the store's four readers one is with the list, and one is left for
        // everybody else.
        tokio::join!(one(), one());
        pending::<Infallible>().await
    };
    tokio::select! {
        biased;
        done = &mut list => done,
        never = ahead => match never {},
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use tokio::sync::Notify;

    use super::*;

    fn threads(count: usize) -> (Vec<String>, oneshot::Receiver<Vec<String>>) {
        let ids: Vec<String> = (0..count).map(|n| format!("t{n}")).collect();
        let (tell, order) = oneshot::channel();
        tell.send(ids.clone()).unwrap();
        (ids, order)
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_lists_threads_are_read_from_its_end() {
        let (ids, order) = threads(100);
        let seen = Mutex::new(Vec::new());
        let all = Notify::new();
        // It ends only once everything was read beside it.
        let done = read(all.notified(), order, |part| {
            let mut seen = seen.lock().unwrap();
            seen.push(part);
            if seen.iter().map(Vec::len).sum::<usize>() == ids.len() {
                all.notify_one();
            }
            std::future::ready(true)
        });
        done.await;
        let seen = seen.into_inner().unwrap();
        assert_eq!(seen[0], ids[68..]);
        let mut read: Vec<String> = seen.into_iter().flatten().collect();
        read.sort_by_key(|id| ids.iter().position(|one| one == id));
        assert_eq!(read, ids, "each once");
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_is_read_beside_a_quick_list_or_after_a_failure() {
        let count = Mutex::new(0);
        let failing = |_: Vec<String>| {
            *count.lock().unwrap() += 1;
            std::future::ready(false)
        };
        let quick = tokio::time::sleep(SLOW / 2);
        read(quick, threads(100).1, failing).await;
        assert_eq!(*count.lock().unwrap(), 0);
        let slow = tokio::time::sleep(SLOW * 10);
        read(slow, threads(100).1, failing).await;
        assert_eq!(*count.lock().unwrap(), 2, "once for each of the two");
    }
}
