//! One device's screen and input, beside the RPC socket, over the server's device hub proxy with the
//! same session. The input socket is one of [`crate::browser::stream`].
//!
//! An iOS simulator and a pool's device are seen as H.264 in the hub's `stream.avcc`
//! ([`super::avcc`]), an Android emulator as H.264 on its input socket; [`super::video`] decodes
//! both. A simulator whose video cannot be played has the hub's MJPEG stream, which sends a part
//! only when the screen changes. With none of these, the screenshot call is repeated while the
//! screen is shown: one picture a second. A picture like the one before is not painted again.

use std::fmt;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use http_body_util::{BodyExt as _, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::{Method, Request, Response, StatusCode, header};
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, sleep, timeout};

use super::avcc::{Chunk, Config as Avcc, Demuxer};
use super::input::{self, Protocol, Screen as Config};
use super::video::{self, Decoding, Told};
use super::{HostKind, Platform, Target, component};
use crate::browser::stream::{self, Framing, LEASE_ENDED, REFUSED, Seen, Watch};
use crate::keys::{Keys, Unanswered};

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
/// serve-sim's answer to a command of the hinge.
const CONTROL_REPLY: u64 = 0x90;
const INPUT_ADMITTED: u64 = 0x83;

/// Draws a picture (JPEG or PNG), turned clockwise by so many degrees, where the window shows it,
/// and returns its size as shown.
pub type Paint = Arc<dyn Fn(&[u8], u16) -> Option<(u32, u32)> + Send + Sync>;

/// Draws a picture of so many by so many pixels, in RGBA, turned as [`Paint`] turns, and returns
/// its size as shown.
pub type Draw = Arc<dyn Fn(u32, u32, Vec<u8>, u16) -> (u32, u32) + Send + Sync>;

/// Asks the hub for a key frame.
const KEY_FRAME: &str = r#"{"type":"reset-video","ack":false}"#;

/// What is to be watched: paths with their queries.
#[derive(Clone)]
pub struct Screen {
    pub platform: Platform,
    pub protocol: Protocol,
    /// The H.264 stream of `stream.avcc`, where there is one.
    pub avcc: Option<String>,
    /// The MJPEG stream, where there is one.
    pub stream: Option<String>,
    pub shot: String,
    pub input: String,
    pub paint: Paint,
    /// Draws a picture of the video.
    pub draw: Draw,
}

impl Screen {
    /// The paths of a device below the server's device hub proxy, as the web app asks for them.
    #[must_use]
    pub fn of(
        target: &Target,
        platform: Platform,
        kind: HostKind,
        paint: Paint,
        draw: Draw,
    ) -> Self {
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
        // A pool's devices are all served by serve-sim.
        let avcc = (protocol == Protocol::Sim).then(|| {
            format!("/api/device-hub/vendor/serve-sim/helper/{device}/stream.avcc?hostId={host}")
        });
        // A pool serves no MJPEG.
        let stream = (platform == Platform::Ios && !pool)
            .then(|| format!("{vendor}/helper/{device}/stream.mjpeg?hostId={host}"));
        let input = match protocol {
            Protocol::Sim => {
                format!("/api/device-hub/vendor/serve-sim/helper/ws?device={device}&hostId={host}")
            }
            Protocol::Emu => format!("{vendor}/ws?device={device}&frame-meta=1&hostId={host}"),
        };
        Self {
            platform,
            protocol,
            avcc,
            stream,
            shot: format!("{vendor}/api/screenshot?device={device}&hostId={host}"),
            input,
            paint,
            draw,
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
    keys: Keys,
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
        let request = Request::builder()
            .method(method)
            .uri(path)
            .header(header::CONTENT_LENGTH, 0);
        let answer = self.keys.request(request, Bytes::new(), true).await;
        let answer = answer.map_err(|error| match error {
            Unanswered::NotSent(why) | Unanswered::Lost(why) => Failed::Other(why),
        })?;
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

/// When screenshots are taken.
#[derive(Clone, Copy)]
struct Gate {
    /// The window is in front.
    front: bool,
    /// The video plays, so none are needed.
    playing: bool,
}

type Gates = Arc<watch::Sender<Gate>>;

/// A task that ends with its owner.
struct Owned(JoinHandle<()>);

impl Drop for Owned {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Runs until the sender of `inbox` is dropped.
pub(crate) async fn run(
    keys: Keys,
    screen: Screen,
    inbox: mpsc::UnboundedReceiver<String>,
    tell: Tell,
) {
    let link = Arc::new(Link { keys });
    let (frames, frame) = watch::channel(Bytes::new());
    let (turns, turned) = watch::channel(0);
    let gate = Arc::new(watch::Sender::new(Gate {
        front: true,
        playing: false,
    }));
    let (videos, video) = watch::channel(None);
    let poke = Arc::new(Notify::new());
    let _painting = Owned(tokio::spawn(paint(
        Arc::clone(&screen.paint),
        frame.clone(),
        turned,
        (Arc::clone(&screen.draw), video),
        Arc::clone(&tell),
    )));
    let sink = Sink {
        frames: frames.clone(),
        videos: videos.clone(),
        gate: Arc::clone(&gate),
    };
    let _pictures = {
        let (link, screen) = (Arc::clone(&link), screen.clone());
        let (poke, tell) = (Arc::clone(&poke), Arc::clone(&tell));
        // Again after each new connection: what was going on ends with the old one.
        Owned(tokio::spawn(async move {
            let keys = link.keys.clone();
            keys.each_connection(|| {
                sink.gate.send_modify(|gate| gate.playing = false);
                let link = Arc::clone(&link);
                let (poke, tell) = (Arc::clone(&poke), Arc::clone(&tell));
                pictures(link, screen.clone(), sink.clone(), poke, tell)
            })
            .await;
        }))
    };
    let input = Input {
        link,
        screen,
        inbox,
        turns,
        videos,
        frames,
        gate,
        poke,
        tell,
        saving: Vec::new(),
    };
    input.run().await;
}

/// Paints the newest picture; those that came meanwhile are skipped.
async fn paint(
    paint: Paint,
    mut frame: watch::Receiver<Bytes>,
    mut turned: watch::Receiver<u16>,
    (draw, mut video): (Draw, watch::Receiver<Option<Arc<video::Picture>>>),
    tell: Tell,
) {
    let mut size = None;
    // What a turn draws again: the video's last picture, while that is what shows.
    let mut playing: Option<Arc<video::Picture>> = None;
    loop {
        // Whether it is the video that has something to show.
        let changed = tokio::select! {
            changed = frame.changed() => changed.map(|()| false),
            changed = turned.changed() => changed.map(|()| playing.is_some()),
            changed = video.changed() => changed.map(|()| true),
        };
        let Ok(of_video) = changed else { return };
        let turn = *turned.borrow_and_update();
        let painted = if of_video {
            if let Some(picture) = video.borrow_and_update().clone() {
                playing = Some(picture);
            }
            let Some(picture) = playing.clone() else {
                continue;
            };
            let draw = Arc::clone(&draw);
            tokio::task::spawn_blocking(move || {
                let (width, height, rgba) = video::rgba(&picture);
                Some(draw(width, height, rgba, turn))
            })
            .await
        } else {
            let picture = frame.borrow_and_update().clone();
            if picture.is_empty() {
                continue;
            }
            playing = None;
            let paint = Arc::clone(&paint);
            tokio::task::spawn_blocking(move || paint(&picture, turn)).await
        };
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
async fn pictures(link: Arc<Link>, screen: Screen, sink: Sink, poke: Arc<Notify>, tell: Tell) {
    let mut refused = false;
    if let Some(path) = &screen.avcc {
        let pool = screen.stream.is_none();
        match avcc(&link, path, pool, &sink).await {
            Ended::Refused => refused = true,
            Ended::Gone(why) => {
                said(&tell, json!({"type": "video", "error": why}));
                return std::future::pending::<()>().await;
            }
            Ended::Unplayable(why) => {
                // Forgotten first: the next picture is drawn even if it is like the last one.
                sink.frames.send_replace(Bytes::new());
                sink.gate.send_modify(|gate| gate.playing = false);
                // MJPEG moves like video, so only screenshots are worth a word.
                if pool {
                    said(&tell, json!({"type": "video", "slow": why}));
                }
            }
        }
    }
    let frames = sink.frames;
    if let Some(path) = screen.stream.as_ref().filter(|_| !refused) {
        refused = mjpeg(&link, path, &frames).await == Failed::Refused;
    }
    let refused = refused
        || shots(&link, &screen.shot, &frames, sink.gate.subscribe(), &poke).await
            == Failed::Refused;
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
        while let Some(end) = self.0.windows(4).position(|four| four == b"\r\n\r\n") {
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

/// Where the pictures go.
#[derive(Clone)]
struct Sink {
    frames: watch::Sender<Bytes>,
    videos: watch::Sender<Option<Arc<video::Picture>>>,
    gate: Gates,
}

/// How the video of `stream.avcc` ended for good.
enum Ended {
    Refused,
    /// The device is not there any more: what to say.
    Gone(String),
    /// It cannot be played here: why.
    Unplayable(&'static str),
}

/// How one answer of the stream ended.
enum Broke {
    /// It is over, silent or behind: ask again, which begins with a key frame.
    Again,
    /// It could not be decoded.
    Unread,
    Ended(Ended),
}

/// Plays `stream.avcc`, asking again after a break, as `readIosVideo` does.
async fn avcc(link: &Link, path: &str, pool: bool, sink: &Sink) -> Ended {
    let mut until = Instant::now() + FIRST_PICTURE;
    // A simulator has MJPEG to turn to at once; a pool has nothing but this.
    let patience = if pool { 3 } else { 1 };
    let mut unread = 0;
    loop {
        let none = Ended::Unplayable("no video arrives");
        let Ok(asked) = tokio::time::timeout_at(until, link.ask(Method::GET, path)).await else {
            return none;
        };
        match asked {
            Ok(answer) => {
                let mut shown = false;
                let broke = play(answer.into_body(), until, &mut shown, sink).await;
                if shown {
                    unread = 0;
                    until = Instant::now() + FIRST_PICTURE;
                }
                match broke {
                    Broke::Ended(ended) => return ended,
                    Broke::Unread => unread += 1,
                    Broke::Again => {}
                }
                if unread >= patience {
                    return Ended::Unplayable("the video could not be read");
                }
            }
            Err(Failed::Refused) => return Ended::Refused,
            // Locked to WebRTC, which this app does not speak.
            Err(Failed::Other(status)) if status.starts_with("409") => {
                return Ended::Unplayable("this device sends WebRTC only");
            }
            Err(Failed::Other(status)) if pool && status.starts_with("404") => {
                let why = "This device is no longer available. Open it again to continue.";
                return Ended::Gone(why.to_owned());
            }
            Err(Failed::Other(_)) => {}
        }
        if Instant::now() >= until {
            return none;
        }
        sleep(RETRY).await;
    }
}

/// Plays one answer. `shown` is set once it has given a picture.
async fn play(mut body: Incoming, until: Instant, shown: &mut bool, sink: &Sink) -> Broke {
    let unread = || Broke::Unread;
    let (tell, mut told) = mpsc::unbounded_channel();
    let Ok(decoding) = Decoding::start(move |one| drop(tell.send(one))) else {
        return Broke::Ended(Ended::Unplayable("no thread for the video"));
    };
    let mut demuxer = Demuxer::default();
    let mut config = None;
    // An answer can stay open after its helper has stopped sending.
    let mut quiet = until;
    loop {
        tokio::select! {
            next = tokio::time::timeout_at(quiet, body.frame()) => {
                let Ok(Some(Ok(frame))) = next else {
                    return Broke::Again;
                };
                let Some(bytes) = frame.data_ref() else {
                    continue;
                };
                // Until there is a picture the first deadline stands, whatever else is sent.
                if *shown {
                    quiet = Instant::now() + FIRST_PICTURE;
                }
                let Ok(chunks) = demuxer.push(bytes, LARGEST_PICTURE) else {
                    return unread();
                };
                for chunk in chunks {
                    match chunk {
                        Chunk::Description(record) => {
                            config = Avcc::read(&record);
                            if config.is_none() {
                                return unread();
                            }
                        }
                        Chunk::Picture(key, picture) => {
                            let Some(config) = &config else {
                                continue;
                            };
                            let Some(unit) = config.access_unit(key, &picture) else {
                                return unread();
                            };
                            if !decoding.feed_unit(key, unit) {
                                return Broke::Again;
                            }
                        }
                        Chunk::Seed(jpeg) => {
                            if !sink.gate.borrow().playing {
                                keep(&sink.frames, jpeg);
                            }
                        }
                        Chunk::End(reason) => {
                            let why = format!("Device lease ended: {reason}");
                            return Broke::Ended(Ended::Gone(why));
                        }
                    }
                }
            }
            Some(one) = told.recv() => match one {
                Told::Picture(picture) => {
                    *shown = true;
                    sink.gate.send_if_modified(|gate| !std::mem::replace(&mut gate.playing, true));
                    sink.videos.send_replace(Some(picture));
                }
                Told::KeyWanted | Told::Failed(_) => return unread(),
            },
        }
    }
}

/// One look at the MJPEG stream: serve-sim's helper takes input and says its screen only once
/// the screen is captured, which `stream.avcc` does not reliably start.
async fn prime(link: &Link, path: &str) {
    let look = async {
        if let Ok(answer) = link.ask(Method::GET, path).await {
            let _ = answer.into_body().frame().await;
        }
    };
    let _ = timeout(Duration::from_secs(2), look).await;
}

/// Screenshots while the window is in front and no video plays: more rarely while the screen stands
/// still, and at once after input.
async fn shots(
    link: &Link,
    path: &str,
    frames: &watch::Sender<Bytes>,
    mut gate: watch::Receiver<Gate>,
    poke: &Notify,
) -> Failed {
    let mut wait = SOON;
    let mut failing: Option<Instant> = None;
    loop {
        let wanted = |gate: &Gate| gate.front && !gate.playing;
        if !wanted(&gate.borrow()) {
            failing = None;
            wait = SOON;
            if gate.wait_for(wanted).await.is_err() {
                return Failed::Other("closed".to_owned());
            }
        }
        match link.shot(path).await {
            Ok(picture) => {
                failing = None;
                // The video may have begun meanwhile.
                wait = if !gate.borrow().playing && keep(frames, picture) {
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

/// What the input socket has said, and an emulator's video, which comes on it.
struct Heard {
    platform: Platform,
    framing: Framing,
    /// It takes input.
    admitted: AtomicBool,
    /// The simulator says it takes none.
    deaf: AtomicBool,
    turns: watch::Sender<u16>,
    tell: Tell,
    /// The decoder of this connection's video, and the number of the connection.
    decoding: Mutex<Option<Decoding>>,
    connection: AtomicU64,
    videos: watch::Sender<Option<Arc<video::Picture>>>,
    /// The screenshots, to forget the last one when they take over again.
    frames: watch::Sender<Bytes>,
    gate: Gates,
    poke: Arc<Notify>,
    /// To the socket. Weak, as the socket ends when its sender goes.
    socket: mpsc::WeakUnboundedSender<String>,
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

    fn decoding(&self) -> std::sync::MutexGuard<'_, Option<Decoding>> {
        self.decoding.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn ask_key_frame(&self) {
        if let Some(socket) = self.socket.upgrade() {
            // A socket that is over takes nothing.
            let _ = socket.send(KEY_FRAME.to_owned());
        }
    }

    /// A new connection, and with it a new video. Screenshots go on until its first picture.
    fn open_video(self: &Arc<Self>) {
        let number = self.connection.fetch_add(1, Ordering::Relaxed) + 1;
        let weak = Arc::downgrade(self);
        let decoding = Decoding::start(move |told| {
            if let Some(heard) = weak.upgrade() {
                heard.decoded(number, told);
            }
        });
        let Ok(decoding) = decoding else {
            return self.slow("no thread for the video");
        };
        *self.decoding() = Some(decoding);
        self.ask_key_frame();
        let weak = Arc::downgrade(self);
        tokio::spawn(async move {
            sleep(FIRST_PICTURE).await;
            if let Some(heard) = weak.upgrade()
                && heard.connection.load(Ordering::Relaxed) == number
                && !heard.gate.borrow().playing
            {
                heard.slow("no video arrives");
            }
        });
    }

    fn feed(&self, message: &[u8]) {
        let kept_up = self
            .decoding()
            .as_ref()
            .is_none_or(|decoding| decoding.feed(message));
        if !kept_up {
            self.ask_key_frame();
        }
    }

    /// From the decoding thread of the connection of this number.
    fn decoded(&self, number: u64, told: Told) {
        if self.connection.load(Ordering::Relaxed) != number {
            return;
        }
        match told {
            Told::Picture(picture) => {
                let began = self
                    .gate
                    .send_if_modified(|gate| !std::mem::replace(&mut gate.playing, true));
                self.videos.send_replace(Some(picture));
                if began {
                    said(&self.tell, json!({"type": "video", "slow": null}));
                }
            }
            Told::KeyWanted => self.ask_key_frame(),
            Told::Failed(why) => {
                self.decoding().take();
                self.slow(why);
            }
        }
    }

    /// Back to screenshots, and says why.
    fn slow(&self, why: &str) {
        // Forgotten first: the next screenshot is drawn even if it is like the last one.
        self.frames.send_replace(Bytes::new());
        self.gate.send_modify(|gate| gate.playing = false);
        self.poke.notify_one();
        said(&self.tell, json!({"type": "video", "slow": why}));
    }

    /// The connection ended, and its video with it.
    fn cut_off(&self) {
        if self.framing == Framing::Video {
            self.connection.fetch_add(1, Ordering::Relaxed);
            self.decoding().take();
            self.slow("the video was cut off");
        }
    }

    fn hear(self: &Arc<Self>, seen: Seen) {
        match seen {
            Seen::Open => {
                self.deaf.store(false, Ordering::Relaxed);
                // serve-sim says when it takes input; serve-emu takes it at once.
                if self.framing == Framing::Video {
                    self.admitted.store(true, Ordering::Relaxed);
                    self.say(None);
                    self.open_video();
                }
            }
            Seen::Said(message) if self.framing == Framing::Tagged => {
                let tag = message["tag"].as_u64();
                if tag == Some(CONTROL_REPLY) {
                    let mut value = message["value"].clone();
                    if value.is_object() {
                        value["type"] = "duo".into();
                        said(&self.tell, value);
                    }
                    return;
                }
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
            // The encoder starts again, at a new size after a turn.
            Seen::Said(message) if message["type"] == "video-session" => self.ask_key_frame(),
            Seen::Lost => {
                self.gone("connection lost");
                self.cut_off();
            }
            Seen::Over { code, reason } => {
                let why = if reason.is_empty() { "ended" } else { &reason };
                if code == LEASE_ENDED {
                    self.gone(&format!("Device lease ended: {why}"));
                } else {
                    self.gone(why);
                }
                self.cut_off();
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
    videos: watch::Sender<Option<Arc<video::Picture>>>,
    frames: watch::Sender<Bytes>,
    gate: Gates,
    poke: Arc<Notify>,
    tell: Tell,
    /// Screenshots that are being saved.
    saving: Vec<Owned>,
}

impl Input {
    async fn run(mut self) {
        let framing = match self.screen.protocol {
            Protocol::Sim => Framing::Tagged,
            Protocol::Emu => Framing::Video,
        };
        if let Some(path) = self.screen.stream.clone() {
            let link = Arc::clone(&self.link);
            let primed = async move { prime(&link, &path).await };
            tokio::pin!(primed);
            loop {
                tokio::select! {
                    () = &mut primed => break,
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
        // Closes the socket and ends when the sender goes.
        let (socket, outbox) = mpsc::unbounded_channel();
        let heard = Arc::new(Heard {
            platform: self.screen.platform,
            framing,
            admitted: AtomicBool::new(false),
            deaf: AtomicBool::new(false),
            turns: self.turns.clone(),
            tell: Arc::clone(&self.tell),
            decoding: Mutex::new(None),
            connection: AtomicU64::new(0),
            videos: self.videos.clone(),
            frames: self.frames.clone(),
            gate: Arc::clone(&self.gate),
            poke: Arc::clone(&self.poke),
            socket: socket.downgrade(),
        });
        let video = Arc::clone(&heard);
        let watched = Watch {
            path: self.screen.input.clone(),
            paint: Arc::new(move |message| {
                video.feed(message);
                None
            }),
        };
        let hearing = Arc::clone(&heard);
        tokio::spawn(stream::run(
            self.link.keys.clone(),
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
            let back = message == BACK;
            self.gate.send_modify(|gate| gate.front = back);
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

    const SCREEN: &[u8] = include_bytes!("../../../testing/src/screen.h264");

    fn chunk(tag: u8, payload: &[u8]) -> Vec<u8> {
        let length = u32::try_from(payload.len() + 1).expect("a length");
        [&length.to_be_bytes()[..], &[tag], payload].concat()
    }

    /// The made-up screen as `stream.avcc` sends it.
    fn avcc_of(stream: &[u8]) -> Vec<u8> {
        let mut starts: Vec<usize> = (0..stream.len().saturating_sub(3))
            .filter(|at| stream[*at..].starts_with(&[0, 0, 1]))
            .collect();
        starts.push(stream.len());
        let mut out = Vec::new();
        let (mut sets, mut picture, mut key) = (Vec::new(), Vec::new(), false);
        let mut flush = |picture: &mut Vec<u8>, key: &mut bool, sets: &[Vec<u8>]| {
            if picture.is_empty() {
                return;
            }
            if out.is_empty() {
                let mut record = vec![1, 66, 0, 30, 0xff, 0xe1];
                for (index, set) in sets.iter().take(2).enumerate() {
                    if index == 1 {
                        record.push(1);
                    }
                    record.extend(u16::try_from(set.len()).expect("a set").to_be_bytes());
                    record.extend(set);
                }
                out.extend(chunk(1, &record));
            }
            out.extend(chunk(if *key { 2 } else { 3 }, picture));
            picture.clear();
            *key = false;
        };
        for two in starts.windows(2) {
            let mut unit = &stream[two[0] + 3..two[1]];
            // The zero of the next four-byte start code.
            while unit.last() == Some(&0) {
                unit = &unit[..unit.len() - 1];
            }
            match unit[0] & 0x1f {
                9 => flush(&mut picture, &mut key, &sets),
                7 | 8 => {
                    if sets.len() < 2 {
                        sets.push(unit.to_vec());
                    }
                }
                kind => {
                    key |= kind == 5;
                    picture.extend(u32::try_from(unit.len()).expect("a unit").to_be_bytes());
                    picture.extend(unit);
                }
            }
        }
        flush(&mut picture, &mut key, &sets);
        out
    }

    /// What the stand-in server answers `stream.avcc` with.
    #[derive(Clone)]
    struct Avcc {
        status: &'static str,
        body: Vec<u8>,
    }

    /// A server with one MJPEG picture, a screenshot and this video, which stays open. Returns
    /// its origin and what it was asked.
    fn server(video: Avcc) -> (String, Arc<Mutex<Vec<String>>>) {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let origin = format!("http://{}", listener.local_addr().expect("an address"));
        let asked = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&asked);
        std::thread::spawn(move || {
            for socket in listener.incoming() {
                let Ok(mut socket) = socket else { return };
                let (video, log) = (video.clone(), Arc::clone(&log));
                std::thread::spawn(move || {
                    let mut request = [0; 4096];
                    let mut next = |socket: &mut std::net::TcpStream| {
                        let read = socket.read(&mut request).unwrap_or(0);
                        String::from_utf8_lossy(&request[..read]).into_owned()
                    };
                    // Which server it is, asked on the same connection before anything else.
                    let mut request = next(&mut socket);
                    if request.contains("/.well-known/") {
                        let body = r#"{"environmentId":"e","label":"l"}"#;
                        let _ = write!(
                            socket,
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}",
                            body.len()
                        );
                        request = next(&mut socket);
                    }
                    if request.is_empty() {
                        return;
                    }
                    let path = request.split(' ').nth(1).unwrap_or_default();
                    let (name, _) = path.split_once('?').unwrap_or((path, ""));
                    let name = name.rsplit('/').next().unwrap_or_default().to_owned();
                    log.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(name.clone());
                    let (status, body) = match name.as_str() {
                        "stream.avcc" => (video.status, video.body),
                        "stream.mjpeg" => ("200 OK", part("jpeg").into_bytes()),
                        "screenshot" => ("200 OK", b"png".to_vec()),
                        _ => ("404 Not Found", Vec::new()),
                    };
                    let head = format!("HTTP/1.1 {status}\r\nConnection: close\r\n\r\n");
                    let _ = socket.write_all(head.as_bytes());
                    let _ = socket.write_all(&body);
                    if name == "stream.avcc" && status == "200 OK" {
                        // Held open until the app hangs up.
                        let _ = socket.read(&mut [0; 1]);
                    }
                });
            }
        });
        (origin, asked)
    }

    /// Watches a device of the server until something of it matches, and returns what was drawn,
    /// painted and said until then, and what the server was asked.
    async fn watch(video: Avcc, kind: HostKind, until: &str) -> (Vec<String>, Vec<String>) {
        let (origin, asked) = server(video);
        let (seen, mut all) = mpsc::unbounded_channel::<String>();
        let (painted, drawn, told) = (seen.clone(), seen.clone(), seen);
        let target = Target {
            host: "h".into(),
            device: "d".into(),
        };
        let screen = Screen::of(
            &target,
            Platform::Ios,
            kind,
            Arc::new(move |bytes, turn| {
                let bytes = String::from_utf8_lossy(bytes);
                let _ = painted.send(format!("paint {bytes} {turn}"));
                Some((1, 1))
            }),
            Arc::new(move |width, height, rgba, turn| {
                assert_eq!(rgba.len(), (width * height * 4) as usize);
                let _ = drawn.send(format!("draw {width}x{height} {turn}"));
                (width, height)
            }),
        );
        let session = crate::Session {
            origin,
            environment_id: "e".into(),
            label: "l".into(),
            token: "t".into(),
        };
        let tell: Tell = Arc::new(move |one| {
            if let Seen::Said(value) = one
                && value["type"] == "video"
            {
                let _ = told.send(format!("said {value}"));
            }
        });
        let (_socket, inbox) = mpsc::unbounded_channel();
        let mut gate = crate::keys::Gate::new(session, crate::Trust::default());
        gate.open(gate.routes()[0].clone());
        let running = tokio::spawn(run(gate.keys(), screen, inbox, tell));
        let mut got = Vec::new();
        let found = timeout(Duration::from_secs(20), async {
            while let Some(one) = all.recv().await {
                let found = one.starts_with(until);
                got.push(one);
                if found {
                    break;
                }
            }
        });
        found
            .await
            .unwrap_or_else(|_| panic!("no {until} in {got:?}"));
        running.abort();
        let asked = asked.lock().unwrap_or_else(PoisonError::into_inner).clone();
        (got, asked)
    }

    fn ok(body: Vec<u8>) -> Avcc {
        Avcc {
            status: "200 OK",
            body,
        }
    }

    #[tokio::test]
    async fn a_simulator_is_seen_as_video() {
        let body = avcc_of(SCREEN);
        let (got, asked) = watch(ok(body), HostKind::Local, "draw").await;
        assert_eq!(
            got.last().map(String::as_str),
            Some("draw 96x200 0"),
            "{got:?}"
        );
        assert!(asked.contains(&"stream.avcc".to_owned()), "{asked:?}");
        assert!(!asked.contains(&"screenshot".to_owned()), "{asked:?}");
        // The look that lets the simulator take input.
        assert!(asked.contains(&"stream.mjpeg".to_owned()), "{asked:?}");
    }

    #[tokio::test]
    async fn a_simulator_whose_video_is_refused_or_unread_has_mjpeg() {
        let locked = Avcc {
            status: "409 Conflict",
            body: Vec::new(),
        };
        let (got, _) = watch(locked, HostKind::Local, "paint jpeg").await;
        assert!(!got.iter().any(|one| one.starts_with("said")), "{got:?}");
        let nonsense = [chunk(1, &[9, 9, 9, 9, 9, 9, 9]), chunk(2, &[1, 2])].concat();
        watch(ok(nonsense), HostKind::Local, "paint jpeg").await;
    }

    #[tokio::test]
    async fn a_pool_says_why_it_has_screenshots_and_when_the_lease_is_over() {
        let locked = Avcc {
            status: "409 Conflict",
            body: Vec::new(),
        };
        let (got, asked) = watch(locked, HostKind::Simlock, "paint png").await;
        assert!(
            got.iter()
                .any(|one| one.contains("this device sends WebRTC only")),
            "{got:?}"
        );
        assert!(!asked.contains(&"stream.mjpeg".to_owned()), "{asked:?}");
        let end = chunk(7, br#"{"reason":"it ran out"}"#);
        let (got, _) = watch(ok(end), HostKind::Simlock, "said").await;
        assert!(got[0].contains("Device lease ended: it ran out"), "{got:?}");
    }
}
