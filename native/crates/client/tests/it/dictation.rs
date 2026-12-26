//! Dictation: what the web app's own code does with a recording and its words
//! (`upstream/dictation.mjs`), the road to the real server, and the answers of a stand-in that
//! writes speech down.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::prelude::BASE64_STANDARD;
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use talia_native_client::connection::State;
use talia_native_client::dictation::vocabulary::{Word, vocabulary};
use talia_native_client::dictation::{
    ApiKey, Ask, Capabilities, Capture, Chosen, Destination, Draft, Engine, Failure, Heard,
    ModelChange, Offer, Options, Provider, Spoken, Way, commit, request_body,
};
use talia_native_client::{Action, Client, Event, Route, Session, Store};
use talia_native_testing::{Home, PATIENCE, Server};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message as Frame;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

use crate::ONE_AT_A_TIME;

fn recorded() -> Value {
    serde_json::from_str(include_str!("../upstream/expected/dictation.json")).expect("JSON")
}

/// The generator of `dictation.mjs`.
#[expect(clippy::cast_possible_truncation, reason = "as JavaScript rounds")]
fn noise(seed: u32) -> impl FnMut() -> f32 {
    let mut state = seed;
    move || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        ((f64::from(state >> 8) / f64::from(1 << 24) - 0.5) * 2.4) as f32
    }
}

fn number(value: &Value) -> u32 {
    u32::try_from(value.as_u64().expect("a number")).expect("small")
}

#[test]
fn the_samples_and_levels_are_those_of_the_web_apps_worklet() {
    for case in recorded()["captured"].as_array().expect("cases") {
        let (rate, frames) = (number(&case["rate"]), number(&case["frames"]));
        let channels = number(&case["channels"]);
        let mut next = noise(number(&case["seed"]));
        let samples: Vec<f32> = (0..frames * channels).map(|_| 0.0).collect();
        // The script fills block by block: all of one channel's and the other's sample together.
        let samples: Vec<f32> = samples.iter().map(|_| next()).collect();
        let mut capture = Capture::new(rate);
        let mut chunks = Vec::new();
        let mut levels = Vec::new();
        for block in samples.chunks(480 * channels as usize) {
            let heard = capture.push(block, u16::try_from(channels).expect("few"));
            chunks.extend(heard.chunks);
            levels.extend(heard.levels);
        }
        chunks.extend(capture.finish());
        let lengths: Vec<usize> = chunks.iter().map(Vec::len).collect();
        assert_eq!(json!(lengths), case["lengths"], "{rate} Hz");
        let first: Vec<f32> = chunks[0][..6].to_vec();
        let expected: Vec<f64> = case["first"]
            .as_array()
            .expect("samples")
            .iter()
            .filter_map(Value::as_f64)
            .collect();
        let first: Vec<f64> = first.iter().copied().map(f64::from).collect();
        assert_eq!(first, expected, "{rate} Hz");
        let bytes = chunks
            .iter()
            .flatten()
            .flat_map(|sample| sample.to_le_bytes());
        let hash = bytes.fold(0x811c_9dc5_u32, |hash, byte| {
            (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
        });
        assert_eq!(
            u64::from(hash),
            case["hash"].as_u64().expect("a hash"),
            "{rate} Hz"
        );
        let expected = case["levels"].as_array().expect("levels");
        assert_eq!(levels.len(), expected.len(), "{rate} Hz");
        for (level, expected) in levels.iter().zip(expected) {
            let expected = expected.as_f64().expect("a level");
            assert!(
                (f64::from(*level) - expected).abs() < 1e-6,
                "{level} {expected}"
            );
        }
    }
}

fn draft(value: &Value) -> Draft {
    Draft {
        text: value["text"].as_str().expect("text").to_owned(),
        start: number(&value["start"]) as usize,
        end: number(&value["end"]) as usize,
    }
}

#[test]
fn a_transcript_goes_where_the_web_app_puts_it() {
    let recorded = recorded();
    let cases = recorded["commits"].as_array().expect("cases");
    let mut wrong = Vec::new();
    for case in cases {
        let (captured, current) = (draft(&case["captured"]), draft(&case["current"]));
        let transcript = case["transcript"].as_str().expect("text");
        let locale = case["locale"].as_str().expect("a locale");
        let got = commit(&captured, &current, transcript, locale);
        let expected = case["result"].is_object().then(|| draft(&case["result"]));
        if got != expected {
            wrong.push(format!("{case}\n  here: {got:?}"));
        }
    }
    assert!(cases.len() > 200);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn the_project_is_hinted_and_the_upload_is_written_as_the_web_app_writes_it() {
    let recorded = recorded();
    for case in recorded["vocabularies"].as_array().expect("cases") {
        let words = case["words"].as_array().expect("words");
        let project = case["project"].as_str().expect("a name");
        let words: Vec<Word> = serde_json::from_value(json!(words)).expect("words");
        let (_, hints) = vocabulary(&words, &[], &[project]);
        assert_eq!(json!(hints), case["hints"], "{project:?}");
    }
    let uploads = &recorded["uploads"];
    let samples: Vec<f32> = serde_json::from_value(uploads["samples"].clone()).expect("samples");
    let options = Options {
        language: String::new(),
        words: uploads["words"].as_array().expect("words").clone(),
        hints: serde_json::from_value(uploads["hints"].clone()).expect("hints"),
        ..Options::default()
    };
    for (pcm16, name) in [(true, "pcm16"), (false, "float32")] {
        let body = request_body(&samples, &options, pcm16);
        assert_eq!(BASE64_STANDARD.encode(body), uploads[name], "{name}");
    }
}

/// The server is asked nothing with the session before the client has checked it.
async fn connected(client: &mut Client) {
    let open = client.until(|view| matches!(view.connection, State::Connected { .. }));
    tokio::time::timeout(PATIENCE, open)
        .await
        .expect("in time")
        .expect("connected");
}

async fn heard(client: &mut Client) -> (u64, Heard) {
    let next = async {
        loop {
            match client.next_event().await {
                Some(Event::Voice { number, heard }) => return (number, heard),
                Some(_) => {}
                None => std::future::pending().await,
            }
        }
    };
    tokio::time::timeout(PATIENCE, next)
        .await
        .expect("dictation says something")
}

fn voice(client: &Client, ask: Ask) {
    client.act(Action::Voice(ask));
}

fn start(client: &Client, number: u64, way: Way) {
    let options = Options::default();
    voice(
        client,
        Ask::Start {
            number,
            way,
            options,
            pcm16: true,
        },
    );
}

fn sound(client: &Client, number: u64, length: usize) {
    let samples = vec![0.25; length].into();
    voice(client, Ask::Audio { number, samples });
}

fn failed(message: &str, again: bool) -> Heard {
    Heard::Failed(Failure {
        message: message.to_owned(),
        again,
    })
}

/// One HTTP request with the session, and the status and body of its answer.
async fn post(session: &Session, path: &str, body: &[u8]) -> (u16, Vec<u8>) {
    let host = session.origin.strip_prefix("http://").expect("an origin");
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\
         Authorization: Bearer {}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n",
        talia_native_testing::token_of(session),
        body.len()
    );
    let mut socket = TcpStream::connect(host).await.expect("the server listens");
    socket.write_all(head.as_bytes()).await.expect("it reads");
    socket.write_all(body).await.expect("it reads");
    let mut answer = Vec::new();
    socket.read_to_end(&mut answer).await.expect("an answer");
    let end = answer.windows(4).position(|four| four == b"\r\n\r\n");
    let end = end.expect("a head");
    let status = std::str::from_utf8(&answer[9..12]).expect("a status");
    (
        status.parse().expect("a status"),
        answer[end + 4..].to_vec(),
    )
}

/// Against the real server: what it offers, and every step of the road up to where a provider
/// would be asked, which no test does.
#[tokio::test]
async fn the_real_server_is_asked_what_it_offers_and_takes_the_recording() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let home = Home::new();
    // The server runs a model with Node.js alone: without it there is none to miss.
    let path = talia_native_testing::server_path(&home);
    let node = std::env::split_paths(&path).any(|folder| folder.join("node").is_file());
    let server = Server::start(&home, 0).await;
    let session = server.pair().await;
    // Saving a key asks nobody.
    let saved = post(
        &session,
        "/api/voice/cloud/openai/key",
        br#"{"key":"not-a-real-key"}"#,
    )
    .await;
    assert_eq!(saved.0, 204);
    let environment = talia_native_client::http::environment(&session.origin)
        .await
        .expect("a description");
    assert!(!environment.environment_id.is_empty());
    let mut client = Client::start(session.clone(), || {}).expect("a thread");
    connected(&mut client).await;

    let capabilities = Capabilities {
        engine: true,
        cloud: true,
        pcm16: true,
    };
    voice(
        &client,
        Ask::Offer {
            number: 1,
            capabilities,
        },
    );
    let offer = Offer {
        engine: None,
        keys: vec![Provider::Openai],
        no_model: node,
        // What the model that is offered speaks, before it is there.
        spoken: node.then(|| Spoken {
            model: "Parakeet Unified English 0.6B".to_owned(),
            languages: vec!["en".to_owned()],
            detects: false,
            translates: false,
        }),
    };
    assert_eq!(heard(&mut client).await, (1, Heard::Offer(Ok(offer))));

    // A key saved and removed as the app does it; the server only says that it has one.
    for (number, key, has) in [(10, Some("not-a-real-key-either"), true), (12, None, false)] {
        let key = key.map(|key| ApiKey::read(key).expect("a key"));
        let provider = Provider::Elevenlabs;
        voice(
            &client,
            Ask::Key {
                number,
                provider,
                key,
            },
        );
        assert_eq!(heard(&mut client).await, (number, Heard::Keyed(Ok(()))));
        voice(
            &client,
            Ask::Offer {
                number: number + 1,
                capabilities,
            },
        );
        let Heard::Offer(Ok(offer)) = heard(&mut client).await.1 else {
            panic!("no offer");
        };
        assert_eq!(offer.keys.contains(&provider), has);
    }

    start(&client, 2, Way::Cloud(Provider::Xai));
    let missing = failed("Add your xAI API key in Settings → Voice.", false);
    assert_eq!(heard(&mut client).await, (2, missing));
    start(&client, 3, Way::Server);
    // A server with no model: the engine is there to be downloaded with one. Without Node.js the
    // server says that it needs it, here and to the upload.
    let (why, reason) = if node {
        let why = "Could not start voice input. The server has no speech model yet: download one \
                   in Settings → Voice.";
        (why, "invalid_command")
    } else {
        let why = "it needs Node.js 22 or newer: install it, or set TALIA_NODE to the program";
        (why, "speech_unavailable")
    };
    assert_eq!(heard(&mut client).await, (3, failed(why, false)));

    // The server reads the recording as this app writes it, and then has no model for it, which
    // upstream answers as a command that cannot be done.
    let body = request_body(&[0.5; 3_200], &Options::default(), true);
    let (status, answer) = post(&session, "/api/voice/transcribe", &body).await;
    let answer: Value = serde_json::from_slice(&answer).expect("JSON");
    assert_eq!((status, &answer["reason"]), (400, &json!(reason)));

    // The ticket opens the live socket.
    let (status, ticket) = post(&session, "/api/auth/websocket-ticket/media", b"").await;
    assert_eq!(status, 200);
    let ticket: Value = serde_json::from_slice(&ticket).expect("JSON");
    let ticket = ticket["ticket"].as_str().expect("a ticket");
    let origin = session.origin.replacen("http", "ws", 1);
    let request = format!("{origin}/ws/voice?wsTicket={ticket}").into_client_request();
    let (mut socket, _) = tokio_tungstenite::connect_async(request.expect("an address"))
        .await
        .expect("it opens");
    let started = json!({"type": "start", "options": Options::default().value()});
    socket
        .send(Frame::text(started.to_string()))
        .await
        .expect("it reads");
    let answer = socket.next().await.expect("a frame").expect("a frame");
    let answer: Value = serde_json::from_str(answer.to_text().expect("text")).expect("JSON");
    assert_eq!(answer["type"], "error");
}

#[derive(Default)]
struct Seen {
    /// Method and path of each request, its authorization, and its body.
    requests: Vec<(String, String, Vec<u8>)>,
    /// The frames of the live socket.
    frames: Vec<Vec<u8>>,
    text: Vec<Value>,
    /// How many of the client's own sockets were opened.
    sockets: usize,
}

/// A server that writes speech down: what talia would answer with an engine or a provider.
struct StandIn {
    origin: String,
    /// While not, it hangs up on whoever comes.
    open: Arc<AtomicBool>,
    seen: Arc<Mutex<Seen>>,
    /// Answers to uploads, the next first.
    uploads: Arc<Mutex<Vec<(u16, Value)>>>,
    /// While set, a ticket is given only once the test says so.
    held: Held,
}

type Held = Arc<Mutex<Option<Arc<Hold>>>>;

#[derive(Default)]
struct Hold {
    /// The ticket was asked for.
    asked: Notify,
    release: Notify,
}

impl StandIn {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let origin = format!("http://{}", listener.local_addr().expect("an address"));
        let seen = Arc::new(Mutex::new(Seen::default()));
        let uploads = Arc::new(Mutex::new(Vec::new()));
        let held = Held::default();
        let (kept, queued) = (Arc::clone(&seen), Arc::clone(&uploads));
        let holds = Arc::clone(&held);
        let open = Arc::new(AtomicBool::new(true));
        let is_open = Arc::clone(&open);
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                if !is_open.load(Ordering::SeqCst) {
                    continue;
                }
                let (kept, queued) = (Arc::clone(&kept), Arc::clone(&queued));
                tokio::spawn(serve(socket, kept, queued, Arc::clone(&holds)));
            }
        });
        Self {
            origin,
            open,
            seen,
            uploads,
            held,
        }
    }

    fn session(&self) -> Session {
        Session {
            origin: self.origin.clone(),
            environment_id: "stand-in".to_owned(),
            label: "stand-in".to_owned(),
            token: "stand-in-token".into(),
        }
    }

    fn client(&self) -> Client {
        Client::start(self.session(), || {}).expect("a thread")
    }
}

async fn serve(
    mut socket: TcpStream,
    seen: Arc<Mutex<Seen>>,
    uploads: Arc<Mutex<Vec<(u16, Value)>>>,
    held: Held,
) {
    // One request after the other: the client asks which server this is on the connection it then
    // sends on.
    loop {
        let Some((head, body)) = asked(&mut socket).await else {
            return;
        };
        let upgrade = header(&head, "sec-websocket-key");
        if let Some(key) = upgrade {
            let head_line = head.lines().next().unwrap_or_default().to_owned();
            let answer = format!(
                "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
                 Connection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
                derive_accept_key(key.as_bytes())
            );
            if socket.write_all(answer.as_bytes()).await.is_err() {
                return;
            }
            let socket = WebSocketStream::from_raw_socket(socket, Role::Server, None).await;
            // The app's own socket is only held open.
            if head_line.starts_with("GET /ws/voice") {
                live(socket, seen).await;
            } else {
                seen.lock().expect("a lock").sockets += 1;
                socket.for_each(|_| async {}).await;
            }
            return;
        }
        if answered(&mut socket, head, body, &seen, &uploads, &held)
            .await
            .is_none()
        {
            return;
        }
    }
}

fn header(head: &str, name: &str) -> Option<String> {
    head.lines().find_map(|line| {
        let (of, value) = line.split_once(": ")?;
        of.eq_ignore_ascii_case(name).then(|| value.to_owned())
    })
}

async fn asked(socket: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut read = Vec::new();
    loop {
        let mut more = [0; 4096];
        let length @ 1.. = socket.read(&mut more).await.ok()? else {
            return None;
        };
        read.extend_from_slice(&more[..length]);
        let Some(end) = read.windows(4).position(|four| four == b"\r\n\r\n") else {
            continue;
        };
        let head = String::from_utf8_lossy(&read[..end]).into_owned();
        let length = header(&head, "content-length").and_then(|value| value.parse::<usize>().ok());
        if read.len() >= end + 4 + length.unwrap_or(0) {
            return Some((head, read[end + 4..].to_vec()));
        }
    }
}

async fn answered(
    socket: &mut TcpStream,
    head: String,
    body: Vec<u8>,
    seen: &Mutex<Seen>,
    uploads: &Mutex<Vec<(u16, Value)>>,
    held: &Mutex<Option<Arc<Hold>>>,
) -> Option<()> {
    let request = head.lines().next().unwrap_or_default();
    let request = request.trim_end_matches(" HTTP/1.1").to_owned();
    let authorization = header(&head, "authorization");
    let (status, answer) = match request.split('?').next().unwrap_or_default() {
        "GET /api/voice/status" => (
            200,
            json!({"supported": true, "state": "ready", "supportsStreaming": true,
                   "supportsStreamPcm16": true, "supportsModelLinking": true,
                   "acceleration": "gpu:0", "modelUnloadTimeout": "min_5",
                   "gpuDevices": [{"id": "0", "name": "Card"}]}),
        ),
        "GET /api/voice/models" => (
            200,
            json!({"models": [{"id": "small", "name": "Small", "description": "", "size": 1,
                   "state": "installed", "active": true, "linkedFrom": "/models/small.bin"}]}),
        ),
        "POST /api/voice/models/link" if body.ends_with(br#"nowhere"}"#) => (
            400,
            json!({"_tag": "EnvironmentRequestInvalidError", "reason": "invalid_command"}),
        ),
        "POST /api/voice/models/link"
        | "POST /api/voice/models/unload"
        | "POST /api/voice/acceleration"
        | "POST /api/voice/model-unload-timeout" => (200, json!({})),
        "GET /api/voice/cloud/keys" => (200, json!({"openai": true, "openrouter": true})),
        "POST /api/auth/websocket-ticket/media" => {
            let held = held.lock().expect("a lock").clone();
            if let Some(held) = held {
                held.asked.notify_one();
                held.release.notified().await;
            }
            (200, json!({"ticket": "a ticket&more"}))
        }
        path if path.ends_with("/transcribe") => {
            let next = uploads.lock().expect("a lock").pop();
            match next {
                Some(next) => next,
                // Silence until the app gives up.
                None => std::future::pending().await,
            }
        }
        "GET /.well-known/t3/environment" => (
            200,
            json!({"environmentId": "stand-in", "label": "stand-in",
                   "orchestrationProtocolVersion": 2}),
        ),
        _ => (404, Value::Null),
    };
    if !request.starts_with("GET /.well-known") {
        let kept = (request, authorization.unwrap_or_default(), body);
        seen.lock().expect("a lock").requests.push(kept);
    }
    let answer = answer.to_string();
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        answer.len()
    );
    socket.write_all(head.as_bytes()).await.ok()?;
    socket.write_all(answer.as_bytes()).await.ok()
}

async fn live(mut socket: WebSocketStream<TcpStream>, seen: Arc<Mutex<Seen>>) {
    let mut revision = 0;
    while let Some(Ok(frame)) = socket.next().await {
        let answer = match frame {
            Frame::Text(text) => {
                let asked: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                seen.lock().expect("a lock").text.push(asked.clone());
                if asked["type"] == "start" {
                    json!({"type": "ready"})
                } else {
                    json!({"type": "finished", "text": "hello world"})
                }
            }
            Frame::Binary(bytes) => {
                seen.lock().expect("a lock").frames.push(bytes.to_vec());
                revision += 1;
                json!({"type": "update", "revision": revision,
                       "text": {"committed": "hello", "tentative": " wor"}})
            }
            _ => continue,
        };
        let _ = socket.send(Frame::text(answer.to_string())).await;
    }
}

#[tokio::test]
async fn a_server_with_an_engine_writes_while_the_recording_runs() {
    let server = StandIn::start().await;
    let mut client = server.client();
    connected(&mut client).await;
    let capabilities = Capabilities {
        engine: true,
        cloud: false,
        pcm16: true,
    };
    voice(
        &client,
        Ask::Offer {
            number: 1,
            capabilities,
        },
    );
    let engine = Engine {
        live: true,
        live_pcm16: true,
    };
    let offer = Offer {
        engine: Some(engine),
        keys: Vec::new(),
        no_model: false,
        spoken: Some(Spoken::default()),
    };
    assert_eq!(heard(&mut client).await, (1, Heard::Offer(Ok(offer))));

    start(&client, 2, Way::Server);
    // Four seconds, more than a frame takes.
    for _ in 0..40 {
        sound(&client, 2, 1_600);
    }
    let partial = Heard::Partial {
        committed: "hello".to_owned(),
        tentative: " wor".to_owned(),
    };
    assert_eq!(heard(&mut client).await, (2, partial));
    voice(&client, Ask::Finish { number: 2 });
    loop {
        match heard(&mut client).await {
            (2, Heard::Partial { .. }) => {}
            other => {
                let written = Heard::Transcript("hello world".to_owned());
                assert_eq!(other, (2, written));
                break;
            }
        }
    }
    let seen = server.seen.lock().expect("a lock");
    let samples: usize = seen.frames.iter().map(Vec::len).sum();
    assert_eq!(samples, 40 * 3_200);
    assert!(seen.frames.iter().all(|frame| frame.len() <= 64_000));
    assert_eq!(seen.text[0]["audioEncoding"], "pcm16");
    assert_eq!(seen.text[0]["options"]["speechLanguage"], "auto");
    assert_eq!(seen.text[1], json!({"type": "finish"}));
    let ticket = seen
        .requests
        .iter()
        .find(|request| request.0.contains("ticket"))
        .expect("a ticket was asked for");
    assert_eq!(ticket.1, "Bearer stand-in-token");
}

#[tokio::test]
async fn a_better_way_waits_until_what_is_said_is_written_down() {
    let (near, far) = (StandIn::start().await, StandIn::start().await);
    near.open.store(false, Ordering::SeqCst);
    let way = |server: &StandIn| Route::paired(&server.origin, server.session());
    let client = Client::start_over(way(&near), vec![way(&far)], None, || {});
    let mut client = client.expect("a thread");
    connected(&mut client).await;
    start(&client, 1, Way::Server);
    sound(&client, 1, 1_600);
    assert!(matches!(heard(&mut client).await.1, Heard::Partial { .. }));

    near.open.store(true, Ordering::SeqCst);
    client.act(Action::RetryNow);
    let ready = async {
        while near.seen.lock().expect("a lock").sockets == 0 {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, ready)
        .await
        .expect("the better way");
    for _ in 0..20 {
        sound(&client, 1, 1_600);
        assert!(matches!(heard(&mut client).await.1, Heard::Partial { .. }));
    }
    voice(&client, Ask::Finish { number: 1 });
    let written = Heard::Transcript("hello world".to_owned());
    assert_eq!(heard(&mut client).await, (1, written));
    let samples = |server: &StandIn| -> usize {
        let seen = server.seen.lock().expect("a lock");
        seen.frames.iter().map(Vec::len).sum()
    };
    assert_eq!((samples(&near), samples(&far)), (0, 21 * 3_200));

    let over = client.until(|view| {
        let way = view.way.as_ref();
        way.is_some_and(|way| way.saved == near.origin)
    });
    let over = tokio::time::timeout(PATIENCE, over).await;
    over.expect("in time").expect("the better way");
}

#[tokio::test]
async fn the_next_start_begins_with_the_way_that_worked_last_and_goes_over_to_a_better_one() {
    let (near, far) = (StandIn::start().await, StandIn::start().await);
    near.open.store(false, Ordering::SeqCst);
    let folder = tempfile::tempdir().expect("a folder");
    let store = Store::new(folder.path().join("app"));
    store.save(&near.session()).expect("saved");
    let begin = || {
        let way = |server: &StandIn| Route::paired(&server.origin, server.session());
        let kept = (&near.session(), store.clone());
        let client = Client::start_over(way(&near), vec![way(&far)], Some(kept), || {});
        client.expect("a thread")
    };
    let sockets = |server: &StandIn| server.seen.lock().expect("a lock").sockets;
    let mut client = begin();
    connected(&mut client).await;
    let written = client.keep_now();
    // The sender goes once it is on the disk.
    let on_disk = tokio::task::spawn_blocking(move || written.recv());
    let _ = on_disk.await.expect("no panic");
    drop(client);
    assert_eq!((sockets(&near), sockets(&far)), (0, 1));

    // Both are there now. Without what was kept the first would be tried first.
    near.open.store(true, Ordering::SeqCst);
    let mut client = begin();
    let over = client.until(|view| {
        let way = view.way.as_ref();
        way.is_some_and(|way| way.saved == near.origin)
    });
    let over = tokio::time::timeout(PATIENCE, over).await;
    over.expect("in time").expect("the better way");
    assert_eq!((sockets(&near), sockets(&far)), (1, 2));
}

#[tokio::test]
async fn what_is_said_and_a_stop_while_the_connection_is_made_are_kept() {
    let server = StandIn::start().await;
    let held = Arc::new(Hold::default());
    *server.held.lock().expect("a lock") = Some(Arc::clone(&held));
    let mut client = server.client();
    connected(&mut client).await;
    let capabilities = Capabilities {
        engine: true,
        cloud: false,
        pcm16: true,
    };
    let offer = |number| Ask::Offer {
        number,
        capabilities,
    };
    voice(&client, offer(1));
    heard(&mut client).await;

    start(&client, 2, Way::Server);
    for _ in 0..5 {
        sound(&client, 2, 1_600);
    }
    // The recording is known to stream, and its connection is being made.
    tokio::time::timeout(PATIENCE, held.asked.notified())
        .await
        .expect("a ticket was asked for");
    for _ in 0..5 {
        sound(&client, 2, 1_600);
    }
    voice(&client, Ask::Finish { number: 2 });
    // Answered after everything above has been taken.
    voice(&client, offer(3));
    assert_eq!(heard(&mut client).await.0, 3);
    held.release.notify_one();
    loop {
        match heard(&mut client).await {
            (2, Heard::Partial { .. }) => {}
            other => {
                let written = Heard::Transcript("hello world".to_owned());
                assert_eq!(other, (2, written));
                break;
            }
        }
    }
    let seen = server.seen.lock().expect("a lock");
    let samples: usize = seen.frames.iter().map(Vec::len).sum();
    assert_eq!(samples, 10 * 3_200);
}

#[tokio::test]
async fn a_whole_recording_is_sent_again_when_asked_after_a_refusal() {
    let server = StandIn::start().await;
    let mut client = server.client();
    connected(&mut client).await;
    // Taken from the end: the refusal first.
    let answers = [
        (200, json!({"text": "written down"})),
        (
            422,
            json!({"_tag": "CloudSpeechError", "provider": "openrouter", "reason": "rate-limit"}),
        ),
    ];
    server.uploads.lock().expect("a lock").extend(answers);
    start(&client, 7, Way::Cloud(Provider::Openrouter));
    sound(&client, 7, 3_200);
    voice(&client, Ask::Finish { number: 7 });
    let limit = "OpenRouter reached a usage limit. Check the account's quota or try again later.";
    assert_eq!(heard(&mut client).await, (7, failed(limit, true)));
    voice(&client, Ask::Again { number: 7 });
    let written = Heard::Transcript("written down".to_owned());
    assert_eq!(heard(&mut client).await, (7, written));
    let seen = server.seen.lock().expect("a lock");
    let sent: Vec<_> = seen
        .requests
        .iter()
        .filter(|request| request.0.starts_with("POST /api/voice"))
        .collect();
    assert_eq!(
        sent[0].0,
        "POST /api/voice/cloud/openrouter/transcribe?model=openai%2Fwhisper-large-v3-turbo"
    );
    let body = request_body(&[0.25; 3_200], &Options::default(), true);
    assert_eq!(sent.len(), 2);
    assert_eq!(sent[0].2, body);
    assert_eq!(sent[1].2, body);
}

/// A recording that is dropped says nothing any more, whatever it was doing.
#[tokio::test]
async fn the_engine_is_read_and_changed_as_the_web_app_asks() {
    let server = StandIn::start().await;
    let mut client = server.client();
    connected(&mut client).await;
    voice(&client, Ask::Models { number: 1 });
    let (number, listed) = heard(&mut client).await;
    let Heard::Models(Ok(listed)) = listed else {
        panic!("{listed:?}");
    };
    assert_eq!(number, 1);
    assert_eq!(listed.engine.acceleration, "gpu:0");
    assert_eq!(listed.engine.gpu_devices[0].name, "Card");
    assert_eq!(listed.engine.model_unload_timeout, "min_5");
    assert_eq!(listed.engine.model_load_state, None);
    assert!(listed.engine.supports_model_linking && listed.engine.supports_streaming);
    let from = listed.models[0].linked_from.as_deref();
    assert_eq!(from, Some("/models/small.bin"));

    let nowhere = "No speech model was found at that path.".to_owned();
    let changes = [
        (ModelChange::Link, "/models", Ok(())),
        (ModelChange::Link, "/nowhere", Err(nowhere)),
        (ModelChange::Hardware, "cpu", Ok(())),
        (ModelChange::UnloadTimeout, "never", Ok(())),
        (ModelChange::Unload, "", Ok(())),
    ];
    for (number, (change, id, done)) in (2..).zip(changes) {
        let ask = Ask::Model {
            number,
            watched: 1,
            change,
            id: id.to_owned(),
        };
        voice(&client, ask);
        assert_eq!(heard(&mut client).await, (number, Heard::Changed(done)));
        // The list is read again.
        let (watched, listed) = heard(&mut client).await;
        assert!(watched == 1 && matches!(listed, Heard::Models(Ok(_))));
    }
    let seen = server.seen.lock().expect("a lock");
    let posted: Vec<_> = { seen.requests.iter() }
        .filter(|request| request.0.starts_with("POST /api/voice"))
        .map(|request| (&request.0[5..], String::from_utf8_lossy(&request.2)))
        .collect();
    let expected = [
        ("/api/voice/models/link", r#"{"path":"/models"}"#),
        ("/api/voice/models/link", r#"{"path":"/nowhere"}"#),
        ("/api/voice/acceleration", r#"{"acceleration":"cpu"}"#),
        ("/api/voice/model-unload-timeout", r#"{"timeout":"never"}"#),
        ("/api/voice/models/unload", "{}"),
    ];
    let expected: Vec<_> = { expected.into_iter() }
        .map(|(path, body)| (path, body.into()))
        .collect();
    assert_eq!(posted, expected);
}

#[tokio::test]
async fn a_dropped_recording_is_not_sent_and_is_silent() {
    let server = StandIn::start().await;
    let mut client = server.client();
    connected(&mut client).await;
    start(&client, 1, Way::Cloud(Provider::Openai));
    sound(&client, 1, 3_200);
    voice(&client, Ask::Cancel { number: 1 });
    voice(&client, Ask::Finish { number: 1 });
    // Another one that is left alone gets through, so the first had its turn.
    server
        .uploads
        .lock()
        .expect("a lock")
        .push((200, json!({"text": "second"})));
    start(&client, 2, Way::Cloud(Provider::Openai));
    sound(&client, 2, 1_600);
    voice(&client, Ask::Finish { number: 2 });
    let written = Heard::Transcript("second".to_owned());
    assert_eq!(heard(&mut client).await, (2, written));
    let seen = server.seen.lock().expect("a lock");
    let uploads = seen
        .requests
        .iter()
        .filter(|request| request.0.starts_with("POST /api/voice"));
    assert_eq!(uploads.count(), 1);
}

#[test]
fn one_choice_of_where_sound_goes_holds_for_all_servers_and_the_earlier_ones_until_then() {
    let folder = tempfile_folder("voice-choice");
    let store = Store::new(folder.clone());
    assert_eq!(store.voice_chosen("one"), (Chosen::Nothing, None));
    assert!(!store.has_voice_choice());
    // As versions before wrote it, for each server by itself.
    std::fs::create_dir_all(&folder).expect("a folder");
    let earlier = r#"{"one":{"way":"cloud","provider":"openai"},"two":null}"#;
    std::fs::write(folder.join("voice.json"), earlier).expect("written");
    let openai = Chosen::Way(Way::Cloud(Provider::Openai));
    assert_eq!(store.voice_chosen("one"), (openai, None));
    assert_eq!(store.voice_chosen("two"), (Chosen::Off, None));
    assert_eq!(store.voice_chosen("three"), (Chosen::Nothing, None));
    assert_eq!(store.voice_destination(), None);
    assert!(store.has_voice_choice());
    let xai = Way::Cloud(Provider::Xai);
    for way in [xai, Way::Server] {
        let at = Destination::Server {
            environment: "two".to_owned(),
            way,
        };
        store.keep_voice_destination(&at).expect("written");
        let again = Store::new(folder.clone());
        assert_eq!(again.voice_destination(), Some(at));
        assert_eq!(again.voice_chosen("two"), (Chosen::Way(way), None));
        let away = (Chosen::Way(way), Some("two".to_owned()));
        assert_eq!(again.voice_chosen("one"), away);
    }
    let kept = store.keep_voice_destination(&Destination::Off);
    kept.expect("written");
    assert_eq!(store.voice_chosen("one"), (Chosen::Off, None));
    // Of a later version, or broken: nothing goes anywhere, also not where it went before.
    let later = r#"{"environment":"two","way":"cloud","provider":"new"}"#;
    std::fs::write(folder.join("voice-destination.json"), later).expect("written");
    assert_eq!(store.voice_chosen("one"), (Chosen::Off, None));
    std::fs::remove_dir_all(folder).expect("removed");
}

fn tempfile_folder(name: &str) -> std::path::PathBuf {
    let folder = std::env::temp_dir().join(format!("talia-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    folder
}

#[test]
fn the_model_browser_lists_and_recommends_as_the_web_app_does() {
    use talia_native_client::dictation::Model;
    use talia_native_client::dictation::browser::{self, Query, Role, Sort, Tier};

    let text = include_str!("../upstream/expected/speech_browser.json");
    let expected: Value = serde_json::from_str(text).expect("JSON");
    let models: Vec<Model> = serde_json::from_value(expected["models"].clone()).expect("models");
    let strings =
        |value: &Value| -> Vec<String> { serde_json::from_value(value.clone()).expect("strings") };
    let tier = |value: &Value| match value.as_str() {
        Some("cpu") => Some(Tier::Cpu),
        Some("accelerated") => Some(Tier::Accelerated),
        _ => None,
    };
    let mut wrong = Vec::new();
    for case in expected["recommended"].as_array().expect("cases") {
        let roles = browser::recommend(&models, &strings(&case["languages"]), tier(&case["tier"]));
        let roles: Vec<(String, &str)> = { roles.into_iter() }
            .map(|(id, role)| match role {
                Role::Recommended => (id, "recommended"),
                Role::Faster => (id, "faster"),
                Role::Accurate => (id, "accurate"),
            })
            .collect();
        if json!(roles) != case["roles"] {
            wrong.push(format!("{case}: {roles:?}"));
        }
    }
    for case in expected["setups"].as_array().expect("cases") {
        let selected = case["selectedModelId"].as_str().expect("an id");
        let intent = case["intent"].as_str().expect("a language");
        let preferred = strings(&case["preferred"]);
        let tier = tier(&case["benchmarkTier"]);
        let setup = browser::choose_setup(&models, selected, intent, &preferred, tier);
        if json!(setup.map(|model| &model.id)) != case["id"] {
            wrong.push(format!("{case}: {:?}", setup.map(|model| &model.id)));
        }
    }
    for case in expected["filters"].as_array().expect("cases") {
        let languages = strings(&case["languages"]);
        let sort = match case["sort"].as_str() {
            Some("size") => Sort::Size,
            Some("accuracy") => Sort::Accuracy,
            Some("speed") => Sort::Speed,
            _ => Sort::Recommended,
        };
        let query = Query {
            search: case["search"].as_str().expect("a search"),
            languages: &languages,
            downloaded_only: case["downloadedOnly"] == true,
            sort,
            tier: tier(&case["tier"]),
        };
        let ids: Vec<&str> = { browser::filtered(&models, &query).into_iter() }
            .map(|model| model.id.as_str())
            .collect();
        if json!(ids) != case["ids"] {
            wrong.push(format!("{case}\n  here: {ids:?}"));
        }
    }
    for case in expected["orders"].as_array().expect("cases") {
        let preferred = strings(&case["preferred"]);
        let ordered = browser::order_languages(&strings(&case["languages"]), &preferred);
        if json!(ordered) != case["ordered"] {
            wrong.push(format!("order {preferred:?}: {ordered:?}"));
        }
    }
    for case in expected["decimals"].as_array().expect("cases") {
        let written = browser::decimal(case[0].as_f64().expect("a number"));
        if json!(written) != case[1] {
            wrong.push(format!("{case}: {written}"));
        }
    }
    assert!(models.len() > 50);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
