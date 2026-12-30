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
/// A part that took no longer was in memory already, or on a disk that needs no
/// help. Then what the list takes is its own work, which a second reader of the
/// same rows only slows down.
const QUICK: Duration = Duration::from_millis(20);
/// After how many such parts one after another a part from the middle is looked
/// at, and ends the help if it was quick too. What was used last lies at the end
/// and is the likeliest to be in memory, so it alone says little about the rest.
const ENOUGH: usize = 4;
/// How many threads are read at once. After each part another read has its turn.
const PART: usize = 32;

/// The outcome of `list`, which tells `order`, its threads in the order in which
/// it reads them. `read` reads some of them and says how long that took, without
/// its wait for a reader; when it fails nothing is read ahead any more.
pub(crate) async fn read<T, R>(
    list: impl Future<Output = T>,
    order: oneshot::Receiver<Vec<String>>,
    read: impl Fn(Vec<String>) -> R,
) -> T
where
    R: Future<Output = Option<Duration>>,
{
    let mut list = pin!(list);
    if let Ok(done) = tokio::time::timeout(SLOW, &mut list).await {
        return done;
    }
    let ahead = async {
        let left = Mutex::new(order.await.unwrap_or_default());
        let take = |middle: bool| -> Vec<String> {
            let mut left = left.lock().unwrap_or_else(PoisonError::into_inner);
            let end = if middle { left.len() / 2 } else { left.len() };
            left.drain(end.saturating_sub(PART)..end).collect()
        };
        let one = || async {
            let mut quick = 0;
            while quick <= ENOUGH {
                let part = take(quick == ENOUGH);
                if part.is_empty() {
                    break;
                }
                let Some(took) = read(part).await else {
                    break;
                };
                quick = if took > QUICK { 0 } else { quick + 1 };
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

    /// Reads of which each takes as long as `takes` says for its first thread,
    /// after a wait for a reader, until all is read; and what they read.
    async fn beside(count: usize, takes: impl Fn(usize) -> Duration) -> Vec<Vec<String>> {
        const WAIT: Duration = Duration::from_millis(50);
        let seen = Mutex::new(Vec::new());
        let all = Notify::new();
        let list = async {
            // Longer than reading all of it one after another would take.
            let _ = tokio::time::timeout(Duration::from_secs(60), all.notified()).await;
        };
        read(list, threads(count).1, |part| {
            let takes = takes(part[0][1..].parse().unwrap());
            let mut seen = seen.lock().unwrap();
            seen.push(part);
            if seen.iter().map(Vec::len).sum::<usize>() == count {
                all.notify_one();
            }
            async move {
                tokio::time::sleep(WAIT + takes).await;
                Some(takes)
            }
        })
        .await;
        seen.into_inner().unwrap()
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_lists_threads_are_read_from_its_end() {
        let (ids, _) = threads(1_000);
        let seen = beside(1_000, |_| QUICK * 2).await;
        assert_eq!(seen[0], ids[968..]);
        let mut read: Vec<String> = seen.into_iter().flatten().collect();
        read.sort_by_key(|id| ids.iter().position(|one| one == id));
        assert_eq!(read, ids, "each once");
    }

    /// With the database in memory the help would only take the time it saves.
    #[tokio::test(start_paused = true)]
    async fn what_is_in_memory_is_not_read_ahead() {
        let seen = beside(1_000, |_| QUICK / 2).await;
        assert_eq!(seen.len(), 2 * (ENOUGH + 1));
    }

    /// The newest threads were used a moment ago, the rest was not.
    #[tokio::test(start_paused = true)]
    async fn the_newest_in_memory_do_not_end_the_help_for_the_rest() {
        let seen = beside(
            1_000,
            |thread| {
                if thread < 700 { QUICK * 2 } else { QUICK / 2 }
            },
        )
        .await;
        assert_eq!(seen.iter().map(Vec::len).sum::<usize>(), 1_000);
    }

    #[tokio::test(start_paused = true)]
    async fn nothing_is_read_beside_a_quick_list_or_after_a_failure() {
        let count = Mutex::new(0);
        let failing = |_: Vec<String>| {
            *count.lock().unwrap() += 1;
            std::future::ready(None)
        };
        let quick = tokio::time::sleep(SLOW / 2);
        read(quick, threads(100).1, failing).await;
        assert_eq!(*count.lock().unwrap(), 0);
        let slow = tokio::time::sleep(SLOW * 10);
        read(slow, threads(100).1, failing).await;
        assert_eq!(*count.lock().unwrap(), 2, "once for each of the two");
    }
}
