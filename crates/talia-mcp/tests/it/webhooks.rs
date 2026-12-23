//! Webhooks: what upstream's endpoint answered and sent to a receiver of the
//! recorder's (`tests/upstream/TaliaMcpWebhooks.test.ts`), asked of this one
//! with a receiver on this machine. Ids of subscriptions, ports and what is
//! drawn at random are compared by where they first appear; the ids and the
//! signing have their own tests in `src/webhooks`.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use hmac::{Hmac, KeyInit as _, Mac as _};
use regex::Regex;
use serde_json::{Value, json};
use sha2::Sha256;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::events::{Stage, milestone, stage};
use crate::support::{Answer, fixture};

/// One request the receiver got.
struct Got {
    path: String,
    headers: Vec<(String, String)>,
    body: String,
    /// It was told to answer late or never.
    open: bool,
    /// The sender has closed the connection: it has what it waited for.
    done: oneshot::Receiver<()>,
}

#[derive(Default)]
struct Script {
    replies: Mutex<HashMap<String, VecDeque<Value>>>,
    release: Notify,
}

async fn receive(listener: TcpListener, script: Arc<Script>, got: mpsc::UnboundedSender<Got>) {
    loop {
        let (socket, _) = listener.accept().await.unwrap();
        tokio::spawn(answer(socket, Arc::clone(&script), got.clone()));
    }
}

async fn answer(mut socket: TcpStream, script: Arc<Script>, got: mpsc::UnboundedSender<Got>) {
    let mut heard = Vec::new();
    let mut piece = [0; 4096];
    let (head, length) = loop {
        let read = socket.read(&mut piece).await.unwrap_or(0);
        if read == 0 {
            return;
        }
        heard.extend_from_slice(&piece[..read]);
        // TLS where there is none: refused as an HTTP server refuses it.
        if heard[0] == 0x16 {
            let refused = b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\n\r\n";
            let _gone = socket.write_all(refused).await;
            return;
        }
        let Some(end) = heard.windows(4).position(|four| four == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8(heard[..end].to_vec()).unwrap();
        let length = head
            .lines()
            .find_map(|line| line.strip_prefix("content-length: "))
            .map_or(0, |length| length.parse::<usize>().unwrap());
        if heard.len() >= end + 4 + length {
            heard.drain(..end + 4);
            break (head, length);
        }
    };
    let body = String::from_utf8(heard[..length].to_vec()).unwrap();
    let mut lines = head.lines();
    let path = lines.next().unwrap().split(' ').nth(1).unwrap().to_owned();
    let headers = lines
        .map(|line| line.split_once(": ").unwrap())
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
    let reply = {
        let mut replies = script.replies.lock().unwrap();
        replies.get_mut(&path).and_then(VecDeque::pop_front)
    };
    let reply = reply.unwrap_or_else(|| json!("ok"));
    let released = script.release.notified();
    tokio::pin!(released);
    // Waiting before the test can release.
    released.as_mut().enable();
    let (done, finished) = oneshot::channel();
    let open = reply == "hang" || reply == "hold";
    let parsed: Value = serde_json::from_str(&body).unwrap_or_default();
    let got_it = got.send(Got {
        path,
        headers,
        body,
        open,
        done: finished,
    });
    got_it.unwrap();
    if reply == "hold" {
        released.await;
    }
    let echo = |padding: usize| {
        if parsed["type"] != "verification" {
            return String::new();
        }
        let mut echo = json!({ "challenge": parsed["challenge"] });
        if padding > 0 {
            echo["padding"] = "x".repeat(padding).into();
        }
        echo.to_string()
    };
    if reply != "hang" {
        let status = reply["status"].as_u64().unwrap_or(200);
        let body = match reply.as_str() {
            Some("wrong") => r#"{"challenge":"not it"}"#.to_owned(),
            Some("text") => "thanks".to_owned(),
            Some("huge") => echo(9_000),
            _ => echo(0),
        };
        let location = reply["location"]
            .as_str()
            .map(|to| format!("location: {to}\r\n"))
            .unwrap_or_default();
        let response = format!(
            "HTTP/1.1 {status} Told\r\n{location}content-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let _gone = socket.write_all(response.as_bytes()).await;
    }
    // Until the sender closes, however it does.
    while matches!(socket.read(&mut piece).await, Ok(read) if read > 0) {}
    let _unheard = done.send(());
}

/// Lets what was woken run.
async fn settle() {
    for _ in 0..256 {
        tokio::task::yield_now().await;
    }
}

/// Names what differs between two servers by the order it first appears in.
struct Names {
    pattern: Regex,
    seen: HashMap<String, usize>,
}

impl Names {
    fn new() -> Self {
        let pattern = concat!(
            "sub_[0-9a-f]{32}|evt_[A-Za-z0-9_-]{22}",
            "|msg_(?:verification|gap|terminated)_[A-Za-z0-9_-]{24}",
            r#"|"challenge":"[A-Za-z0-9_-]{43}"|127\.0\.0\.1:[0-9]+"#,
        );
        Self {
            pattern: Regex::new(pattern).unwrap(),
            seen: HashMap::new(),
        }
    }

    fn of(&mut self, text: &str) -> String {
        let replaced = self.pattern.replace_all(text, |found: &regex::Captures| {
            let next = self.seen.len();
            let number = *self.seen.entry(found[0].to_owned()).or_insert(next);
            format!("<{number}>")
        });
        replaced.into_owned()
    }
}

struct Receiver {
    port: u16,
    closed: u16,
    script: Arc<Script>,
    got: mpsc::UnboundedReceiver<Got>,
    server: JoinHandle<()>,
    /// Requests answered late, still to be waited for.
    held: Vec<oneshot::Receiver<()>>,
}

async fn receiver() -> Receiver {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let spare = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed = spare.local_addr().unwrap().port();
    drop(spare);
    let script = Arc::<Script>::default();
    let (tell, got) = mpsc::unbounded_channel();
    let server = tokio::spawn(receive(listener, Arc::clone(&script), tell));
    Receiver {
        port,
        closed,
        script,
        got,
        server,
        held: Vec::new(),
    }
}

struct Play {
    stage: Stage,
    receiver: Receiver,
    expected: Names,
    actual: Names,
    /// The recording's ports.
    recorded: (String, String),
    calls: HashMap<String, JoinHandle<Answer>>,
}

/// The entries of a `webhook-signature`, by which of the two secrets signed.
fn signers(headers: &[(&str, &str)], body: &str) -> Vec<u8> {
    let header = |wanted: &str| headers.iter().find(|(name, _)| *name == wanted).unwrap().1;
    let signed = format!(
        "{}.{}.{body}",
        header("webhook-id"),
        header("webhook-timestamp")
    );
    let entries = header("webhook-signature").split(' ');
    let signer = |entry: &str| {
        let secret = [1_u8, 2].into_iter().find(|byte| {
            let mut mac = Hmac::<Sha256>::new_from_slice(&[*byte; 32]).unwrap();
            mac.update(signed.as_bytes());
            entry == format!("v1,{}", STANDARD.encode(mac.finalize().into_bytes()))
        });
        secret.expect("signed with a secret of the subscription")
    };
    entries.map(signer).collect()
}

impl Play {
    fn here(&self, recorded: &Value) -> Value {
        let text = talia_json::stringify(recorded)
            .replace(
                &self.recorded.0,
                &format!("127.0.0.1:{}", self.receiver.port),
            )
            .replace(
                &self.recorded.1,
                &format!("127.0.0.1:{}", self.receiver.closed),
            );
        serde_json::from_str(&text).unwrap()
    }

    fn start(&mut self, label: &str, request: &Value) {
        let request = self.stage.request(&self.here(request));
        let call = self.stage.world.sending(request);
        self.calls.insert(label.to_owned(), call);
    }

    async fn finish(&mut self, label: &str, response: &Value) {
        let answer = self.calls.remove(label).unwrap().await.unwrap();
        assert_eq!(answer.status.as_u16(), response["status"], "{label}");
        let body = axum::body::to_bytes(answer.body, usize::MAX).await;
        let body = String::from_utf8(body.unwrap().to_vec()).unwrap();
        let body: Value = serde_json::from_str(&body).unwrap();
        // As text: the order of the members counts.
        assert_eq!(
            self.actual.of(&talia_json::stringify(&body)),
            self.expected.of(&talia_json::stringify(&response["body"])),
            "{label}"
        );
        settle().await;
    }

    async fn received(&mut self, requests: &[Value], at: usize) {
        for expected in requests {
            let got = self.receiver.got.recv().await.expect("the receiver runs");
            assert_eq!(got.path, expected["path"], "step {at}: {}", got.body);
            let sent = expected["body"].as_str().unwrap();
            assert_eq!(
                self.actual.of(&got.body),
                self.expected.of(sent),
                "step {at}"
            );
            let headers: Vec<(&str, &str)> = got
                .headers
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str()))
                .collect();
            let theirs: Vec<(&str, &str)> = expected["headers"]
                .as_object()
                .unwrap()
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str().unwrap()))
                .collect();
            let compared = |headers: &[(&str, &str)], names: &mut Names| {
                let mut compared: Vec<String> = headers
                    .iter()
                    .filter(|(name, _)| *name != "webhook-signature")
                    .map(|(name, value)| format!("{name}: {value}"))
                    .collect();
                compared.sort();
                names.of(&compared.join("\n"))
            };
            assert_eq!(
                compared(&headers, &mut self.actual),
                compared(&theirs, &mut self.expected),
                "step {at}"
            );
            assert_eq!(
                signers(&headers, &got.body),
                signers(&theirs, sent),
                "step {at}"
            );
            if got.open {
                self.receiver.held.push(got.done);
            } else {
                got.done.await.expect("the connection ends");
            }
        }
        settle().await;
        let more = self.receiver.got.try_recv();
        let more = more.map(|got| got.body);
        assert!(more.is_err(), "step {at}: {more:?}");
    }
}

#[tokio::test]
async fn subscribes_and_delivers_as_upstream_does() {
    let recorded = fixture("wire/webhooks.json");
    let port = |name: &str| format!("127.0.0.1:{}", recorded[name].as_u64().unwrap());
    let mut play = Play {
        stage: stage().await,
        receiver: receiver().await,
        expected: Names::new(),
        actual: Names::new(),
        recorded: (port("port"), port("closed")),
        calls: HashMap::new(),
    };
    let steps = recorded["steps"].as_array().unwrap();
    for (at, step) in steps.iter().enumerate() {
        let label = step["label"].as_str().unwrap_or_default();
        match step["op"].as_str().unwrap() {
            "start" => play.start(label, &step["request"]),
            "finish" => play.finish(label, &step["response"]).await,
            "received" => {
                let requests = step["requests"].as_array().unwrap();
                play.received(requests, at).await;
            }
            "reply" => {
                let replies = step["replies"].as_array().unwrap();
                let path = step["path"].as_str().unwrap().to_owned();
                let replies = replies.iter().cloned().collect();
                let mut script = play.receiver.script.replies.lock().unwrap();
                script.insert(path, replies);
            }
            "release" => {
                settle().await;
                play.receiver.script.release.notify_waiters();
                for done in play.receiver.held.drain(..) {
                    done.await.expect("the connection ends");
                }
                settle().await;
            }
            "advance" => {
                let ms = step["ms"].as_u64().unwrap();
                let clock = &play.stage.world.clock;
                clock.advance(Duration::from_millis(ms)).await;
                settle().await;
            }
            "publish" => {
                play.stage.hub.publish(milestone(&step["event"]));
                settle().await;
            }
            "publishMany" => {
                let from = step["from"].as_u64().unwrap();
                for n in from..from + step["count"].as_u64().unwrap() {
                    play.stage.hub.publish(milestone(&settled(n)));
                    // As in the recording, the first is taken before the rest
                    // arrive.
                    if n == from {
                        settle().await;
                    }
                }
                settle().await;
            }
            "fill" => fill(&mut play, step, steps).await,
            "revoke" => {
                play.stage.world.links.end("session-talia");
                settle().await;
            }
            other => panic!("an unknown step: {other}"),
        }
    }
    play.receiver.server.abort();
}

/// `settled` of the recorder.
fn settled(n: u64) -> Value {
    json!({
        "id": format!("thread.run_settled:run:{n}"),
        "occurredAt": talia_prims::DateTimeUtc::from_millis(crate::events::START + n as i64)
            .unwrap()
            .format_iso(),
        "projectId": "project:one", "threadId": "thread:parent", "parentThreadId": null,
        "actor": { "type": "agent", "id": "codex" }, "isSubagentChild": false,
        "type": "thread.run_settled", "runId": format!("run:{n}"), "outcome": "completed",
    })
}

/// The subscriptions up to the cap, which the recording does not list: the
/// requests of the first, with other arguments.
async fn fill(play: &mut Play, step: &Value, steps: &[Value]) {
    let first = steps.iter().find(|step| step["label"] == "cap 0").unwrap();
    for n in step["from"].as_u64().unwrap()..step["to"].as_u64().unwrap() {
        let mut request = first["request"].clone();
        request["body"]["params"]["arguments"] = json!({ "threadIds": [format!("t{n}")] });
        let request = play.stage.request(&play.here(&request));
        let answer = play.stage.world.send(request).await;
        let body = axum::body::to_bytes(answer.body, usize::MAX).await;
        let body: Value = serde_json::from_slice(&body.unwrap()).unwrap();
        assert!(body["result"]["id"].is_string(), "{n}: {body}");
    }
}
