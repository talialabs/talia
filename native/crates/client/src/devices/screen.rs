//! One device's screen and input, beside the RPC socket, over the server's device hub proxy with the
//! same session. The input socket is one of [`crate::browser::stream`].
//!
//! The pictures are the hub's MJPEG stream where it has one (iOS simulators), which sends a part only
//! when the screen changes. Elsewhere the hub only has video that this app cannot decode, so the
//! screenshot call is repeated while the screen is shown. Either way a picture like the one before
//! is not painted again.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use http_body_util::{BodyExt as _, Empty, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::{Method, Request, Response, StatusCode, header};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};

use super::input::{self, Protocol, Screen as Config};
use super::{HostKind, Platform, Target, component};
use crate::browser::stream::{self, Framing, LEASE_ENDED, REFUSED, Seen, Watch};
use crate::store::Session;
use crate::transport::{self, Trust};

/// A message that begins with this asks for a screenshot in the file named after it; every other one
/// goes to the device.
pub const SAVE: &str = "\0save:";
/// The window went behind others: no screenshots are taken until [`BACK`].
pub const AWAY: &str = "\0away";
pub const BACK: &str = "\0back";

const LARGEST_PICTURE: usize = 32 * 1024 * 1024;
const SHOT_PATIENCE: Duration = Duration::from_secs(20);
/// Without a picture for this long, the way of getting them is given up.
const FIRST_PICTURE: Duration = Duration::from_secs(15);
/// Between two screenshots: after one that differs, and at most.
const SOON: Duration = Duration::from_millis(250);
const RARELY: Duration = Duration::from_secs(1);
/// After input, for the device to show it.
const SETTLE: Duration = Duration::from_millis(150);
const RETRY: Duration = Duration::from_secs(1);
/// serve-sim's messages to the viewer.
const SCREEN_CONFIG: u64 = 0x82;
const INPUT_ADMITTED: u64 = 0x83;

/// Draws a picture (JPEG or PNG), turned clockwise by so many degrees, where the window shows it,
/// and returns its size as shown.
pub type Paint = Arc<dyn Fn(&[u8], u16) -> Option<(u32, u32)> + Send + Sync>;

/// What is to be watched: paths with their queries.
#[derive(Clone)]
pub struct Screen {
    pub platform: Platform,
    pub protocol: Protocol,
    /// The MJPEG stream, where there is one.
    pub stream: Option<String>,
    pub shot: String,
    pub input: String,
    pub paint: Paint,
}

impl Screen {
    /// The paths of a device below the server's device hub proxy, as the web app asks for them.
    #[must_use]
    pub fn of(target: &Target, platform: Platform, kind: HostKind, paint: Paint) -> Self {
        let pool = kind == HostKind::Simlock;
        let protocol = if platform == Platform::Ios || pool {
            Protocol::Sim
        } else {
            Protocol::Emu
        };
        let vendor = match platform {
            Platform::Ios => "/api/device-hub/vendor/serve-sim",
            Platform::Android => "/api/device-hub/vendor/serve-emu",
        };
        let device = component(&target.device);
        let host = component(&target.host);
        // A pool serves no MJPEG.
        let stream = (platform == Platform::Ios && !pool)
            .then(|| format!("{vendor}/helper/{device}/stream.mjpeg?hostId={host}"));
        let input = match protocol {
            Protocol::Sim => {
                format!("/api/device-hub/vendor/serve-sim/helper/ws?device={device}&hostId={host}")
            }
            Protocol::Emu => format!("{vendor}/ws?device={device}&video=0&hostId={host}"),
        };
        Self {
            platform,
            protocol,
            stream,
            shot: format!("{vendor}/api/screenshot?device={device}&hostId={host}"),
            input,
            paint,
        }
    }
}

impl fmt::Debug for Screen {
    fn fmt(&self, to: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(to, "Screen {}", self.input)
    }
}

type Tell = Arc<dyn Fn(Seen) + Send + Sync>;

struct Link {
    session: Session,
    trust: Trust,
}

/// Why something could not be had.
#[derive(Debug, PartialEq, Eq)]
enum Failed {
    /// The server does not let this session in.
    Refused,
    Other(String),
}

impl Link {
    async fn ask(&self, method: Method, path: &str) -> Result<Response<Incoming>, Failed> {
        let failed = |error: &dyn fmt::Display| Failed::Other(error.to_string());
        let url = url::Url::parse(&self.session.origin).map_err(|error| failed(&error))?;
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, url.authority())
            .header(header::USER_AGENT, crate::rpc::AGENT)
            .header(header::CONTENT_LENGTH, 0)
            .header(
                header::AUTHORIZATION,
                format!("Bearer {}", self.session.token),
            )
            .body(Empty::<Bytes>::new())
            .map_err(|error| failed(&error))?;
        let socket = transport::open(&url, &self.trust)
            .await
            .map_err(|error| failed(&error))?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(socket))
            .await
            .map_err(|error| failed(&error))?;
        // Ends with the answer's body.
        tokio::spawn(connection);
        let answer = sender
            .send_request(request)
            .await
            .map_err(|error| failed(&error))?;
        match answer.status() {
            status if status.is_success() => Ok(answer),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(Failed::Refused),
            status => Err(Failed::Other(status.to_string())),
        }
    }

    /// The screen as a PNG.
    async fn shot(&self, path: &str) -> Result<Bytes, Failed> {
        let answer = async {
            let body = self.ask(Method::POST, path).await?.into_body();
            let body = Limited::new(body, LARGEST_PICTURE).collect().await;
            body.map(http_body_util::Collected::to_bytes)
                .map_err(|error| Failed::Other(error.to_string()))
        };
        timeout(SHOT_PATIENCE, answer)
            .await
            .unwrap_or_else(|_| Err(Failed::Other("no answer".to_owned())))
    }
}

/// A task that ends with its owner.
struct Owned(JoinHandle<()>);

impl Drop for Owned {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Runs until the sender of `inbox` is dropped.
pub(crate) async fn run(
    session: Session,
    trust: Trust,
    screen: Screen,
    inbox: mpsc::UnboundedReceiver<String>,
    tell: Tell,
) {
    let link = Arc::new(Link { session, trust });
    let (frames, frame) = watch::channel(Bytes::new());
    let (turns, turned) = watch::channel(0);
    let (front, in_front) = watch::channel(true);
    let poke = Arc::new(Notify::new());
    let _painting = Owned(tokio::spawn(paint(
        Arc::clone(&screen.paint),
        frame.clone(),
        turned,
        Arc::clone(&tell),
    )));
    let _pictures = Owned(tokio::spawn(pictures(
        Arc::clone(&link),
        screen.clone(),
        (frames, in_front),
        Arc::clone(&poke),
        Arc::clone(&tell),
    )));
    let input = Input {
        link,
        screen,
        inbox,
        turns,
        front,
        poke,
        tell,
        saving: Vec::new(),
    };
    input.run(frame).await;
}

/// Paints the newest picture; those that came meanwhile are skipped.
async fn paint(
    paint: Paint,
    mut frame: watch::Receiver<Bytes>,
    mut turned: watch::Receiver<u16>,
    tell: Tell,
) {
    let mut size = None;
    loop {
        let changed = tokio::select! {
            changed = frame.changed() => changed,
            changed = turned.changed() => changed,
        };
        if changed.is_err() {
            return;
        }
        let picture = frame.borrow_and_update().clone();
        let turn = *turned.borrow_and_update();
        if picture.is_empty() {
            continue;
        }
        let paint = Arc::clone(&paint);
        let painted = tokio::task::spawn_blocking(move || paint(&picture, turn)).await;
        if let Ok(Some(painted)) = painted
            && size.replace(painted) != Some(painted)
        {
            tell(Seen::Size(painted.0, painted.1));
        }
    }
}

/// Keeps the picture, if it is another one.
fn keep(frames: &watch::Sender<Bytes>, picture: Bytes) -> bool {
    frames.send_if_modified(|last| {
        let other = *last != picture;
        if other {
            *last = picture;
        }
        other
    })
}

fn said(tell: &Tell, value: Value) {
    tell(Seen::Said(value));
}

/// Gets pictures until it cannot, and then stays: the screen keeps the last one.
async fn pictures(
    link: Arc<Link>,
    screen: Screen,
    (frames, front): (watch::Sender<Bytes>, watch::Receiver<bool>),
    poke: Arc<Notify>,
    tell: Tell,
) {
    let refused = match &screen.stream {
        Some(path) => mjpeg(&link, path, &frames).await == Failed::Refused,
        None => false,
    };
    let refused =
        refused || shots(&link, &screen.shot, &frames, front, &poke).await == Failed::Refused;
    if refused {
        tell(Seen::Over {
            code: REFUSED,
            reason: String::new(),
        });
    } else {
        let error = "Could not receive the device stream. Reconnect to try again.";
        said(&tell, json!({"type": "video", "error": error}));
    }
    std::future::pending::<()>().await;
}

/// The parts of a `multipart/x-mixed-replace` body that each say their length.
#[derive(Default)]
struct Parts(Vec<u8>);

impl Parts {
    /// The last picture that is whole now; `Err` for a body that is no such stream.
    fn push(&mut self, bytes: &[u8]) -> Result<Option<Bytes>, ()> {
        self.0.extend_from_slice(bytes);
        let mut last = None;
        loop {
            let Some(end) = self.0.windows(4).position(|four| four == b"\r\n\r\n") else {
                break;
            };
            let head = String::from_utf8_lossy(&self.0[..end]).to_ascii_lowercase();
            let length = head
                .lines()
                .find_map(|line| line.strip_prefix("content-length:"))
                .and_then(|length| length.trim().parse::<usize>().ok())
                .filter(|length| *length <= LARGEST_PICTURE)
                .ok_or(())?;
            let start = end + 4;
            if self.0.len() < start + length {
                break;
            }
            last = Some(Bytes::copy_from_slice(&self.0[start..start + length]));
            self.0.drain(..start + length);
        }
        if self.0.len() > LARGEST_PICTURE + 64 * 1024 {
            return Err(());
        }
        Ok(last)
    }
}

/// Reads the stream, again after a break, until it gives no picture for a while.
async fn mjpeg(link: &Link, path: &str, frames: &watch::Sender<Bytes>) -> Failed {
    let mut until = Instant::now() + FIRST_PICTURE;
    loop {
        let Ok(asked) = tokio::time::timeout_at(until, link.ask(Method::GET, path)).await else {
            return Failed::Other("no picture".to_owned());
        };
        let mut body = match asked {
            Ok(answer) => answer.into_body(),
            Err(failed) => return failed,
        };
        let mut parts = Parts::default();
        let mut seen = false;
        loop {
            // A screen that stands still sends nothing, for as long as it likes.
            let next = if seen {
                body.frame().await
            } else {
                match tokio::time::timeout_at(until, body.frame()).await {
                    Ok(next) => next,
                    Err(_) => return Failed::Other("no picture".to_owned()),
                }
            };
            let Some(Ok(chunk)) = next else { break };
            let Some(chunk) = chunk.data_ref() else {
                continue;
            };
            match parts.push(chunk) {
                Ok(Some(picture)) => {
                    seen = true;
                    keep(frames, picture);
                }
                Ok(None) => {}
                Err(()) => return Failed::Other("no such stream".to_owned()),
            }
        }
        if seen {
            until = Instant::now() + FIRST_PICTURE;
        } else if Instant::now() >= until {
            return Failed::Other("no picture".to_owned());
        }
        sleep(RETRY).await;
    }
}

/// Screenshots while the window is in front: more rarely while the screen stands still, and at once
/// after input.
async fn shots(
    link: &Link,
    path: &str,
    frames: &watch::Sender<Bytes>,
    mut front: watch::Receiver<bool>,
    poke: &Notify,
) -> Failed {
    let mut wait = SOON;
    let mut failing: Option<Instant> = None;
    loop {
        if !*front.borrow() {
            failing = None;
            wait = SOON;
            if front.wait_for(|front| *front).await.is_err() {
                return Failed::Other("closed".to_owned());
            }
        }
        match link.shot(path).await {
            Ok(picture) => {
                failing = None;
                wait = if keep(frames, picture) {
                    SOON
                } else {
                    (wait * 2).min(RARELY)
                };
            }
            Err(Failed::Refused) => return Failed::Refused,
            Err(failed) => {
                if failing.get_or_insert_with(Instant::now).elapsed() >= FIRST_PICTURE {
                    return failed;
                }
                wait = RETRY;
            }
        }
        tokio::select! {
            () = sleep(wait) => {}
            () = poke.notified() => {
                wait = SOON;
                sleep(SETTLE).await;
            }
        }
    }
}

/// What the input socket has said.
struct Heard {
    platform: Platform,
    framing: Framing,
    /// It takes input.
    admitted: AtomicBool,
    /// The simulator says it takes none.
    deaf: AtomicBool,
    turns: watch::Sender<u16>,
    tell: Tell,
}

impl Heard {
    fn takes(&self) -> bool {
        self.admitted.load(Ordering::Relaxed) && !self.deaf.load(Ordering::Relaxed)
    }

    fn say(&self, detail: Option<&str>) {
        let mut now = json!({"type": "input", "connected": self.takes()});
        if let Some(detail) = detail {
            now["detail"] = detail.into();
        }
        said(&self.tell, now);
    }

    fn gone(&self, detail: &str) {
        self.admitted.store(false, Ordering::Relaxed);
        self.say(Some(detail));
    }

    fn hear(&self, seen: Seen) {
        match seen {
            Seen::Open => {
                self.deaf.store(false, Ordering::Relaxed);
                // serve-sim says when it takes input; serve-emu takes it at once.
                if self.framing == Framing::Text {
                    self.admitted.store(true, Ordering::Relaxed);
                    self.say(None);
                }
            }
            Seen::Said(message) if self.framing == Framing::Tagged => {
                let tag = message["tag"].as_u64();
                if tag == Some(INPUT_ADMITTED) {
                    self.admitted.store(true, Ordering::Relaxed);
                } else if tag == Some(SCREEN_CONFIG) {
                    let mut value = message["value"].clone();
                    let Some(config) = Config::read(&value) else {
                        return;
                    };
                    self.deaf.store(config.deaf, Ordering::Relaxed);
                    let turn = input::turn(self.platform, Some(config));
                    self.turns
                        .send_if_modified(|last| std::mem::replace(last, turn) != turn);
                    value["type"] = "screen".into();
                    said(&self.tell, value);
                } else {
                    return;
                }
                let deaf = self.deaf.load(Ordering::Relaxed);
                self.say(deaf.then_some("Simulator input is unavailable"));
            }
            Seen::Lost => self.gone("connection lost"),
            Seen::Over { code, reason } => {
                let why = if reason.is_empty() { "ended" } else { &reason };
                if code == LEASE_ENDED {
                    self.gone(&format!("Device lease ended: {why}"));
                } else {
                    self.gone(why);
                }
            }
            Seen::Said(_) | Seen::Size(..) => {}
        }
    }
}

struct Input {
    link: Arc<Link>,
    screen: Screen,
    inbox: mpsc::UnboundedReceiver<String>,
    turns: watch::Sender<u16>,
    front: watch::Sender<bool>,
    poke: Arc<Notify>,
    tell: Tell,
    /// Screenshots that are being saved.
    saving: Vec<Owned>,
}

impl Input {
    async fn run(mut self, mut frame: watch::Receiver<Bytes>) {
        let framing = match self.screen.protocol {
            Protocol::Sim => Framing::Tagged,
            Protocol::Emu => Framing::Text,
        };
        // serve-sim's helper only speaks once the screen is captured, which the pictures start.
        if framing == Framing::Tagged {
            let captured = frame.wait_for(|picture| !picture.is_empty());
            let captured = timeout(Duration::from_secs(2), captured);
            tokio::pin!(captured);
            loop {
                tokio::select! {
                    _ = &mut captured => break,
                    message = self.inbox.recv() => match message {
                        // There is no socket yet: what was meant for the screen is dropped.
                        Some(message) => {
                            self.own(&message);
                        }
                        None => return,
                    },
                }
            }
        }
        let heard = Arc::new(Heard {
            platform: self.screen.platform,
            framing,
            admitted: AtomicBool::new(false),
            deaf: AtomicBool::new(false),
            turns: self.turns.clone(),
            tell: Arc::clone(&self.tell),
        });
        // Closes the socket and ends when the sender goes.
        let (socket, outbox) = mpsc::unbounded_channel();
        let watched = Watch {
            path: self.screen.input.clone(),
            paint: Arc::new(|_| None),
        };
        let hearing = Arc::clone(&heard);
        let (session, trust) = (self.link.session.clone(), self.link.trust.clone());
        tokio::spawn(stream::run(
            session,
            trust,
            watched,
            framing,
            outbox,
            move |seen| hearing.hear(seen),
        ));
        while let Some(message) = self.inbox.recv().await {
            if !self.own(&message) && heard.takes() && socket.send(message).is_ok() {
                self.poke.notify_one();
            }
        }
    }

    /// A message that is for this side of the socket.
    fn own(&mut self, message: &str) -> bool {
        if let Some(file) = message.strip_prefix(SAVE) {
            self.save(file.to_owned());
        } else if message == AWAY || message == BACK {
            let _ = self.front.send(message == BACK);
        } else {
            return false;
        }
        true
    }

    fn save(&mut self, file: String) {
        let link = Arc::clone(&self.link);
        let (shot, tell) = (self.screen.shot.clone(), Arc::clone(&self.tell));
        self.saving.retain(|one| !one.0.is_finished());
        self.saving.push(Owned(tokio::spawn(async move {
            let saved = async {
                let picture = link.shot(&shot).await.map_err(|failed| match failed {
                    Failed::Refused => "Not allowed.".to_owned(),
                    Failed::Other(why) => why,
                })?;
                let mut out = tokio::fs::File::options();
                let out = out.write(true).create_new(true).open(&file).await;
                let mut out = out.map_err(|error| error.to_string())?;
                let written = tokio::io::AsyncWriteExt::write_all(&mut out, &picture).await;
                written.map_err(|error| error.to_string())?;
                tokio::io::AsyncWriteExt::flush(&mut out)
                    .await
                    .map_err(|error| error.to_string())
            };
            match saved.await {
                Ok(()) => said(&tell, json!({"type": "saved", "file": file})),
                Err(error) => said(&tell, json!({"type": "saved", "error": error})),
            }
        })));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part(body: &str) -> String {
        format!(
            "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n{body}\r\n",
            body.len()
        )
    }

    #[test]
    fn parts_are_cut_out_of_a_stream_in_any_pieces() {
        let all = [part("first"), part("second"), part("third")].concat();
        for size in [1, 7, 64, all.len()] {
            let mut parts = Parts::default();
            let mut got = Vec::new();
            for piece in all.as_bytes().chunks(size) {
                got.extend(parts.push(piece).expect("a stream"));
            }
            assert_eq!(got.last().map(Bytes::as_ref), Some(&b"third"[..]));
        }
        let mut parts = Parts::default();
        assert!(parts.push(b"<html>\r\n\r\n").is_err());
    }

    #[test]
    fn the_same_picture_twice_is_kept_once() {
        let (frames, frame) = watch::channel(Bytes::new());
        assert!(keep(&frames, Bytes::from_static(b"one")));
        assert!(!keep(&frames, Bytes::from_static(b"one")));
        assert!(keep(&frames, Bytes::from_static(b"two")));
        assert_eq!(frame.borrow().as_ref(), b"two");
    }
}
