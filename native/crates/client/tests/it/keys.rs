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
use talia_native_client::read_aloud::{Ask as Reading, Heard as Read, Provider, Settings};
use talia_native_client::{Action, Client, Event, NOT_CONNECTED, Session};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

const TOKEN: &str = "made-up-token-of-a-test";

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
    for number in 204..=210 {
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
