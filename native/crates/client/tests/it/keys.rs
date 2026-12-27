//! The token goes to the server it came from and to nothing else that answers at its address.

use futures_util::StreamExt as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use talia_native_client::access::Ask as Access;
use talia_native_client::attached::Source;
use talia_native_client::browser::Watch;
use talia_native_client::browser_files::Job;
use talia_native_client::connection::State;
use talia_native_client::devices::Platform;
use talia_native_client::devices::hub::Follow as Hub;
use talia_native_client::devices::input::Protocol;
use talia_native_client::devices::screen::Screen;
use talia_native_client::dictation::{Ask as Voice, Capabilities, Failure, Heard, Options, Way};
use talia_native_client::media_relay::Played;
use talia_native_client::read_aloud::{Ask as Reading, Heard as Read, Provider, Settings};
use talia_native_client::{Action, Client, Event, NOT_CONNECTED, Session};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

const TOKEN: &str = "made-up-token-of-a-test";
/// How many bytes a long recording has.
const LONG: usize = 24 * 1024 * 1024;

/// What answers at the saved address: the server the session is of, on the connections it took
/// before `moved`, and another one on every later connection.
#[derive(Default)]
struct Address {
    moved: AtomicBool,
    /// Every request as it came, with its body, and whether its connection was a later one.
    heard: Mutex<Vec<(bool, String)>>,
    /// The connections of before, which closing the move may end.
    open: Mutex<JoinSet<()>>,
}

impl Address {
    async fn serve(self: Arc<Self>, listener: TcpListener) {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            let later = self.moved.load(Ordering::SeqCst);
            let answering = Arc::clone(&self).answer(stream, later);
            if later {
                tokio::spawn(answering);
            } else {
                self.open.lock().expect("open").spawn(answering);
            }
        }
    }

    /// One request after the other, as a server that keeps its connections.
    async fn answer(self: Arc<Self>, mut stream: TcpStream, later: bool) {
        loop {
            let mut request = Vec::new();
            let mut part = [0; 4096];
            loop {
                let Ok(read @ 1..) = stream.read(&mut part).await else {
                    return;
                };
                request.extend_from_slice(&part[..read]);
                let text = String::from_utf8_lossy(&request).to_ascii_lowercase();
                let Some((head, body)) = text.split_once("\r\n\r\n") else {
                    continue;
                };
                let length = header(head, "content-length:").and_then(|it| it.parse().ok());
                if body.len() >= length.unwrap_or(0) {
                    break;
                }
            }
            let request = String::from_utf8_lossy(&request).into_owned();
            let text = request.to_ascii_lowercase();
            self.heard
                .lock()
                .expect("heard")
                .push((later, text.clone()));
            // As it was sent: the key is answered with what is made of it.
            let key = request.lines().find_map(|line| {
                let (name, value) = line.split_once(": ")?;
                name.eq_ignore_ascii_case("sec-websocket-key")
                    .then(|| value.to_owned())
            });
            if let Some(key) = key {
                let answer = format!(
                    "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
                     Connection: Upgrade\r\nSec-WebSocket-Accept: {}\r\n\r\n",
                    derive_accept_key(key.as_bytes())
                );
                if stream.write_all(answer.as_bytes()).await.is_ok() {
                    let socket = WebSocketStream::from_raw_socket(stream, Role::Server, None).await;
                    socket.for_each(|_| async {}).await;
                }
                return;
            }
            if text.starts_with("get /api/assets/signed/run.mp4 ") {
                if stream.write_all(&ranged(&text, 1000)).await.is_err() {
                    return;
                }
                continue;
            }
            if text.starts_with("get /api/assets/signed/long.mp4 ") {
                if stream.write_all(&ranged(&text, LONG)).await.is_err() {
                    return;
                }
                continue;
            }
            if text.starts_with("get /api/assets/page/") {
                let named = text.split(' ').nth(1).unwrap_or_default();
                let answer = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nSet-Cookie: secret=1\r\n\
                     Content-Security-Policy: sandbox\r\nContent-Length: {}\r\n\r\n{named}",
                    named.len()
                );
                if stream.write_all(answer.as_bytes()).await.is_err() {
                    return;
                }
                continue;
            }
            let body = if text.starts_with("get /.well-known/t3/environment ") {
                let id = if later { "another" } else { "mine" };
                format!(
                    r#"{{"environmentId":"{id}","label":"A box","orchestrationProtocolVersion":2}}"#
                )
            } else {
                "{}".to_owned()
            };
            let answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\n\r\n{body}",
                body.len()
            );
            if stream.write_all(answer.as_bytes()).await.is_err() {
                return;
            }
        }
    }

    /// Asserts that the later connections were asked which server they reach, and nothing else.
    fn given_nothing(&self) {
        let heard = self.heard.lock().expect("heard");
        let later: Vec<&String> = heard
            .iter()
            .filter(|(later, _)| *later)
            .map(|(_, request)| request)
            .collect();
        assert!(!later.is_empty(), "it was asked");
        let given: Vec<&&String> = later
            .iter()
            .filter(|request| {
                request.contains(TOKEN)
                    || request.contains("authorization:")
                    || request.contains("wsticket")
                    || request.contains("of the person")
                    || !request.starts_with("get /.well-known/t3/environment ")
            })
            .collect();
        assert!(given.is_empty(), "{given:#?}");
    }
}

/// A file of `size` bytes that count, of which a part is given as it was asked for.
fn ranged(request: &str, size: usize) -> Vec<u8> {
    let asked = header(request, "range: bytes=").expect("a range");
    let (first, last) = asked.split_once('-').expect("a range");
    let first: usize = first.parse().expect("a number");
    let last = last.parse().unwrap_or(size - 1).min(size - 1);
    let head = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Type: application/octet-stream\r\n\
         Content-Range: bytes {first}-{last}/{size}\r\nAccept-Ranges: bytes\r\n\
         Set-Cookie: secret=1\r\nContent-Length: {}\r\n\r\n",
        last + 1 - first
    );
    let body = (first..=last).map(|at| u8::try_from(at % 251).expect("small"));
    head.into_bytes().into_iter().chain(body).collect()
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines()
        .find_map(|line| line.strip_prefix(name))
        .map(str::trim)
}

/// Everything beside the client's connection that asks the server with the session's help, or
/// sends it something of the person's. A new one belongs in this list.
fn everything(client: &Client, file: &std::path::Path, from: u64) {
    let paint: talia_native_client::browser::Paint = Arc::new(|_| None);
    client.act(Action::Watch {
        number: from,
        watch: Watch {
            path: "/api/preview-stream/ws?tab=one".to_owned(),
            paint,
        },
    });
    client.act(Action::Screen {
        number: from + 1,
        screen: Screen {
            platform: Platform::Android,
            protocol: Protocol::Emu,
            avcc: Some("/api/device-hub/x/stream.avcc".to_owned()),
            stream: Some("/api/device-hub/x/stream.mjpeg".to_owned()),
            shot: "/api/device-hub/x/screenshot".to_owned(),
            input: "/api/device-hub/x/ws".to_owned(),
            paint: Arc::new(|_, _| None),
            draw: Arc::new(|width, height, _, _| (width, height)),
        },
    });
    client.act(Action::DeviceHub {
        number: from + 2,
        follow: Hub::Events("/api/device-hub/x/events".to_owned()),
    });
    client.act(Action::DeviceHub {
        number: from + 3,
        follow: Hub::Poll("/api/device-hub/x/tree".to_owned()),
    });
    for (number, source) in [
        (from + 4, Source::Own("/api/auth/session".to_owned())),
        (from + 5, Source::Path("/api/attachments/signed".to_owned())),
        (
            from + 15,
            Source::Played("/api/assets/s/run.mp4".to_owned()),
        ),
        (
            from + 16,
            Source::Shown {
                path: "/api/assets/s/index.html".to_owned(),
                at: None,
            },
        ),
    ] {
        client.act(Action::Fetch {
            number,
            source,
            decode: |_| None,
        });
    }
    client.act(Action::Upload {
        number: from + 6,
        path: "/api/attachments/upload/signed".to_owned(),
        mime: "image/png",
        bytes: vec![1, 2, 3].into(),
    });
    for (number, ask) in [
        (from + 7, Access::Session),
        (from + 8, Access::RevokeOthers),
    ] {
        client.act(Action::Access { number, ask });
    }
    client.act(Action::BrowserFile {
        number: from + 9,
        job: Job::Upload {
            path: "/api/preview-stream/upload?tab=one".to_owned(),
            files: vec![file.to_owned()],
        },
    });
    client.act(Action::BrowserFile {
        number: from + 10,
        job: Job::Download {
            path: "/api/preview-stream/download?tab=one".to_owned(),
            folder: file.parent().expect("a folder").to_owned(),
            name: "got".to_owned(),
        },
    });
    client.act(Action::BrowserFile {
        number: from + 17,
        job: Job::Served {
            path: "/api/assets/s/run.mp4".to_owned(),
            folder: file.parent().expect("a folder").to_owned(),
            name: "run.mp4".to_owned(),
        },
    });
    client.act(Action::Voice(Voice::Offer {
        number: from + 11,
        capabilities: Capabilities {
            engine: true,
            cloud: true,
            pcm16: true,
        },
    }));
    let number = from + 12;
    client.act(Action::Voice(Voice::Start {
        number,
        way: Way::Server,
        options: Options {
            language: String::new(),
            words: Vec::new(),
            hints: Vec::new(),
            ..Options::default()
        },
        pcm16: true,
    }));
    client.act(Action::Voice(Voice::Audio {
        number,
        samples: vec![0.25; 1600].into(),
    }));
    client.act(Action::Voice(Voice::Finish { number }));
    client.act(Action::ReadAloud(Reading::Catalog {
        number: from + 13,
        provider: Provider::Xai,
    }));
    client.act(Action::ReadAloud(Reading::Make {
        number: from + 14,
        settings: Settings {
            provider: Provider::Xai,
            ..Settings::default()
        },
        text: "of an answer".to_owned(),
    }));
}

const ANOTHER: &str = "Another server answers at this address now.";

/// The client is connected to the server, and the address then reaches another one with every new
/// connection. With `noticed` the client's own connection ends too; without, the client still
/// takes itself to be connected.
async fn another_server_answers(noticed: bool) {
    let words = if noticed { NOT_CONNECTED } else { ANOTHER };
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let origin = format!("http://{}", listener.local_addr().expect("a port"));
    let address = Arc::new(Address::default());
    let _serving = tokio::spawn(Arc::clone(&address).serve(listener));
    let folder = tempfile::tempdir().expect("a folder");
    let file = folder.path().join("a.txt");
    std::fs::write(&file, "of the person").expect("a file");

    let mut client = Client::start(
        Session {
            origin,
            environment_id: "mine".to_owned(),
            label: "A box".to_owned(),
            token: TOKEN.into(),
        },
        || {},
    )
    .expect("a thread");
    let connected =
        |view: &talia_native_client::View| matches!(view.connection, State::Connected { .. });
    client.until(connected).await.expect("connected");

    address.moved.store(true, Ordering::SeqCst);
    if noticed {
        address.open.lock().expect("open").abort_all();
        client
            .until(|view| !connected(view))
            .await
            .expect("noticed");
    }
    everything(&client, &file, 200);
    // Real time: the client has a thread and a clock of its own. Long enough for a socket to have
    // been opened again a few times.
    tokio::time::sleep(Duration::from_secs(4)).await;

    // Each request was answered with words, and the recording is kept.
    let events: Vec<Event> = std::iter::from_fn(|| client.event()).collect();
    let refused = |number| {
        events.iter().any(|event| match event {
            Event::Answered {
                number: of,
                answer: Err(refusal),
            } => *of == number && refusal.text == words,
            Event::Access {
                number: of,
                answer: Err(refusal),
            } => *of == number && refusal.text == words,
            Event::Fetched {
                number: of,
                file: Err(refusal),
            } => *of == number && refusal.text == words,
            _ => false,
        })
    };
    for number in (204..=210).chain([215, 217]) {
        assert!(refused(number), "{number}: {events:?}");
    }
    let kept = Heard::Failed(Failure {
        message: words.to_owned(),
        again: true,
    });
    assert!(
        events.contains(&Event::Voice {
            number: 212,
            heard: kept
        }),
        "{events:?}"
    );
    for number in [213, 214] {
        let said = events.iter().any(|event| match event {
            Event::ReadAloud {
                number: of,
                heard: Read::Catalog(Err(why)) | Read::Recording(Err(why)),
            } => *of == number && why == words,
            _ => false,
        });
        assert!(said, "{number}: {events:?}");
    }
    address.given_nothing();
}

#[tokio::test]
async fn another_server_at_the_address_is_given_nothing_of_the_session() {
    another_server_answers(true).await;
}

#[tokio::test]
async fn a_server_that_is_another_on_every_later_connection_never_sees_the_token_or_a_file() {
    another_server_answers(false).await;
}

/// What the system's player would get at `path` of the relay's address: the head and the body.
async fn play(at: &str, path: &str, range: &str) -> (String, Vec<u8>) {
    let mut stream = TcpStream::connect(at).await.expect("a relay");
    let asked = format!(
        "GET {path} HTTP/1.1\r\nHost: {at}\r\nRange: bytes={range}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(asked.as_bytes()).await.expect("asked");
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).await.expect("an answer");
    let end = { answer.windows(4) }.position(|four| four == b"\r\n\r\n");
    let body = answer.split_off(end.expect("a head") + 4);
    let head = String::from_utf8(answer).expect("words");
    (head.to_ascii_lowercase(), body)
}

#[tokio::test]
async fn the_systems_player_gets_the_parts_it_asks_for_and_nothing_of_another_server() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let origin = format!("http://{}", listener.local_addr().expect("a port"));
    let address = Arc::new(Address::default());
    let _serving = tokio::spawn(Arc::clone(&address).serve(listener));
    let mut client = Client::start(
        Session {
            origin,
            environment_id: "mine".to_owned(),
            label: "A box".to_owned(),
            token: TOKEN.into(),
        },
        || {},
    )
    .expect("a thread");
    let connected = client.until(|view| matches!(view.connection, State::Connected { .. }));
    connected.await.expect("connected");
    client.act(Action::Fetch {
        number: 1,
        source: Source::Played("/api/assets/signed/run.mp4".to_owned()),
        decode: |_| None,
    });
    let mut played = None;
    for _ in 0..200 {
        if let Some(Event::Fetched { file, .. }) = client.event() {
            let bytes = file.expect("an address").bytes;
            played = Some(Played::read(&bytes).expect("an address"));
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let played = played.expect("an answer");
    assert_eq!(played.size, Some(1000));
    let (at, path) = { played.address.strip_prefix("http://") }
        .and_then(|rest| rest.split_once('/'))
        .expect("an address");
    let path = format!("/{path}");
    assert!(
        at.starts_with("127.0.0.1:") && path.ends_with(".mp4"),
        "{at}{path}"
    );
    assert!(!path.contains("signed"), "{path}");

    let (head, body) = play(at, &path, "100-109").await;
    assert!(head.starts_with("http/1.1 206 "), "{head}");
    assert!(head.contains("content-range: bytes 100-109/1000"), "{head}");
    assert!(head.contains("content-type: video/mp4"), "{head}");
    assert!(!head.contains("cookie"), "{head}");
    assert_eq!(body, (100..110).collect::<Vec<u8>>());
    let (_, rest) = play(at, &path, "990-").await;
    assert_eq!(rest.len(), 10);

    let (head, body) = play(at, "/0123456789abcdef0123456789abcdef/file.mp4", "0-9").await;
    assert!(
        head.starts_with("http/1.1 404 ") && body.is_empty(),
        "{head}"
    );

    address.moved.store(true, Ordering::SeqCst);
    address.open.lock().expect("open").abort_all();
    // Real time, as above: until the other server was asked who it is.
    tokio::time::sleep(Duration::from_secs(4)).await;
    let (head, body) = play(at, &path, "0-9").await;
    assert!(
        head.starts_with("http/1.1 502 ") && body.is_empty(),
        "{head}"
    );
    address.given_nothing();
}

/// What comes until nothing more does for a while. Real time, as above.
async fn read_on(stream: &mut TcpStream) -> usize {
    let mut part = vec![0; 64 * 1024];
    let mut all = 0;
    while let Ok(Ok(read @ 1..)) =
        tokio::time::timeout(Duration::from_millis(700), stream.read(&mut part)).await
    {
        all += read;
    }
    all
}

#[tokio::test]
async fn a_player_that_stands_still_does_not_get_the_rest_until_it_plays() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let origin = format!("http://{}", listener.local_addr().expect("a port"));
    let _serving = tokio::spawn(Arc::new(Address::default()).serve(listener));
    let mut client = Client::start(
        Session {
            origin,
            environment_id: "mine".to_owned(),
            label: "A box".to_owned(),
            token: TOKEN.into(),
        },
        || {},
    )
    .expect("a client");
    let connected = client.until(|view| matches!(view.connection, State::Connected { .. }));
    connected.await.expect("connected");
    let fetch = |client: &Client, number, source| {
        client.act(Action::Fetch {
            number,
            source,
            decode: |_| None,
        });
    };
    let path = "/api/assets/signed/long.mp4".to_owned();
    fetch(&client, 1, Source::Played(path));
    let played = loop {
        if let Some(Event::Fetched { number: 1, file }) = client.next_event().await {
            break Played::read(&file.expect("an address").bytes).expect("an address");
        }
    };
    let hold = |client: &Client, held| {
        let address = played.address.clone();
        fetch(client, 2, Source::Hold { address, held });
    };
    let (at, path) = { played.address.strip_prefix("http://") }
        .and_then(|rest| rest.split_once('/'))
        .expect("an address");

    hold(&client, true);
    while !matches!(
        client.next_event().await,
        Some(Event::Fetched { number: 2, .. })
    ) {}
    let mut stream = TcpStream::connect(at).await.expect("a relay");
    let asked = format!(
        "GET /{path} HTTP/1.1\r\nHost: {at}\r\nRange: bytes=0-\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(asked.as_bytes()).await.expect("asked");
    let first = read_on(&mut stream).await;
    let megabyte = 1024 * 1024;
    assert!((megabyte..3 * megabyte).contains(&first), "{first}");

    // It is let go and held back again at once: the last word counts.
    hold(&client, false);
    hold(&client, true);
    hold(&client, false);
    let rest = read_on(&mut stream).await;
    assert!(first + rest > LONG, "{first} and {rest}");
}

#[tokio::test]
async fn the_web_engine_gets_a_page_with_its_folder_and_nothing_else_of_the_server() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let origin = format!("http://{}", listener.local_addr().expect("a port"));
    let address = Arc::new(Address::default());
    let _serving = tokio::spawn(Arc::clone(&address).serve(listener));
    let mut client = Client::start(
        Session {
            origin,
            environment_id: "mine".to_owned(),
            label: "A box".to_owned(),
            token: TOKEN.into(),
        },
        || {},
    )
    .expect("a thread");
    let connected = client.until(|view| matches!(view.connection, State::Connected { .. }));
    connected.await.expect("connected");
    let mut places = Vec::new();
    // After a change the engine goes on at the same address, with the server's new path behind it.
    for (number, token) in [(1, "before"), (2, "page")] {
        client.act(Action::Fetch {
            number,
            source: Source::Shown {
                path: format!("/api/assets/{token}/index.html"),
                at: places.last().cloned(),
            },
            decode: |_| None,
        });
        for _ in 0..200 {
            if let Some(Event::Fetched { file, .. }) = client.event() {
                let bytes = file.expect("an address").bytes;
                places.push(Played::read(&bytes).expect("an address").address);
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }
    assert_eq!(places.len(), 2);
    assert_eq!(places[0], places[1]);
    let (at, path) = { places[0].strip_prefix("http://") }
        .and_then(|rest| rest.split_once('/'))
        .expect("an address");
    let folder = path.strip_suffix("/index.html").expect("the page's name");
    for (asked, got) in [
        ("index.html", "/api/assets/page/index.html"),
        ("css/a%20b.css?v=1", "/api/assets/page/css/a%20b.css"),
        ("css/../b.js", "/api/assets/page/b.js"),
    ] {
        let (head, body) = play(at, &format!("/{folder}/{asked}"), "0-").await;
        assert!(head.starts_with("http/1.1 200 "), "{asked}: {head}");
        assert!(head.contains("content-type: text/html"), "{head}");
        assert!(head.contains("referrer-policy: same-origin"), "{head}");
        assert!(
            !head.contains("cookie") && !head.contains("sandbox"),
            "{head}"
        );
        assert_eq!(String::from_utf8_lossy(&body), got);
    }
    for asked in [
        "../signed/run.mp4",
        "%2e%2e/signed/run.mp4",
        "a/../../signed/run.mp4",
        "/another.example/x",
        "..%5csigned/run.mp4",
        "css/%2E%2e%2Fb.js",
    ] {
        let (head, _) = play(at, &format!("/{folder}/{asked}"), "0-").await;
        assert!(head.starts_with("http/1.1 404 "), "{asked}: {head}");
    }
    let heard = address.heard.lock().expect("heard");
    let pages = { heard.iter() }.filter(|(_, request)| request.contains("/api/assets/"));
    for (_, request) in pages {
        assert!(!request.contains(TOKEN), "{request}");
    }
}

#[tokio::test]
async fn the_web_engine_gets_an_app_as_no_one_and_nothing_beside_it() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let origin = format!("http://{}", listener.local_addr().expect("a port"));
    let address = Arc::new(Address::default());
    let _serving = tokio::spawn(Arc::clone(&address).serve(listener));
    let mut client = Client::start(
        Session {
            origin,
            environment_id: "mine".to_owned(),
            label: "A box".to_owned(),
            token: TOKEN.into(),
        },
        || {},
    )
    .expect("a thread");
    let connected = client.until(|view| matches!(view.connection, State::Connected { .. }));
    connected.await.expect("connected");
    client.act(Action::Fetch {
        number: 1,
        source: Source::App("/api/assets/page/index.html".to_owned()),
        decode: |_| None,
    });
    let mut place = None;
    for _ in 0..200 {
        if let Some(Event::Fetched { file, .. }) = client.event() {
            let bytes = file.expect("an address").bytes;
            place = Some(Played::read(&bytes).expect("an address").address);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let place = place.expect("an address");
    let (at, path) = { place.strip_prefix("http://") }
        .and_then(|rest| rest.split_once('/'))
        .expect("an address");
    let (head, body) = play(at, &format!("/{path}"), "0-").await;
    assert!(head.starts_with("http/1.1 200 "), "{head}");
    for told in [
        "content-security-policy: sandbox allow-scripts allow-forms\r\n",
        "cache-control: no-store",
        "x-content-type-options: nosniff",
        "referrer-policy: no-referrer",
    ] {
        assert!(head.contains(told), "{told}: {head}");
    }
    assert_eq!(
        String::from_utf8_lossy(&body),
        "/api/assets/page/index.html"
    );
    let folder = path.strip_suffix("/app.html").expect("the app's name");
    for asked in ["index.html", "b.js", "app.html/b.js", ""] {
        let (head, _) = play(at, &format!("/{folder}/{asked}"), "0-").await;
        assert!(head.starts_with("http/1.1 404 "), "{asked}: {head}");
    }
}

#[tokio::test]
async fn a_file_of_a_message_is_saved_as_the_server_has_it_without_the_token() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let origin = format!("http://{}", listener.local_addr().expect("a port"));
    let address = Arc::new(Address::default());
    let _serving = tokio::spawn(Arc::clone(&address).serve(listener));
    let mut client = Client::start(
        Session {
            origin,
            environment_id: "mine".to_owned(),
            label: "A box".to_owned(),
            token: TOKEN.into(),
        },
        || {},
    )
    .expect("a thread");
    let connected = client.until(|view| matches!(view.connection, State::Connected { .. }));
    connected.await.expect("connected");
    let folder = tempfile::tempdir().expect("a folder");
    let old = folder.path().join("the run.mp4");
    std::fs::write(&old, "of the person").expect("a file");
    let path = "/api/assets/page/run.mp4";
    client.act(Action::BrowserFile {
        number: 1,
        job: Job::Served {
            path: path.to_owned(),
            folder: folder.path().to_owned(),
            name: "the run.mp4".to_owned(),
        },
    });
    let mut saved = None;
    for _ in 0..200 {
        if let Some(Event::Answered { answer, .. }) = client.event() {
            saved = Some(answer.expect("a file")["path"].clone());
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let new = folder.path().join("the run (1).mp4");
    assert_eq!(saved, Some(new.to_string_lossy().into()));
    // The stand-in sends the path it was asked for.
    assert_eq!(std::fs::read_to_string(new).expect("a file"), path);
    assert_eq!(
        std::fs::read_to_string(old).expect("a file"),
        "of the person"
    );
    let heard = address.heard.lock().expect("heard");
    let asked = { heard.iter() }.find(|(_, asked)| asked.contains(path));
    let (_, asked) = asked.expect("it was asked");
    assert!(!asked.contains(TOKEN), "{asked}");
}
