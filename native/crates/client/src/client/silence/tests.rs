//! A line that says nothing any more, against sockets whose other end the test holds. The tests'
//! time runs ahead by itself when everything waits.

use std::sync::atomic::{AtomicU32, Ordering};

use futures_util::SinkExt as _;
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};
use tokio::time::sleep;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::Role;

use super::*;
use crate::client::calls::tests::{Server, link, worker};
use crate::client::outbox::tests::{asked, say};
use crate::transport::Cut;

const NEAR: &str = "http://192.168.1.10:3773";
const FAR: &str = "https://desk.example.com";
const PONG: &str = r#"{"_tag":"Pong"}"#;

type Actions = mpsc::UnboundedSender<Action>;
type Said = mpsc::UnboundedReceiver<Event>;

/// A worker whose server has this address.
fn worker_at(saved: &str) -> (Worker, Actions, Said) {
    let (mut worker, actions, said) = worker();
    let session = Session {
        origin: saved.to_owned(),
        environment_id: String::new(),
        label: String::new(),
        token: "made-up".into(),
    };
    let route = Route::paired(saved, session);
    assert!(worker.change_ways(vec![route.clone()]));
    worker.gate.open(route);
    (worker, actions, said)
}

async fn connection(worker: &Worker) -> (Landed, Server) {
    let (near, far) = tokio::io::duplex(1 << 20);
    let near: Box<dyn crate::transport::Stream> = Box::new(near);
    let landed = Landed {
        route: worker.gate.active(),
        socket: WebSocketStream::from_raw_socket(near, Role::Client, None).await,
        capabilities: serde_json::from_value(json!({})).expect("capabilities"),
        release: None,
        cut: Default::default(),
    };
    let server = WebSocketStream::from_raw_socket(far, Role::Server, None).await;
    (landed, server)
}

/// Every connection the worker opens takes this long, or does not come up. Returns how many it
/// opened, and the other end of the first.
async fn opens_in(worker: &mut Worker, after: Option<Duration>) -> (Arc<AtomicU32>, Server) {
    let (landed, server) = connection(worker).await;
    let mut landed = Some(landed);
    let count = Arc::new(AtomicU32::new(0));
    let counted = Arc::clone(&count);
    worker.spares.made_up = Some(Box::new(move || {
        counted.fetch_add(1, Ordering::Relaxed);
        let landed = landed.take();
        Box::pin(async move {
            match after {
                Some(after) => sleep(after).await,
                None => std::future::pending().await,
            }
            let landed = landed.ok_or_else(|| Unopened::Failed("gone".into()));
            (landed, Tried::default())
        })
    }));
    (count, server)
}

/// Passes on what comes from one end to the other, so much later.
fn carry(
    mut from: impl AsyncRead + Unpin + Send + 'static,
    mut to: impl AsyncWrite + Unpin + Send + 'static,
    later: Duration,
) {
    let (queue, mut queued) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut bytes = vec![0; 16 * 1024];
        while let Ok(length @ 1..) = from.read(&mut bytes).await {
            let _ = queue.send((Instant::now() + later, bytes[..length].to_vec()));
        }
    });
    tokio::spawn(async move {
        while let Some((due, bytes)) = queued.recv().await {
            tokio::time::sleep_until(due).await;
            if to.write_all(&bytes).await.is_err() {
                return;
            }
        }
    });
}

/// A connection on which everything takes `turn` there and back.
async fn delayed(turn: Duration) -> (Link, Server) {
    let (near, near_far) = tokio::io::duplex(1 << 20);
    let (far_near, far) = tokio::io::duplex(1 << 20);
    let (from_client, to_client) = tokio::io::split(near_far);
    let (from_server, to_server) = tokio::io::split(far_near);
    carry(from_client, to_server, turn / 2);
    carry(from_server, to_client, turn / 2);
    let near: Box<dyn crate::transport::Stream> = Box::new(near);
    let socket = WebSocketStream::from_raw_socket(near, Role::Client, None).await;
    let server = WebSocketStream::from_raw_socket(far, Role::Server, None).await;
    let pages = mpsc::unbounded_channel().0;
    (Link::new(socket, Conversation::new(None), pages), server)
}

fn read(number: u64) -> Action {
    let call = Call::read("server.getConfig", json!({}));
    Action::Call { number, call }
}

/// Answers each ping after `turn`, and says when they came.
async fn answers(server: &mut Server, turn: Duration, until: Instant) -> Vec<Instant> {
    let mut pings = Vec::new();
    while let Ok(Some(Ok(frame))) = tokio::time::timeout_at(until, server.next()).await {
        if frame
            .into_text()
            .is_ok_and(|text| text == Conversation::ping())
        {
            pings.push(Instant::now());
            sleep(turn).await;
            server.send(Frame::text(PONG)).await.unwrap();
        }
    }
    pings
}

fn millis(since: Instant) -> u128 {
    since.elapsed().as_millis()
}

#[tokio::test(start_paused = true)]
async fn at_rest_a_dead_line_is_given_up_fifteen_seconds_after_the_last_word() {
    let (mut worker, _actions, _said) = worker_at(FAR);
    let (opened, _new) = opens_in(&mut worker, Some(Duration::ZERO)).await;
    let (mut link, _server) = link().await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    let began = Instant::now();
    let ended = worker.converse(&mut link, &mut incoming).await;
    assert!(matches!(ended, Ended::Lost(reason) if reason == "The server stopped answering."));
    assert_eq!(millis(began), 15_000);
    assert_eq!(opened.load(Ordering::Relaxed), 0);
    assert!(link.fell_silent);
    assert_eq!(worker.signs.count(), 0);
}

/// Somebody closed it, and that came through the line.
#[tokio::test(start_paused = true)]
async fn a_connection_that_is_closed_did_not_fall_silent() {
    let (mut worker, _actions, _said) = worker_at(FAR);
    let (mut link, mut server) = link().await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    server.send(Frame::text(PONG)).await.unwrap();
    drop(server);
    let ended = worker.converse(&mut link, &mut incoming).await;
    assert!(matches!(ended, Ended::Lost(_)));
    assert!(!link.fell_silent);
    assert_eq!(worker.signs.count(), 1);
}

#[tokio::test(start_paused = true)]
async fn at_rest_there_is_one_ping_every_ten_seconds_also_on_a_slow_line() {
    for (turn, expected) in [(0, 12), (2, 10)] {
        let turn = Duration::from_secs(turn);
        let (mut worker, actions, _said) = worker_at(FAR);
        let (opened, _new) = opens_in(&mut worker, Some(Duration::ZERO)).await;
        let (mut link, mut server) = link().await;
        let (_pages, mut incoming) = mpsc::unbounded_channel();
        let until = Instant::now() + Duration::from_secs(125);
        let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
            let pings = answers(&mut server, turn, until).await;
            assert_eq!(pings.len(), expected);
            actions.send(Action::Close).unwrap();
        });
        assert!(matches!(ended, Ended::Closed));
        assert_eq!(opened.load(Ordering::Relaxed), 0);
    }
}

#[tokio::test(start_paused = true)]
async fn after_a_request_a_dead_line_is_replaced_in_seconds() {
    for (saved, expected) in [(NEAR, 1_850), (FAR, 3_500)] {
        let (mut worker, actions, _said) = worker_at(saved);
        let (opened, _new) = opens_in(&mut worker, Some(Duration::from_millis(100))).await;
        let (mut link, mut server) = link().await;
        let (_pages, mut incoming) = mpsc::unbounded_channel();
        server.send(Frame::text(PONG)).await.unwrap();
        let began = Instant::now();
        let (ended, asked_at) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
            sleep(Duration::from_secs(4)).await;
            actions.send(read(1)).unwrap();
            Instant::now()
        });
        assert!(matches!(ended, Ended::Replaced(..)), "{saved}");
        assert_eq!(millis(asked_at), expected, "{saved} {:?}", began.elapsed());
        assert_eq!(opened.load(Ordering::Relaxed), 1);
    }
}

/// A server that was held up answers everybody at once when it goes on, the new connection perhaps
/// first. What was asked on the old one is not lost for that.
#[tokio::test(start_paused = true)]
async fn a_server_that_goes_on_may_still_answer_on_the_old_connection() {
    for saved in [NEAR, FAR] {
        for answers in [true, false] {
            let (mut worker, actions, _said) = worker_at(saved);
            let (_opened, _new) = opens_in(&mut worker, Some(Duration::from_secs(8))).await;
            let (mut link, mut server) = link().await;
            let (_pages, mut incoming) = mpsc::unbounded_channel();
            server.send(Frame::text(PONG)).await.unwrap();
            let began = Instant::now();
            let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
                sleep(Duration::from_millis(10)).await;
                actions.send(read(1)).unwrap();
                if answers {
                    // The new one opens 9.5 s after the request.
                    sleep(Duration::from_millis(9_800)).await;
                    server.send(Frame::text(PONG)).await.unwrap();
                    sleep(Duration::from_secs(5)).await;
                    actions.send(Action::Close).unwrap();
                }
            });
            if answers {
                assert!(matches!(ended, Ended::Closed), "{saved}");
            } else {
                assert!(matches!(ended, Ended::Replaced(..)), "{saved}");
                assert_eq!(millis(began), 11_510, "{saved}");
            }
        }
    }
}

/// However long the server was held up, and though the new connection is open first.
#[tokio::test(start_paused = true)]
async fn no_hold_up_loses_what_the_old_connection_still_answers() {
    let begun = Duration::from_millis(1_500);
    let turn = Duration::from_millis(100);
    for saved in [NEAR, FAR] {
        for tenths in 14..=36 {
            let held = Duration::from_millis(tenths * 100);
            let open = held.max(begun) + turn;
            let (mut worker, actions, _said) = worker_at(saved);
            let (_opened, _new) = opens_in(&mut worker, Some(open - begun)).await;
            let (mut link, mut server) = link().await;
            let (_pages, mut incoming) = mpsc::unbounded_channel();
            server.send(Frame::text(PONG)).await.unwrap();
            let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
                sleep(Duration::from_millis(10)).await;
                actions.send(read(1)).unwrap();
                sleep(open + turn).await;
                server.send(Frame::text(PONG)).await.unwrap();
                sleep(Duration::from_secs(5)).await;
                actions.send(Action::Close).unwrap();
            });
            assert!(matches!(ended, Ended::Closed), "{saved} {held:?}");
        }
    }
}

/// The window is seen, its ping has no answer yet, and the person sends something.
#[tokio::test(start_paused = true)]
async fn a_ping_that_is_out_does_not_hide_a_request_without_an_answer() {
    let (mut worker, actions, _said) = worker_at(FAR);
    let (_opened, _new) = opens_in(&mut worker, Some(Duration::from_millis(100))).await;
    let (mut link, mut server) = link().await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    server.send(Frame::text(PONG)).await.unwrap();
    let (ended, asked_at) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
        sleep(Duration::from_secs(1)).await;
        actions.send(Action::Wake(Wake::Seen)).unwrap();
        sleep(Duration::from_secs(1)).await;
        actions.send(read(1)).unwrap();
        Instant::now()
    });
    assert!(matches!(ended, Ended::Replaced(..)));
    assert_eq!(millis(asked_at), 3_500);
}

/// An answer takes one turn over the line, another connection at least two.
#[tokio::test(start_paused = true)]
async fn a_line_with_two_seconds_of_delay_is_not_taken_for_dead() {
    for saved in [NEAR, FAR] {
        for wake in [None, Some(Wake::Network)] {
            let turn = Duration::from_secs(2);
            let (mut worker, actions, _said) = worker_at(saved);
            let (_opened, _new) = opens_in(&mut worker, Some(turn * 2)).await;
            let (mut link, mut server) = delayed(turn).await;
            let (_pages, mut incoming) = mpsc::unbounded_channel();
            server.send(Frame::text(PONG)).await.unwrap();
            let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
                for number in 0..10 {
                    sleep(Duration::from_millis(10)).await;
                    actions.send(read(number)).unwrap();
                    if let Some(wake) = wake {
                        actions.send(Action::Wake(wake)).unwrap();
                    }
                    answers(
                        &mut server,
                        Duration::ZERO,
                        Instant::now() + Duration::from_secs(7),
                    )
                    .await;
                }
                actions.send(Action::Close).unwrap();
            });
            assert!(matches!(ended, Ended::Closed), "{saved} {wake:?}");
        }
    }
}

#[tokio::test(start_paused = true)]
async fn where_no_other_connection_opens_the_line_has_its_fifteen_seconds() {
    let (mut worker, actions, _said) = worker_at(FAR);
    let (_opened, _new) = opens_in(&mut worker, None).await;
    let (mut link, mut server) = link().await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    server.send(Frame::text(PONG)).await.unwrap();
    let began = Instant::now();
    let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
        sleep(Duration::from_millis(10)).await;
        actions.send(read(1)).unwrap();
    });
    assert!(matches!(ended, Ended::Lost(_)));
    assert_eq!(millis(began), 15_000);
}

#[tokio::test(start_paused = true)]
async fn spares_that_do_not_open_are_tried_less_and_less() {
    let (mut worker, actions, _said) = worker_at(FAR);
    let (tries, mut tried) = mpsc::unbounded_channel();
    worker.spares.made_up = Some(Box::new(move || {
        tries.send(Instant::now()).unwrap();
        let away = Err(Unopened::Failed("away".into()));
        Box::pin(std::future::ready((away, Tried::default())))
    }));
    let (mut link, mut server) = link().await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    server.send(Frame::text(PONG)).await.unwrap();
    let (ended, asked_at) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
        sleep(Duration::from_millis(10)).await;
        actions.send(read(1)).unwrap();
        Instant::now()
    });
    assert!(matches!(ended, Ended::Lost(_)));
    let mut after = Vec::new();
    while let Ok(at) = tried.try_recv() {
        after.push(at.duration_since(asked_at).as_millis());
    }
    assert_eq!(after, [1_500, 2_500, 4_500, 8_500]);
}

/// A large answer in the parts a server makes of it (48 KB), each of which takes three seconds.
#[tokio::test(start_paused = true)]
async fn a_large_answer_that_still_comes_is_waited_for() {
    let (mut worker, actions, _said) = worker_at(FAR);
    let (_opened, _new) = opens_in(&mut worker, Some(Duration::from_millis(100))).await;
    let (near, near_far) = tokio::io::duplex(1 << 20);
    let (far_near, far) = tokio::io::duplex(1 << 20);
    let (from_client, mut to_client) = tokio::io::split(near_far);
    let (mut from_server, to_server) = tokio::io::split(far_near);
    carry(from_client, to_server, Duration::ZERO);
    tokio::spawn(async move {
        let mut bytes = vec![0; 1024];
        while let Ok(length @ 1..) = from_server.read(&mut bytes).await {
            // 16 KB a second.
            sleep(Duration::from_secs(1) * u32::try_from(length).unwrap() / (16 * 1024)).await;
            if to_client.write_all(&bytes[..length]).await.is_err() {
                return;
            }
        }
    });
    let near: Box<dyn crate::transport::Stream> = Box::new(near);
    let socket = WebSocketStream::from_raw_socket(near, Role::Client, None).await;
    let mut server = WebSocketStream::from_raw_socket(far, Role::Server, None).await;
    let mut link = Link::new(socket, Conversation::new(None), mpsc::unbounded_channel().0);
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    server.send(Frame::text(PONG)).await.unwrap();
    let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
        sleep(Duration::from_millis(100)).await;
        actions.send(read(1)).unwrap();
        let large = json!({"_tag": "Chunk", "requestId": "99", "values": ["x".repeat(480 * 1024)]});
        let large = large.to_string();
        let parts: Vec<_> = large.as_bytes().chunks(48 * 1024).collect();
        for (at, part) in parts.iter().enumerate() {
            let part = std::str::from_utf8(part).unwrap();
            let more = if at + 1 < parts.len() { "\u{1e}" } else { "" };
            server
                .send(Frame::text(format!("{more}{part}")))
                .await
                .unwrap();
        }
        // More is asked while it comes.
        for number in 2..12 {
            sleep(Duration::from_millis(2_900)).await;
            actions.send(read(number)).unwrap();
        }
        actions.send(Action::Close).unwrap();
    });
    assert!(matches!(ended, Ended::Closed));
}

/// A cold server that has not said anything yet, and one that says nothing on any connection.
#[tokio::test(start_paused = true)]
async fn connections_are_not_opened_one_after_the_other() {
    let (mut worker, actions, _said) = worker_at(NEAR);
    let (opened, _new) = opens_in(&mut worker, Some(Duration::ZERO)).await;
    for proven in [false, true] {
        let (mut link, mut server) = link().await;
        let (_pages, mut incoming) = mpsc::unbounded_channel();
        if proven {
            worker.spares.took_over = Some(Instant::now());
            server.send(Frame::text(PONG)).await.unwrap();
        }
        let began = Instant::now();
        let (ended, ()) = tokio::join!(worker.converse(&mut link, &mut incoming), async {
            sleep(Duration::from_millis(10)).await;
            actions.send(read(1)).unwrap();
        });
        assert!(matches!(ended, Ended::Lost(_)));
        assert_eq!(millis(began), 15_000);
    }
    assert_eq!(opened.load(Ordering::Relaxed), 0);
}

#[tokio::test(start_paused = true)]
async fn after_a_sleep_another_connection_takes_over_as_soon_as_it_is_open() {
    let (mut worker, actions, _said) = worker_at(FAR);
    let (_opened, _new) = opens_in(&mut worker, Some(Duration::from_millis(100))).await;
    let (mut link, mut server) = link().await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    // From before the sleep: it says nothing of the line now.
    server.send(Frame::text(PONG)).await.unwrap();
    server.send(Frame::Pong(vec![0; 8].into())).await.unwrap();
    let began = Instant::now();
    actions.send(Action::Wake(Wake::Slept)).unwrap();
    let ended = worker.converse(&mut link, &mut incoming).await;
    assert!(matches!(ended, Ended::Replaced(..)));
    assert_eq!(millis(began), 250);
}

#[tokio::test(start_paused = true)]
async fn after_a_sleep_the_next_attempt_goes_on_with_what_was_begun() {
    let (mut worker, actions, _said) = worker_at(FAR);
    let (opened, _new) = opens_in(&mut worker, Some(Duration::from_secs(3))).await;
    let (mut link, _server) = link().await;
    let (_pages, mut incoming) = mpsc::unbounded_channel();
    let began = Instant::now();
    actions.send(Action::Wake(Wake::Slept)).unwrap();
    let ended = worker.converse(&mut link, &mut incoming).await;
    assert!(matches!(ended, Ended::Stale));
    assert_eq!(millis(began), 1_500);
    let (landed, _) = worker.dial().await;
    assert!(landed.is_ok());
    assert_eq!(millis(began), 3_150);
    assert_eq!(opened.load(Ordering::Relaxed), 1);
}

/// What may be asked twice goes out again on the new connection, a message under its own id. What a
/// person pressed besides is told as lost, once.
#[tokio::test(start_paused = true)]
async fn a_message_on_a_dead_line_goes_over_with_its_id_and_a_press_does_not() {
    let (mut worker, actions, mut said) = worker_at(FAR);
    let (_opened, mut new) = opens_in(&mut worker, Some(Duration::from_millis(100))).await;
    let (first, mut old) = connection(&worker).await;
    let (first_cut, next_cut) = (first.cut.clone(), Cut::default());
    let press = Call::command(json!({"type": "thread.delete", "threadId": "t"}));
    let sent = async {
        old.send(Frame::text(PONG)).await.unwrap();
        sleep(Duration::from_millis(10)).await;
        actions
            .send(Action::Send {
                thread: "t".to_owned(),
                message: Outgoing {
                    text: "Hello".to_owned(),
                    ..Outgoing::default()
                },
            })
            .unwrap();
        actions
            .send(Action::Call {
                number: 7,
                call: press,
            })
            .unwrap();
        let (_, _, before) = asked(&mut old).await;
        assert_eq!(before["type"], "message.dispatch");
        let (id, _, after) = asked(&mut new).await;
        assert_eq!(before, after);
        let exit = json!({"_tag": "Success", "value": {"sequence": 5}});
        say(
            &mut new,
            json!({"_tag": "Exit", "requestId": id, "exit": exit}),
        )
        .await;
        let lost = said.recv().await;
        assert!(
            matches!(
                &lost,
                Some(Event::Answered {
                    number: 7,
                    answer: Err(_)
                })
            ),
            "{lost:?}"
        );
        let taken = said.recv().await;
        assert!(
            matches!(&taken, Some(Event::Sent { sequence: 5, .. })),
            "{taken:?}"
        );
        actions.send(Action::Close).unwrap();
    };
    let stays = async {
        let Ok(Stayed::Switch(next, Some(tried))) =
            worker.stay(first, Some(Tried::default())).await
        else {
            panic!("it stayed on the dead line");
        };
        // The window has not seen a break.
        assert!(matches!(
            worker.publisher.borrow().connection,
            State::Connected { .. }
        ));
        // Nothing of it comes later, and what is closed as usual still leaves.
        assert!(first_cut.is_cut());
        let mut next = *next;
        next.cut = next_cut.clone();
        assert!(worker.stay(next, Some(tried)).await.is_err());
        assert!(!next_cut.is_cut());
    };
    tokio::join!(stays, sent);
    assert!(said.try_recv().is_err());
}
