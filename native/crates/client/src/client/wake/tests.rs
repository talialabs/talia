//! A wake, against a socket whose other end the test holds. The tests' time runs ahead by itself
//! when everything waits, and the clock on the wall is set by hand.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use futures_util::{SinkExt as _, StreamExt as _};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::tungstenite::protocol::Role;

use super::*;
use crate::client::calls::tests::{link, worker};
use crate::connection::Event as Connection;

/// The clock on the wall, which the returned number sets forward by seconds.
pub(in crate::client) fn wall(worker: &mut Worker) -> Arc<AtomicU64> {
    let ahead = Arc::new(AtomicU64::new(0));
    let (by, start, from) = (Arc::clone(&ahead), SystemTime::now(), Instant::now());
    worker.wakes.wall =
        Box::new(move || start + from.elapsed() + Duration::from_secs(by.load(Ordering::Relaxed)));
    worker.wakes.slept();
    ahead
}

/// Reads until a ping arrives.
async fn pinged<S: AsyncRead + AsyncWrite + Unpin>(server: &mut WebSocketStream<S>) {
    while let Some(Ok(frame)) = server.next().await {
        if frame
            .into_text()
            .is_ok_and(|text| text == Conversation::ping())
        {
            return;
        }
    }
    panic!("no ping");
}

#[tokio::test(start_paused = true)]
async fn a_wake_ends_the_wait_for_the_next_try() {
    let (mut worker, actions, _said) = worker();
    for wake in [Wake::Seen, Wake::Network, Wake::Slept] {
        let began = Instant::now();
        actions.send(Action::Wake(wake)).unwrap();
        let ended = worker.pause(Some(began + Duration::from_secs(300))).await;
        assert!(matches!(ended, Ok(Connection::RetryNow)), "{wake:?}");
        assert_eq!(began.elapsed(), Duration::ZERO);
    }
    // Given up, it waits for nothing but the user and wakes.
    actions.send(Action::Wake(Wake::Network)).unwrap();
    assert!(matches!(worker.pause(None).await, Ok(Connection::RetryNow)));
}

#[tokio::test(start_paused = true)]
async fn the_window_seen_again_and_again_tries_no_more_than_every_five_seconds() {
    let (mut worker, actions, _said) = worker();
    let _ahead = wall(&mut worker);
    actions.send(Action::Wake(Wake::Seen)).unwrap();
    assert!(matches!(worker.pause(None).await, Ok(Connection::RetryNow)));
    let began = Instant::now();
    actions.send(Action::Wake(Wake::Seen)).unwrap();
    let ended = worker.pause(Some(began + Duration::from_secs(3))).await;
    assert!(matches!(ended, Ok(Connection::Due)));
    sleep(Duration::from_secs(3)).await;
    actions.send(Action::Wake(Wake::Seen)).unwrap();
    assert!(matches!(worker.pause(None).await, Ok(Connection::RetryNow)));
}

#[tokio::test(start_paused = true)]
async fn a_machine_that_slept_without_saying_so_is_seen_by_its_clocks() {
    let (mut worker, _actions, _said) = worker();
    let ahead = wall(&mut worker);
    let began = Instant::now();
    let (ended, ()) = tokio::join!(
        worker.pause(Some(began + Duration::from_secs(300))),
        async {
            sleep(Duration::from_secs(1)).await;
            ahead.store(3600, Ordering::Relaxed);
        }
    );
    assert!(matches!(ended, Ok(Connection::RetryNow)));
    assert_eq!(began.elapsed(), LOOK_EVERY);
}

#[tokio::test(start_paused = true)]
async fn a_socket_that_is_silent_after_a_wake_is_given_up_soon() {
    let (mut worker, actions, _said) = worker();
    let _ahead = wall(&mut worker);
    let (mut link, server) = link().await;
    // It hears all and what it says goes nowhere: the library answers a socket's own ping by itself.
    let silent = tokio::io::join(server.into_inner(), tokio::io::sink());
    let mut server = WebSocketStream::from_raw_socket(silent, Role::Server, None).await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    let began = Instant::now();
    actions.send(Action::Wake(Wake::Slept)).unwrap();
    let (ended, ()) = tokio::join!(
        worker.converse(&mut link, &mut incoming),
        pinged(&mut server)
    );
    assert!(matches!(ended, Ended::Stale));
    assert_eq!(began.elapsed(), Duration::from_millis(1500));
}

/// The app may not have heard of the sleep yet, and must not go by the silence from before it.
#[tokio::test(start_paused = true)]
async fn a_sleep_that_the_clocks_tell_of_counts_as_a_sign() {
    let (mut worker, _actions, _said) = worker();
    let ahead = wall(&mut worker);
    ahead.store(3600, Ordering::Relaxed);
    let (mut link, _server) = link().await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    let ended = worker.converse(&mut link, &mut incoming).await;
    assert!(matches!(ended, Ended::Stale));
    assert_eq!(worker.signs.count(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_socket_that_answers_after_a_wake_stays() {
    let (mut worker, actions, _said) = worker();
    let _ahead = wall(&mut worker);
    let (mut link, mut server) = link().await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    actions.send(Action::Wake(Wake::Slept)).unwrap();
    let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
        pinged(&mut server).await;
        let pong = Frame::text(r#"{"_tag":"Pong"}"#);
        server.send(pong).await.unwrap();
        sleep(Duration::from_secs(5)).await;
        actions.send(Action::Close).unwrap();
    });
    assert!(matches!(ended, Ended::Closed));
}

/// A server that comes up while a try of it is failing is not waited for as long as one that is
/// away.
#[tokio::test]
async fn a_try_that_was_under_way_when_the_server_came_up_is_soon_followed_by_another() {
    let (mut worker, actions, _said) = worker();
    actions.send(Action::RetryNow).unwrap();
    let ended = worker.attempt().await;
    assert!(matches!(ended, Ok(Connection::FailedAfterWake { .. })));
}
