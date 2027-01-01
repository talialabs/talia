//! What is sent after a connection has ended: a press never, a message once.

use std::collections::HashMap;
use std::sync::Arc;

use futures_util::{FutureExt as _, StreamExt as _};
use tokio::io::DuplexStream;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::Role;

use super::*;
use crate::answering::Attached;
use crate::client::outbox::Wrote;
use crate::client::{Action, Command, Followup, Origin, View};
use crate::connection::State;
use crate::keys::Gate;
use crate::requests::Decision;
use crate::rpc::Conversation;
use crate::send::{Outgoing, Picture};
use crate::store::Session;
use crate::transport::{self, Trust};

const BROKE: &str = "The connection broke before the server answered.";

pub(in crate::client) fn worker() -> (
    Worker,
    mpsc::UnboundedSender<Action>,
    mpsc::UnboundedReceiver<Event>,
) {
    let (actions, inbox) = mpsc::unbounded_channel();
    let (publisher, _view) = watch::channel(View {
        connection: State::START,
        retry_in: Default::default(),
        way: None,
        found: Arc::default(),
        pairing: None,
        unencrypted: Default::default(),
        shell: Arc::default(),
        thread: None,
        beside: Arc::default(),
        changes: None,
        no_repository: false,
        folders: Arc::default(),
        run: None,
        details: Arc::default(),
        catalog: Arc::default(),
        branches: Arc::default(),
        brought: Default::default(),
    });
    let (events, said) = mpsc::unbounded_channel();
    let worker = Worker {
        relay: Arc::default(),
        folders: Vec::new(),
        gate: Gate::new(
            Session {
                origin: "http://127.0.0.1:1".to_owned(),
                environment_id: String::new(),
                label: String::new(),
                token: "".into(),
            },
            Trust::default(),
        ),
        wake: Arc::new(|| {}),
        inbox,
        publisher,
        events,
        state: State::START,
        shell: Default::default(),
        front: None,
        watched: Vec::new(),
        ahead: Vec::new(),
        asked_ahead: Default::default(),
        brought: 0,
        threads: Vec::new(),
        checkouts: Vec::new(),
        counted: HashMap::new(),
        run: None,
        commands: Vec::new(),
        followed: Vec::new(),
        early: None,
        watches: Default::default(),
        dictation: Default::default(),
        reading: Default::default(),
        kept: None,
        wakes: Default::default(),
        spares: Default::default(),
        signs: Default::default(),
        ways: Default::default(),
        posting: Default::default(),
        hurried: false,
        unapproved: 0,
        installation: None,
    };
    (worker, actions, said)
}

pub(in crate::client) type Server = WebSocketStream<DuplexStream>;

/// A connection whose other end the test holds.
pub(in crate::client) async fn link() -> (Link, Server) {
    let (near, far) = tokio::io::duplex(1 << 20);
    let near: Box<dyn transport::Stream> = Box::new(near);
    let socket = WebSocketStream::from_raw_socket(near, Role::Client, None).await;
    let server = WebSocketStream::from_raw_socket(far, Role::Server, None).await;
    let link = Link::new(socket, Conversation::new(None), mpsc::unbounded_channel().0);
    (link, server)
}

/// A request a stand-in server got, against upstream's contracts.
pub(in crate::client) fn held(method: &str, payload: &Value) {
    if let Err(fault) = talia_native_contract::check(method, payload) {
        panic!("against upstream's contracts: {fault}");
    }
}

/// The requests that have arrived, but for the thread list that every connection asks for.
async fn arrived(server: &mut Server) -> Vec<(String, Value)> {
    // The writer has its turn first.
    tokio::task::yield_now().await;
    let mut all = Vec::new();
    while let Some(Some(Ok(frame))) = server.next().now_or_never() {
        let text = frame.into_text().unwrap();
        let mut request: Value = serde_json::from_str(&text).unwrap();
        let method = request["tag"].as_str().unwrap().to_owned();
        held(&method, &request["payload"]);
        if method != "orchestration.subscribeShell" {
            all.push((method, request["payload"].take()));
        }
    }
    all
}

/// One of each way in which something a person does reaches the server.
fn presses() -> Vec<Action> {
    let call = |number, call| Action::Call { number, call };
    let thread = || "thread".to_owned();
    vec![
        call(
            1,
            Call::command(json!({"type": "thread.delete", "threadId": "thread"})),
        ),
        call(
            2,
            Call::change(
                "projects.mutate",
                json!({"type": "project.delete", "commandId": "command", "projectId": "project"}),
            ),
        ),
        Action::Stop { thread: thread() },
        Action::Decide {
            thread: thread(),
            request: "request".to_owned(),
            decision: Decision::Accept,
            feedback: None,
        },
        Action::Switch {
            thread: thread(),
            cwd: "/repo".to_owned(),
            branch: "other".to_owned(),
        },
        answer_with_a_picture(),
    ]
}

fn answer_with_a_picture() -> Action {
    let picture = crate::send::Picture::new("shot.png", vec![0x89, b'P', b'N', b'G']).unwrap();
    let attached = Attached {
        pictures: vec![picture],
        files: Vec::new(),
    };
    Action::Answer {
        thread: "thread".to_owned(),
        request: "request".to_owned(),
        answers: [("question".to_owned(), json!(""))].into_iter().collect(),
        attached: [("question".to_owned(), attached)].into(),
    }
}

/// What the server says to the pictures of an answer, and what it is asked next.
async fn after_the_pictures(kept: Value) -> (Vec<(String, Value)>, Option<Event>) {
    let (mut worker, _actions, mut said) = worker();
    let (mut link, mut server) = link().await;
    let press = answer_with_a_picture();
    assert!(worker.act(&mut link, press).await.is_ok());
    assert_eq!(
        arrived(&mut server).await[0].0,
        "assets.persistChatAttachments"
    );
    let request = worker.commands[0].request.expect("asked");
    let kept = serde_json::value::to_raw_value(&kept).unwrap();
    if let Some(Followup::Answer(payload, origin)) = worker.answered(request, Ok(Some(kept))) {
        assert!(worker.command(&mut link, payload, origin).await.is_ok());
    }
    (arrived(&mut server).await, said.try_recv().ok())
}

#[tokio::test]
async fn an_answer_goes_once_the_server_has_its_pictures() {
    let kept = json!({"attachments": [{
        "type": "image", "id": "picture", "name": "shot.png", "mimeType": "image/png",
        "sizeBytes": 4,
    }]});
    let (asked, said) = after_the_pictures(kept).await;
    assert!(said.is_none(), "{said:?}");
    let [(method, answer)] = asked.as_slice() else {
        panic!("{asked:?}");
    };
    assert_eq!(method, "orchestration.dispatchCommand");
    assert_eq!(answer["type"], "runtime-request.respond");
    assert_eq!(
        answer["attachmentsByQuestionId"]["question"][0]["id"],
        "picture"
    );

    let (asked, said) = after_the_pictures(json!({"attachments": []})).await;
    assert_eq!(asked, []);
    assert!(
        matches!(
            said,
            Some(Event::NotAnswered {
                maybe_arrived: false,
                ..
            })
        ),
        "{said:?}"
    );
}

#[tokio::test]
async fn an_answer_that_was_taken_is_said() {
    let (mut worker, _actions, mut said) = worker();
    let (mut link, _server) = link().await;
    let press = Action::Dismiss {
        thread: "thread".to_owned(),
        request: "request".to_owned(),
    };
    assert!(worker.act(&mut link, press).await.is_ok());
    let request = worker.commands[0].request.expect("asked");
    assert!(worker.answered(request, Ok(None)).is_none());
    let event = said.try_recv();
    assert!(matches!(event, Ok(Event::Taken { request }) if request == "request"));
}

/// That a press has failed with these words.
fn failed(event: &Event, words: &str) -> bool {
    match event {
        Event::Answered {
            answer: Err(refusal),
            ..
        } => refusal.text == words,
        Event::NotAnswered { reason, .. }
        | Event::Failed { reason }
        | Event::FailedAt { reason, .. } => reason == words,
        _ => false,
    }
}

/// The next connection asks for nothing of what was done on the one before.
async fn nothing_goes_again(worker: &mut Worker) {
    let (mut next, mut server) = link().await;
    assert!(worker.begin(&mut next).await.is_ok());
    assert_eq!(arrived(&mut server).await, []);
}

#[tokio::test]
async fn a_press_is_not_sent_again_after_the_connection_ends() {
    for press in presses() {
        let said_as = format!("{press:?}");
        let (mut worker, _actions, mut said) = worker();
        let (mut link, mut server) = link().await;
        assert!(worker.act(&mut link, press).await.is_ok(), "{said_as}");
        assert_eq!(arrived(&mut server).await.len(), 1, "{said_as}");
        worker.lose_calls();
        let event = said.try_recv().unwrap();
        assert!(failed(&event, BROKE), "{said_as}: {event:?}");
        nothing_goes_again(&mut worker).await;
    }
}

#[tokio::test]
async fn a_press_that_could_not_be_written_is_not_kept() {
    for press in presses() {
        let said_as = format!("{press:?}");
        let (mut worker, _actions, mut said) = worker();
        let (mut link, server) = link().await;
        drop(server);
        // The writer finds out, and says so.
        assert!(worker.act(&mut link, press).await.is_ok(), "{said_as}");
        assert!(matches!(link.out.wrote.recv().await, Some(Wrote::Broke(_))));
        worker.lose_calls();
        let event = said.try_recv().unwrap();
        assert!(failed(&event, BROKE), "{said_as}: {event:?}");
        nothing_goes_again(&mut worker).await;
    }
}

#[tokio::test]
async fn a_press_without_a_connection_fails_at_once() {
    for press in presses() {
        let said_as = format!("{press:?}");
        let (mut worker, actions, mut said) = worker();
        actions.send(press).unwrap();
        drop(actions);
        // Until the channel is empty and closed.
        assert!(worker.pause(None).await.is_err());
        let event = said.try_recv().unwrap();
        assert!(failed(&event, "Not connected."), "{said_as}: {event:?}");
        nothing_goes_again(&mut worker).await;
    }
}

#[tokio::test]
async fn a_message_arrives_once_however_the_connection_ends() {
    for written in [true, false] {
        let (mut worker, _actions, mut said) = worker();
        let (mut first, mut server) = link().await;
        let message = Outgoing {
            text: "Light the lamp".to_owned(),
            ..Outgoing::default()
        };
        let thread = "thread".to_owned();
        let send = Action::Send { thread, message };
        let mut before = Vec::new();
        if written {
            assert!(worker.act(&mut first, send).await.is_ok());
            before = arrived(&mut server).await;
            assert_eq!(before.len(), 1);
        } else {
            drop(server);
            assert!(worker.act(&mut first, send).await.is_ok());
            let wrote = first.out.wrote.recv().await;
            assert!(matches!(wrote, Some(Wrote::Broke(_))));
        }
        worker.lose_calls();
        let (mut next, mut server) = link().await;
        assert!(worker.begin(&mut next).await.is_ok());
        let again = arrived(&mut server).await;
        assert_eq!(again.len(), 1, "written: {written}");
        assert_eq!(again[0].1["text"], "Light the lamp");
        if written {
            // With the same ids, by which the server takes it once.
            assert_eq!(again, before);
        }
        let request = worker.commands[0].request.unwrap();
        assert!(worker.answered(request, Ok(None)).is_none());
        // Said once, so that the copy on the disk is let go.
        assert!(matches!(said.try_recv(), Ok(Event::Sent { .. })));
        worker.lose_calls();
        nothing_goes_again(&mut worker).await;
        assert!(said.try_recv().is_err());
    }
}

/// The turn was being stopped as the message came: nobody is told, and it goes again to wait.
#[tokio::test(start_paused = true)]
async fn a_message_for_a_turn_that_stops_goes_again_by_itself() {
    let (mut worker, _actions, mut said) = worker();
    let (mut link, mut server) = link().await;
    let message = Outgoing {
        id: "message".to_owned(),
        text: "Light the lamp".to_owned(),
        follows: true,
        ..Outgoing::default()
    };
    let send = Action::Send {
        thread: "thread".to_owned(),
        message,
    };
    assert!(worker.act(&mut link, send).await.is_ok());
    assert_eq!(arrived(&mut server).await[0].1["deliveryIntent"], "steer");
    let refusal = || Refusal {
        tag: "OrchestrationV2DispatchCommandError".to_owned(),
        text: "Target run r is stopping and cannot be steered.".to_owned(),
    };
    let request = worker.commands[0].request.expect("asked");
    let Some(Followup::Message(again)) = worker.answered(request, Err(refusal())) else {
        panic!("it does not go again");
    };
    assert!(said.try_recv().is_err());
    assert!(worker.step(&mut link, again).await.is_ok());
    let second = arrived(&mut server).await;
    assert_eq!(second[0].1["dispatchMode"]["type"], "queue_after_active");
    assert_eq!(second[0].1["messageId"], "message");
    // Once: what is refused again comes back to the person.
    let request = worker.commands[0].request.expect("asked");
    assert!(worker.answered(request, Err(refusal())).is_none());
    assert!(matches!(said.try_recv(), Ok(Event::NotSent { .. })));
}

/// What the message under way was last asked with.
fn asked(worker: &Worker) -> RequestId {
    let mut all = worker.commands.iter();
    let message = all.find(|one| matches!(one.origin, Origin::Message(_)));
    message.and_then(|one| one.request).expect("a message")
}

fn stopping(before: &str) -> Refusal {
    Refusal {
        tag: "OrchestrationV2DispatchCommandError".to_owned(),
        text: format!("{before}Target run r is stopping and cannot be steered."),
    }
}

fn with_a_picture(pictures: bool) -> Action {
    let picture = Picture::new("lamp.png", b"\x89PNG\r\n".to_vec()).expect("a picture");
    let message = Outgoing {
        id: "message".to_owned(),
        text: "Light the lamp".to_owned(),
        follows: true,
        pictures: if pictures { vec![picture] } else { Vec::new() },
        ..Outgoing::default()
    };
    Action::Send {
        thread: "thread".to_owned(),
        message,
    }
}

/// A Stop, in the two ways in which one is asked for.
fn stop_of(thread: &str, call: bool) -> Action {
    if call {
        let call = Call::command(crate::background::stop(thread));
        return Action::Call { number: 1, call };
    }
    Action::Stop {
        thread: thread.to_owned(),
    }
}

/// It was sent before the person's own Stop, so it starts nothing after that: neither while its
/// picture goes up, nor as the server refuses it.
#[tokio::test(start_paused = true)]
async fn a_message_from_before_the_own_stop_comes_back() {
    for (pictures, call) in [(true, true), (true, false), (false, true), (false, false)] {
        let (mut worker, _actions, mut said) = worker();
        let (mut link, mut server) = link().await;
        let send = with_a_picture(pictures);
        assert!(worker.act(&mut link, send).await.is_ok());
        let stop = stop_of("thread", call);
        assert!(worker.act(&mut link, stop).await.is_ok());
        assert_eq!(arrived(&mut server).await.len(), 2);
        let request = asked(&worker);
        if pictures {
            let Some(Followup::Message(next)) = worker.answered(request, Ok(None)) else {
                panic!("the picture is there");
            };
            assert!(worker.step(&mut link, next).await.is_ok());
        } else {
            assert!(worker.answered(request, Err(stopping(""))).is_none());
        }
        assert_eq!(arrived(&mut server).await, []);
        let Ok(Event::NotSent {
            message,
            reason,
            maybe_arrived,
            ..
        }) = said.try_recv()
        else {
            panic!("it does not come back");
        };
        assert_eq!(message.text, "Light the lamp");
        assert_eq!(message.pictures.len(), usize::from(pictures));
        assert_eq!(reason, "The turn was stopped first.");
        assert!(!maybe_arrived);
    }
}

/// One that was sent after the Stop, or while another thread was stopped, goes on.
#[tokio::test(start_paused = true)]
async fn a_message_from_after_the_own_stop_goes() {
    for after in [true, false] {
        let (mut worker, _actions, mut said) = worker();
        let (mut link, mut server) = link().await;
        let (first, second) = if after {
            (stop_of("thread", true), with_a_picture(true))
        } else {
            (with_a_picture(true), stop_of("another", true))
        };
        assert!(worker.act(&mut link, first).await.is_ok());
        assert!(worker.act(&mut link, second).await.is_ok());
        arrived(&mut server).await;
        let request = asked(&worker);
        let Some(Followup::Message(next)) = worker.answered(request, Ok(None)) else {
            panic!("the picture is there");
        };
        assert!(worker.step(&mut link, next).await.is_ok());
        assert_eq!(arrived(&mut server).await[0].1["deliveryIntent"], "steer");
        let request = asked(&worker);
        let Some(Followup::Message(again)) = worker.answered(request, Err(stopping(""))) else {
            panic!("it does not go again");
        };
        assert!(worker.step(&mut link, again).await.is_ok());
        let again = arrived(&mut server).await;
        assert_eq!(again[0].1["dispatchMode"]["type"], "queue_after_active");
        assert!(said.try_recv().is_err());
    }
}

/// The connection breaks before the refusal is here, and again before the answer to the second
/// sending: the message is there once.
#[tokio::test]
async fn a_message_that_goes_again_arrives_once_however_the_connection_ends() {
    let (mut worker, _actions, mut said) = worker();
    let (mut first, mut server) = link().await;
    let send = with_a_picture(false);
    assert!(worker.act(&mut first, send).await.is_ok());
    let steered = arrived(&mut server).await;

    worker.lose_calls();
    let (mut next, mut server) = link().await;
    assert!(worker.begin(&mut next).await.is_ok());
    assert_eq!(arrived(&mut server).await, steered);
    // The server says what it said before.
    let refusal = stopping("Command message was previously rejected: ");
    let request = asked(&worker);
    let Some(Followup::Message(again)) = worker.answered(request, Err(refusal)) else {
        panic!("it does not go again");
    };
    assert!(worker.step(&mut next, again).await.is_ok());
    let queued = arrived(&mut server).await;
    assert_eq!(queued[0].1["dispatchMode"]["type"], "queue_after_active");
    assert_eq!(queued[0].1["messageId"], steered[0].1["messageId"]);
    assert_ne!(queued[0].1["commandId"], steered[0].1["commandId"]);

    worker.lose_calls();
    let (mut last, mut server) = link().await;
    assert!(worker.begin(&mut last).await.is_ok());
    // With the same ids, by which the server takes it once.
    assert_eq!(arrived(&mut server).await, queued);
    let request = asked(&worker);
    assert!(worker.answered(request, Ok(None)).is_none());
    assert!(matches!(said.try_recv(), Ok(Event::Sent { .. })));
    assert!(said.try_recv().is_err());
    worker.lose_calls();
    nothing_goes_again(&mut worker).await;
}

#[test]
fn one_answer_that_is_here_at_once_says_that_the_line_is_quick() {
    let (mut worker, _actions, _said) = worker();
    for (took, quick) in [(62, false), (10, false), (3, true), (62, true)] {
        worker.answered_after(Duration::from_millis(took));
        assert_eq!(worker.ways.quick, quick, "{took} ms");
    }
    // The computer went elsewhere, and the socket lives on.
    for _ in 0..20 {
        worker.answered_after(Duration::from_millis(62));
    }
    assert!(!worker.ways.quick);
}

#[test]
fn a_change_is_not_kept_for_the_next_connection_even_if_it_was_never_written() {
    let (mut worker, _actions, mut said) = worker();
    // What a write that failed leaves behind: no request.
    let calls = [
        Call::change("server.updateSettings", json!({})),
        Call::command(json!({})),
        Call::read("server.getConfig", json!({})),
        Call::command(json!({})).repeatable(),
    ];
    for (number, call) in calls.into_iter().enumerate() {
        worker.commands.push(Command {
            method: call.method,
            payload: call.payload,
            request: None,
            sent: Instant::now(),
            deadline: Instant::now(),
            origin: Origin::Called {
                number: number as u64,
            },
            again: call.again,
            until: None,
        });
    }
    worker.lose_calls();
    for number in [0, 1] {
        let answer = Err(not_reached(BROKE));
        assert_eq!(
            said.try_recv().ok(),
            Some(Event::Answered { number, answer })
        );
    }
    assert_eq!(said.try_recv().ok(), None);
    let kept: Vec<_> = worker.commands.iter().map(|one| one.method).collect();
    assert_eq!(kept, ["server.getConfig", "orchestration.dispatchCommand"]);
}

/// Whether what was told last says that the server may have it.
fn may_have_arrived(said: &mut mpsc::UnboundedReceiver<Event>) -> bool {
    match said.try_recv().unwrap() {
        Event::NotSent { maybe_arrived, .. } | Event::NotAnswered { maybe_arrived, .. } => {
            maybe_arrived
        }
        other => panic!("{other:?}"),
    }
}

fn say(access: Option<&'static str>) -> Action {
    Action::Send {
        thread: "thread".to_owned(),
        message: Outgoing {
            text: "Light the lamp".to_owned(),
            access,
            ..Outgoing::default()
        },
    }
}

/// A machine that slept: the runtime's clock stood still, the one on the wall did not.
#[tokio::test]
async fn a_change_that_waited_past_its_time_by_the_clock_is_not_sent_again() {
    let (mut worker, _actions, mut said) = worker();
    let (mut first, _server) = link().await;
    assert!(worker.act(&mut first, say(None)).await.is_ok());
    worker.lose_calls();
    worker.commands[0].until = Some(std::time::SystemTime::UNIX_EPOCH);
    nothing_goes_again(&mut worker).await;
    assert!(may_have_arrived(&mut said));
}

#[tokio::test]
async fn only_a_message_that_was_on_its_way_may_have_arrived() {
    // The access goes before the message: without its answer nothing of the message has gone.
    for (access, maybe) in [(None, true), (Some("approval-required"), false)] {
        let (mut worker, _actions, mut said) = worker();
        let (mut first, _server) = link().await;
        assert!(worker.act(&mut first, say(access)).await.is_ok());
        worker.commands[0].deadline = Instant::now();
        worker.expire();
        assert_eq!(may_have_arrived(&mut said), maybe, "{access:?}");
    }

    let decide = || Action::Decide {
        thread: "thread".to_owned(),
        request: "request".to_owned(),
        decision: Decision::Accept,
        feedback: Some("Not like that".to_owned()),
    };
    let (mut worker_, _actions, mut said) = worker();
    let (mut first, _server) = link().await;
    assert!(worker_.act(&mut first, decide()).await.is_ok());
    worker_.lose_calls();
    assert!(may_have_arrived(&mut said));

    // Nothing left this machine.
    for press in [say(None), decide()] {
        let (mut worker, actions, mut said) = worker();
        actions.send(press).unwrap();
        drop(actions);
        assert!(worker.pause(None).await.is_err());
        assert!(!may_have_arrived(&mut said));
    }
}

/// The requests the worker itself makes for an [`Action`], each through the code that makes its
/// payload: [`arrived`] holds them against upstream's contracts.
#[tokio::test(start_paused = true)]
async fn what_the_actions_send_is_in_the_contracts() {
    let (mut worker, _actions, _said) = worker();
    let (mut link, mut server) = link().await;
    let thread = || "thread".to_owned();
    let request = || "request".to_owned();
    let mut actions = vec![
        Action::Branches {
            cwd: "/repo".to_owned(),
        },
        Action::Switch {
            thread: thread(),
            cwd: "/repo".to_owned(),
            branch: "other".to_owned(),
        },
        Action::Queued {
            thread: thread(),
            run: "run".to_owned(),
            into: None,
        },
        Action::Queued {
            thread: thread(),
            run: "run".to_owned(),
            into: Some("into".to_owned()),
        },
        Action::Stop { thread: thread() },
        Action::Run(crate::client::Script {
            thread: thread(),
            terminal: "term-1".to_owned(),
            reused: false,
            name: "Test".to_owned(),
            command: "make test".to_owned(),
            cwd: "/repo/tree".to_owned(),
            root: "/repo".to_owned(),
            worktree: true,
            stop_on_settle: true,
            tag: 1,
        }),
        Action::Answer {
            thread: thread(),
            request: request(),
            answers: [("question".to_owned(), json!("yes"))]
                .into_iter()
                .collect(),
            attached: Default::default(),
        },
        Action::Dismiss {
            thread: thread(),
            request: request(),
        },
    ];
    for decision in [
        Decision::Accept,
        Decision::AcceptForSession,
        Decision::AcceptAlways,
        Decision::Decline,
        Decision::Cancel,
    ] {
        for feedback in [None, Some("Not so.".to_owned())] {
            actions.push(Action::Decide {
                thread: thread(),
                request: request(),
                decision,
                feedback,
            });
        }
    }
    for action in actions {
        let said = format!("{action:?}");
        assert!(worker.act(&mut link, action).await.is_ok(), "{said}");
        assert!(!arrived(&mut server).await.is_empty(), "{said}");
    }

    // A message with everything that goes before it, each step a request of its own.
    let picture = crate::send::Picture::new("shot.png", vec![0x89, b'P', b'N', b'G']).unwrap();
    let message = Outgoing {
        id: String::new(),
        text: "Look".to_owned(),
        queue: false,
        follows: false,
        pictures: vec![picture],
        files: Vec::new(),
        model: Some(json!({"instanceId": "claudeAgent", "model": "claude-opus-5-5"})),
        access: Some("full-access"),
        leave_plan: true,
        context: None,
        compact_first: true,
        fresh: false,
        done: Vec::new(),
    };
    let mut sending = crate::send::Sending::new(thread(), message, "message".to_owned(), true);
    let stored = json!({"attachments": [{
        "type": "image", "id": "picture", "name": "shot.png", "mimeType": "image/png",
        "sizeBytes": 4,
    }]});
    for step in 0.. {
        assert!(step < 8, "a message that never ends");
        let (method, payload) = sending.next("command");
        held(method, &payload);
        if !sending.goes_on(Some(stored.clone())) {
            break;
        }
    }
}

/// Two actions pressed one after the other share the idle terminal: each command is typed once,
/// also when the server answers only then, and when the card was put away meanwhile.
#[tokio::test(start_paused = true)]
async fn each_action_types_its_own_command() {
    let (mut worker, _actions, _said) = worker();
    let (mut link, _server) = link().await;
    let run = |tag: u64, command: &str| {
        Action::Run(crate::client::Script {
            thread: "thread".to_owned(),
            terminal: "term-1".to_owned(),
            reused: true,
            name: "Test".to_owned(),
            command: command.to_owned(),
            cwd: "/repo".to_owned(),
            root: "/repo".to_owned(),
            worktree: false,
            stop_on_settle: false,
            tag,
        })
    };
    for action in [run(1, "one"), run(2, "two"), Action::CloseRun] {
        assert!(worker.act(&mut link, action).await.is_ok());
    }
    let opened: Vec<_> = { worker.commands.iter() }
        .filter_map(|command| command.request)
        .collect();
    let mut typed = Vec::new();
    for request in opened {
        if let Some(Followup::Opened { tag, input }) = worker.answered(request, Ok(None)) {
            typed.push((tag, input["data"].clone()));
        }
    }
    assert_eq!(typed, [(1, json!(" one\r")), (2, json!(" two\r"))]);
}

/// An older talia leaves out of its configuration what its description says.
#[tokio::test]
async fn how_a_server_was_installed_is_known_although_its_configuration_leaves_it_out() {
    let (mut worker, _actions, mut said) = worker();
    let (mut link, _server) = link().await;
    let installation = json!({"kind": "talia", "release": "0.1.0-rehearsal.36"});
    worker.installation = Some(installation.clone());
    let follow = Follow::always(crate::settings::SUBSCRIBE, json!({}));
    let follow = Action::Follow { number: 1, follow };
    assert!(worker.act(&mut link, follow).await.is_ok());
    let request = worker.followed[0].request.expect("asked");
    let event = |capabilities: Value| {
        let config = json!({"environment": {"capabilities": capabilities}});
        let event = json!({"version": 1, "type": "snapshot", "config": config});
        RawValue::from_string(event.to_string()).expect("JSON")
    };
    let newer = json!({"kind": "talia", "release": "0.1.0-rehearsal.40"});
    let events = [
        event(json!({})),
        event(json!({"serverInstallation": newer})),
    ];
    assert!(worker.follow_values(request, &events));
    let heard = loop {
        let event = said.try_recv().expect("the events");
        if let Event::Streamed { news, .. } = event
            && let News::Values(values) = news
        {
            break values;
        }
    };
    let of = |event: &Value| {
        event["config"]["environment"]["capabilities"]["serverInstallation"].clone()
    };
    assert_eq!([of(&heard[0]), of(&heard[1])], [installation, newer]);
}

/// The answer to the call with this number, and what was answered before it.
async fn answered(client: &mut crate::client::Client) -> (u64, bool) {
    loop {
        match client.next_event().await {
            Some(Event::Answered { number, answer }) => {
                return (number, answer.is_err_and(|refusal| refusal.never_sent()));
            }
            Some(Event::Streamed { number, news }) => panic!("stream {number}: {news:?}"),
            _ => {}
        }
    }
}

#[tokio::test]
async fn restored_reads_wait_for_the_first_attempt_and_changes_do_not() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let session = Session {
        origin: format!("http://{}", listener.local_addr().unwrap()),
        environment_id: String::new(),
        label: String::new(),
        token: "made-up".into(),
    };
    let mut client = crate::client::Client::start(session, || {}).unwrap();
    // Taken and not answered: the first attempt is under way.
    let (held_open, _) = listener.accept().await.unwrap();
    let call = Call::read("server.getConfig", json!({}));
    client.act(Action::Call { number: 1, call });
    let call = Call::change("server.updateSettings", json!({}));
    client.act(Action::Call { number: 2, call });
    // A stream that stays is kept too, and is not ended.
    let follow = Follow::always("subscribeTerminalMetadata", json!({}));
    client.act(Action::Follow { number: 3, follow });
    assert_eq!(answered(&mut client).await, (2, true));
    // The attempt fails: what waited is told so.
    drop(listener);
    drop(held_open);
    assert_eq!(answered(&mut client).await, (1, true));
}

#[tokio::test]
async fn restored_reads_are_asked_once_when_the_connection_opens() {
    let (mut worker, _actions, mut said) = worker();
    let (mut link, mut server) = link().await;
    let call = Call::read("server.getConfig", json!({}));
    worker.early = Some(vec![Action::Call { number: 1, call }]);
    assert!(worker.ask_early(&mut link).await.is_ok());
    assert!(worker.ask_early(&mut link).await.is_ok());
    let methods: Vec<String> = (arrived(&mut server).await.into_iter())
        .map(|(method, _)| method)
        .collect();
    assert_eq!(methods, ["server.getConfig"]);
    assert!(worker.early.is_none());
    assert!(said.try_recv().is_err());
}
