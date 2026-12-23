//! The token goes to the server it came from and to nothing else that answers at its address.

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

const TOKEN: &str = "made-up-token-of-a-test";

/// What answers at the saved address: the server the session is of, or later another one.
#[derive(Default)]
struct Address {
    moved: AtomicBool,
    /// Every request as it came, and whether that was after the move.
    heard: Mutex<Vec<(bool, String)>>,
    /// The sockets that are held open. The move closes them.
    open: Mutex<JoinSet<()>>,
}

impl Address {
    async fn serve(self: Arc<Self>, listener: TcpListener) {
        loop {
            let Ok((stream, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(Arc::clone(&self).answer(stream));
        }
    }

    async fn answer(self: Arc<Self>, mut stream: TcpStream) {
        let mut request = Vec::new();
        let mut part = [0; 4096];
        loop {
            let Ok(read @ 1..) = stream.peek(&mut part).await else {
                return;
            };
            if part[..read].windows(4).any(|four| four == b"\r\n\r\n") || read == part.len() {
                break;
            }
            tokio::task::yield_now().await;
        }
        let head = String::from_utf8_lossy(&part).to_ascii_lowercase();
        let moved = self.moved.load(Ordering::SeqCst);
        if head.contains("upgrade: websocket") {
            let heard = head.trim_end_matches('\0').to_owned();
            self.heard.lock().expect("heard").push((moved, heard));
            if !moved {
                self.open.lock().expect("open").spawn(async move {
                    let Ok(mut socket) = tokio_tungstenite::accept_async(stream).await else {
                        return;
                    };
                    while futures_util::StreamExt::next(&mut socket).await.is_some() {}
                });
            }
            return;
        }
        // The body too: it may be a recording.
        loop {
            let Ok(read) = stream.read(&mut part).await else {
                return;
            };
            request.extend_from_slice(&part[..read]);
            let text = String::from_utf8_lossy(&request).to_ascii_lowercase();
            let Some((head, body)) = text.split_once("\r\n\r\n") else {
                if read == 0 {
                    return;
                }
                continue;
            };
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|length| length.trim().parse::<usize>().ok());
            if read == 0 || body.len() >= length.unwrap_or(0) {
                break;
            }
        }
        let text = String::from_utf8_lossy(&request).to_ascii_lowercase();
        self.heard
            .lock()
            .expect("heard")
            .push((moved, text.clone()));
        let body = if text.starts_with("get /.well-known/t3/environment ") {
            let id = if moved { "another" } else { "mine" };
            format!(
                r#"{{"environmentId":"{id}","label":"A box","orchestrationProtocolVersion":2}}"#
            )
        } else {
            "{}".to_owned()
        };
        let answer = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
             Connection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(answer.as_bytes()).await;
    }

    fn after_the_move(&self) -> Vec<String> {
        let heard = self.heard.lock().expect("heard");
        heard
            .iter()
            .filter(|(moved, _)| *moved)
            .map(|(_, request)| request.clone())
            .collect()
    }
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
            words: Vec::new(),
            hints: Vec::new(),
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

#[tokio::test]
async fn another_server_at_the_address_is_given_nothing_of_the_session() {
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
            token: TOKEN.to_owned(),
        },
        || {},
    )
    .expect("a thread");
    let connected =
        |view: &talia_native_client::View| matches!(view.connection, State::Connected { .. });
    client.until(connected).await.expect("connected");
    // What runs when the laptop leaves this network.
    everything(&client, &file, 100);
    // Real time: the client has a thread and a clock of its own.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let before = address.heard.lock().expect("heard").len();
    assert!(before > 5, "the calls were made: {before}");

    address.moved.store(true, Ordering::SeqCst);
    address.open.lock().expect("open").abort_all();
    client
        .until(|view| !connected(view))
        .await
        .expect("noticed");
    // And what is asked for while another server answers.
    everything(&client, &file, 200);
    // Long enough for a socket to have been opened again a few times.
    tokio::time::sleep(Duration::from_secs(4)).await;

    // Each request was answered with words, and the recording is kept.
    let events: Vec<Event> = std::iter::from_fn(|| client.event()).collect();
    let refused = |number| {
        events.iter().any(|event| match event {
            Event::Answered {
                number: of,
                answer: Err(refusal),
            } => *of == number && refusal.text == NOT_CONNECTED,
            Event::Access {
                number: of,
                answer: Err(refusal),
            } => *of == number && refusal.text == NOT_CONNECTED,
            Event::Fetched {
                number: of,
                file: Err(refusal),
            } => *of == number && refusal.text == NOT_CONNECTED,
            _ => false,
        })
    };
    for number in 204..=210 {
        assert!(refused(number), "{number}: {events:?}");
    }
    let kept = Heard::Failed(Failure {
        message: NOT_CONNECTED.to_owned(),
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
            } => *of == number && why == NOT_CONNECTED,
            _ => false,
        });
        assert!(said, "{number}: {events:?}");
    }

    let after = address.after_the_move();
    let given: Vec<&String> = after
        .iter()
        .filter(|request| {
            request.contains(TOKEN)
                || request.contains("authorization:")
                || !request.starts_with("get /.well-known/t3/environment ")
        })
        .collect();
    assert!(given.is_empty(), "{given:#?}");
}
