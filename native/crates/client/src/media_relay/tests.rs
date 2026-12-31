//! What is asked of a server that counts it, and what a player gets.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use serde_json::json;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::Semaphore;

use super::*;
use crate::keys::{Gate, Route};
use crate::store::Session;
use crate::transport::Trust;

const BLOCKS: u64 = 120;
/// The last block is a short one.
const SIZE: u64 = BLOCKS * BLOCK - 5;
const PATH: &str = "/api/assets/signed/run.mp4";

/// A server with one file, whose bytes say where they stand and which state of the file they are of.
#[derive(Default)]
struct There {
    state: AtomicU64,
    says_state: AtomicBool,
    is_gone: AtomicBool,
    /// The ranges it was asked for.
    asked: Mutex<Vec<String>>,
    /// While it is there, every block after the first of an answer needs a permit.
    held: Mutex<Option<Arc<Semaphore>>>,
}

fn byte(state: u64, at: u64) -> u8 {
    u8::try_from((at / 7 + at / BLOCK + state * 101) % 251).unwrap()
}

fn bytes(state: u64, first: u64, last: u64) -> Vec<u8> {
    (first..=last).map(|at| byte(state, at)).collect()
}

impl There {
    fn answer(&self, request: &Request<Incoming>) -> Response<Body> {
        let whole = |words: Vec<u8>| http_body_util::Full::new(Bytes::from(words));
        if request.uri().path() != PATH {
            let who = json!({"environmentId": "mine", "label": "A box", "orchestrationProtocolVersion": 2});
            let who = whole(who.to_string().into_bytes());
            return Response::new(who.map_err(|never| match never {}).boxed_unsync());
        }
        let range = request.headers()[header::RANGE].to_str().unwrap();
        lock(&self.asked).push(range.trim_start_matches("bytes=").to_owned());
        if self.is_gone.load(Ordering::SeqCst) {
            return bare(StatusCode::NOT_FOUND);
        }
        let (first, last) = wanted(request.headers(), SIZE).unwrap().unwrap();
        let state = self.state.load(Ordering::SeqCst);
        let held = lock(&self.held).clone();
        let parts = futures_util::stream::unfold(first, move |at| {
            let held = held.clone();
            async move {
                if at > last {
                    return None;
                }
                if at > first
                    && let Some(held) = held
                {
                    held.acquire().await.unwrap().forget();
                }
                let end = (at + BLOCK - 1).min(last);
                let part = Frame::data(Bytes::from(bytes(state, at, end)));
                Some((Ok::<_, Broken>(part), end + 1))
            }
        });
        let mut answer = Response::new(StreamBody::new(parts).boxed_unsync());
        *answer.status_mut() = StatusCode::PARTIAL_CONTENT;
        let told = answer.headers_mut();
        let range = format!("bytes {first}-{last}/{SIZE}");
        told.insert(header::CONTENT_RANGE, range.parse().unwrap());
        told.insert(header::CONTENT_LENGTH, (last + 1 - first).into());
        if self.says_state.load(Ordering::SeqCst) {
            // As talia's server says it of a file on its disk, where it gives no `ETag`.
            told.insert(film::REVISION, state.into());
        }
        answer
    }

    fn times(&self) -> usize {
        lock(&self.asked).len()
    }
}

struct Stage {
    there: Arc<There>,
    gate: Gate,
    relay: Relay,
    _folder: tempfile::TempDir,
}

impl Stage {
    /// A client that is connected to the server, which is reached at `saved`.
    async fn at(saved: &str, most: u64) -> Self {
        let there = Arc::new(There::default());
        there.says_state.store(true, Ordering::SeqCst);
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let serving = Arc::clone(&there);
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let there = Arc::clone(&serving);
                let answers = service_fn(move |request| {
                    let answer = there.answer(&request);
                    async move { Ok::<_, Infallible>(answer) }
                });
                let serving = hyper::server::conn::http1::Builder::new()
                    .serve_connection(TokioIo::new(socket), answers);
                tokio::spawn(serving);
            }
        });
        let session = Session {
            origin,
            environment_id: "mine".to_owned(),
            label: "A box".to_owned(),
            token: "made-up".into(),
        };
        let route = Route::paired(saved, session);
        let mut gate = Gate::by(route.clone(), Vec::new(), Trust::default());
        gate.open(route);
        let folder = tempfile::tempdir().unwrap();
        let room = Room::new(most, vec![folder.path().to_owned()]);
        Self {
            there,
            gate,
            relay: Relay::within(room),
            _folder: folder,
        }
    }

    async fn new() -> Self {
        Self::at("http://box.example", 1 << 30).await
    }

    async fn open(&self, of: Value) -> String {
        let played = self.relay.open(&self.gate.keys(), PATH, &of).await.unwrap();
        assert_eq!(played.size, Some(SIZE));
        played.address
    }

    /// Until all of it is here.
    async fn whole(&self) {
        let whole = async {
            while !self.relay.room.used().is_multiple_of(BLOCKS * BLOCK) {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        within(whole).await;
    }
}

fn file() -> Value {
    json!({"_tag": "media-file", "threadId": "t", "path": "/tmp/run.mp4"})
}

async fn within<T>(what: impl Future<Output = T>) -> T {
    let what = tokio::time::timeout(Duration::from_secs(20), what).await;
    what.expect("in time")
}

/// A player's request, whose answer is still to be read.
async fn ask(address: &str, range: &str) -> TcpStream {
    let rest = address.strip_prefix("http://").unwrap();
    let (at, path) = rest.split_once('/').unwrap();
    let mut socket = TcpStream::connect(at).await.unwrap();
    let asked = format!(
        "GET /{path} HTTP/1.1\r\nHost: {at}\r\nRange: bytes={range}\r\nConnection: close\r\n\r\n"
    );
    socket.write_all(asked.as_bytes()).await.unwrap();
    socket
}

/// The status and the body.
async fn play(address: &str, range: &str) -> (u16, Vec<u8>) {
    let mut answer = Vec::new();
    let mut socket = ask(address, range).await;
    // One that breaks off is read as far as it came.
    let _ = within(socket.read_to_end(&mut answer)).await;
    let head = { answer.windows(4) }.position(|four| four == b"\r\n\r\n");
    let body = answer.split_off(head.expect("a head") + 4);
    let head = String::from_utf8(answer).unwrap().to_lowercase();
    let status: u16 = head[9..12].parse().unwrap();
    // The system's player goes by it.
    assert!(status != 206 || head.contains("content-type: video/mp4\r\n"));
    (status, body)
}

#[tokio::test]
async fn a_part_that_was_played_is_not_asked_for_again() {
    let stage = Stage::new().await;
    let address = stage.open(file()).await;
    let (from, to) = (10 * BLOCK + 3, 14 * BLOCK);
    let there = &stage.there;
    let played = play(&address, &format!("{from}-{to}")).await;
    assert_eq!(played, (206, bytes(0, from, to)));
    let asked = there.times();
    assert_eq!(play(&address, &format!("{from}-{to}")).await, played);
    let inside = play(&address, &format!("{}-{}", from + 9, to - 9)).await;
    assert_eq!(inside, (206, bytes(0, from + 9, to - 9)));
    // Its beginning came with the question whether it is there.
    assert_eq!(play(&address, "0-1").await, (206, bytes(0, 0, 1)));
    assert_eq!(there.times(), asked);

    // Only what is missing.
    let (status, body) = play(&address, &format!("{}-{}", 8 * BLOCK, 17 * BLOCK - 1)).await;
    assert_eq!((status, body), (206, bytes(0, 8 * BLOCK, 17 * BLOCK - 1)));
    let missing = [(8, 10), (15, 17)].map(|(a, b)| format!("{}-{}", a * BLOCK, b * BLOCK - 1));
    assert_eq!(lock(&there.asked)[asked..], missing);

    // The same file at the server's next address, and to its end.
    let again = stage.open(file()).await;
    assert_ne!(again, address);
    let asked = there.times();
    assert_eq!(play(&again, &format!("{from}-{to}")).await, played);
    assert_eq!(there.times(), asked);
    let end = SIZE - 3;
    assert_eq!(play(&again, "-3").await, (206, bytes(0, end, SIZE - 1)));
    assert_eq!(play(&again, &format!("{SIZE}-")).await.0, 416);
}

#[tokio::test]
async fn the_rest_comes_once_it_is_started_and_not_before() {
    let stage = Stage::new().await;
    let address = stage.open(file()).await;
    play(&address, &format!("0-{}", 3 * BLOCK - 1)).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(stage.relay.room.used(), 3 * BLOCK);

    let open = Arc::new(());
    stage.relay.play(&address, Arc::downgrade(&open));
    stage.whole().await;
    let asked = stage.there.times();
    assert_eq!(play(&address, "0-").await, (206, bytes(0, 0, SIZE - 1)));
    assert_eq!(stage.there.times(), asked);
}

#[tokio::test]
async fn it_goes_on_when_the_player_hangs_up_until_the_file_is_put_away() {
    let stage = Stage::new().await;
    let address = stage.open(file()).await;
    let line = Arc::new(Semaphore::new(0));
    *lock(&stage.there.held) = Some(Arc::clone(&line));
    let open = Arc::new(());
    stage.relay.play(&address, Arc::downgrade(&open));
    let mut player = ask(&address, "0-").await;
    within(player.read_exact(&mut [0; 200])).await.unwrap();
    drop(player);
    line.add_permits(5);
    let used = |blocks: u64| {
        let room = Arc::clone(&stage.relay.room);
        async move {
            while room.used() < blocks * BLOCK {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        }
    };
    within(used(6)).await;
    drop(open);
    // The one that is under way is the last.
    line.add_permits(100);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(stage.relay.room.used() < 30 * BLOCK);
    assert_eq!(stage.there.times(), 2);
}

#[tokio::test]
async fn what_is_got_ahead_gives_way_to_a_jump() {
    let stage = Stage::new().await;
    let address = stage.open(file()).await;
    *lock(&stage.there.held) = Some(Arc::new(Semaphore::new(0)));
    let open = Arc::new(());
    stage.relay.play(&address, Arc::downgrade(&open));
    let began = async {
        while stage.there.times() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    within(began).await;
    // Dragged along: each jump is given up for the next. The line is stuck for all but the last.
    let film = Arc::clone(&lock(&stage.relay.films)[0]);
    for at in [30, 60, 90] {
        let mut jump = ask(&address, &format!("{}-", at * BLOCK)).await;
        within(jump.read_exact(&mut [0; 100])).await.unwrap();
        // This one's, and that of the one before until its player is seen to be gone.
        let few = async {
            while film.streams() > 2 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        within(few).await;
    }
    *lock(&stage.there.held) = None;
    let range = format!("{}-{}", 110 * BLOCK, 111 * BLOCK);
    let body = bytes(0, 110 * BLOCK, 111 * BLOCK);
    assert_eq!(play(&address, &range).await, (206, body));
}

/// The range of the blocks from `from` on, before `until`.
fn blocks(from: u64, until: u64) -> String {
    format!("{}-{}", from * BLOCK, until * BLOCK - 1)
}

#[tokio::test]
async fn beside_other_places_a_piece_is_asked_for_alone() {
    let stage = Stage::new().await;
    let address = stage.open(file()).await;
    *lock(&stage.there.held) = Some(Arc::new(Semaphore::new(0)));
    let open = Arc::new(());
    stage.relay.play(&address, Arc::downgrade(&open));
    // Two places to the end, and both wait for more.
    let mut others = Vec::new();
    for at in [70, 100] {
        let mut other = ask(&address, &format!("{}-", at * BLOCK)).await;
        within(other.read_exact(&mut [0; 200])).await.unwrap();
        others.push(other);
    }
    *lock(&stage.there.held) = None;
    let asked = stage.there.times();
    let pieces: Vec<String> = { (20..60).step_by(4) }
        .map(|at| blocks(at, at + 4))
        .collect();
    for (piece, at) in pieces.iter().zip((20..).step_by(4)) {
        let body = bytes(0, at * BLOCK, (at + 4) * BLOCK - 1);
        assert_eq!(play(&address, piece).await, (206, body));
    }
    // One for each, to its end and no further.
    assert_eq!(lock(&stage.there.asked)[asked..], pieces);
    // They are kept.
    assert_eq!(play(&address, &blocks(20, 60)).await.0, 206);
    assert_eq!(stage.there.times(), asked + pieces.len());
}

#[tokio::test]
async fn playing_on_does_not_fall_apart_into_small_requests() {
    let pieces = async |address: &str| {
        for at in (0..60).step_by(4) {
            let body = bytes(0, at * BLOCK, (at + 4) * BLOCK - 1);
            assert_eq!(play(address, &blocks(at, at + 4)).await, (206, body));
        }
    };
    let open = Arc::new(());
    // 15 pieces, one after the other: the beginning came with the address, the rest with one more, or a few
    // where the disk is slower than the line.
    let stage = Stage::new().await;
    let address = stage.open(file()).await;
    stage.relay.play(&address, Arc::downgrade(&open));
    pieces(&address).await;
    assert!(stage.there.times() <= 5, "{:?}", lock(&stage.there.asked));

    // Also while the player has another request open and reads nothing from it.
    let stage = Stage::new().await;
    let address = stage.open(file()).await;
    stage.relay.play(&address, Arc::downgrade(&open));
    let film = Arc::clone(&lock(&stage.relay.films)[0]);
    let mut idle = film.reader(PATH, 80 * BLOCK, SIZE - 1);
    within(idle.next()).await.unwrap().unwrap();
    pieces(&address).await;
    assert!(stage.there.times() <= 10, "{:?}", lock(&stage.there.asked));

    // And in one go, while another place waits for more.
    let stage = Stage::new().await;
    let address = stage.open(file()).await;
    *lock(&stage.there.held) = Some(Arc::new(Semaphore::new(0)));
    stage.relay.play(&address, Arc::downgrade(&open));
    let mut other = ask(&address, &format!("{}-", 100 * BLOCK)).await;
    within(other.read_exact(&mut [0; 200])).await.unwrap();
    *lock(&stage.there.held) = None;
    let asked = stage.there.times();
    let range = format!("{}-", 10 * BLOCK);
    let mut long = ask(&address, &range).await;
    within(long.read_exact(&mut vec![0; 80 * 16 * 1024]))
        .await
        .unwrap();
    let came = lock(&stage.there.asked)[asked..].to_vec();
    assert_eq!(came[0], blocks(10, 100));
    assert!(came.len() <= 4, "{came:?}");
}

#[tokio::test]
async fn a_second_request_is_not_held_up_by_one_that_reads_no_further() {
    let stage = Stage::new().await;
    stage.open(file()).await;
    let film = Arc::clone(&lock(&stage.relay.films)[0]);
    let mut slow = film.reader(PATH, 0, SIZE - 1);
    for _ in 0..2 {
        within(slow.next()).await.unwrap().unwrap();
    }
    // What is got for it waits a little before it.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let at = stage.relay.room.used() + 5 * BLOCK;
    let mut other = film.reader(PATH, at, SIZE - 1);
    let came = within(other.next()).await.unwrap().unwrap();
    assert!(came.starts_with(&bytes(0, at, at + BLOCK - 1)));
}

#[tokio::test]
async fn only_of_the_last_that_was_started_the_rest_is_got_over_all_servers() {
    let stage = Stage::new().await;
    let other = Relay::within(Arc::clone(&stage.relay.room));
    let address = stage.open(file()).await;
    let line = Arc::new(Semaphore::new(0));
    *lock(&stage.there.held) = Some(Arc::clone(&line));
    let open = Arc::new(());
    stage.relay.play(&address, Arc::downgrade(&open));
    let began = async {
        while stage.there.times() < 2 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    within(began).await;
    *lock(&stage.there.held) = None;
    let there = other.open(&stage.gate.keys(), PATH, &file()).await.unwrap();
    other.play(&there.address, Arc::downgrade(&open));
    line.add_permits(100);
    let film = |relay: &Relay| Arc::clone(&lock(&relay.films)[0]);
    let (first, second) = (film(&stage.relay), film(&other));
    let quiet = async {
        while first.streams() + second.streams() > 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    within(quiet).await;
    // The first stopped at the next part that came.
    assert!(stage.relay.room.used() < (BLOCKS + 10) * BLOCK);
    assert!(stage.relay.room.used() >= BLOCKS * BLOCK);
}

#[tokio::test]
async fn a_file_that_was_written_again_is_not_mixed_with_what_it_was() {
    let stage = Stage::new().await;
    let address = stage.open(file()).await;
    let first = format!("0-{}", 4 * BLOCK - 1);
    let old = play(&address, &first).await;
    assert_eq!(old, (206, bytes(0, 0, 4 * BLOCK - 1)));
    stage.there.state.store(1, Ordering::SeqCst);
    // What is missing would be of the new one: this address ends, also for what is here.
    let (status, body) = play(&address, &format!("{}-", 2 * BLOCK)).await;
    assert!(body.len() as u64 <= 2 * BLOCK, "{status}");
    assert_eq!(body, bytes(0, 2 * BLOCK, 2 * BLOCK + body.len() as u64 - 1));
    assert_eq!(play(&address, &first).await, (410, Vec::new()));
    let anew = stage.open(file()).await;
    assert_eq!(play(&anew, "0-").await, (206, bytes(1, 0, SIZE - 1)));
    assert_eq!(play(&address, &first).await, (410, Vec::new()));
}

#[tokio::test]
async fn only_what_cannot_change_unseen_is_kept_and_nothing_of_this_computers_own_server() {
    let stage = Stage::new().await;
    stage.there.says_state.store(false, Ordering::SeqCst);
    let twice = async |stage: &Stage, of| {
        let address = stage.open(of).await;
        let asked = stage.there.times();
        for _ in 0..2 {
            assert_eq!(play(&address, "40000-50000").await.0, 206);
        }
        stage.there.times() - asked
    };
    assert_eq!(twice(&stage, file()).await, 2);
    let sent = json!({"_tag": "attachment", "attachmentId": "a"});
    assert_eq!(twice(&stage, sent).await, 1);

    let own = Stage::at("http://127.0.0.1:3773", 1 << 30).await;
    assert_eq!(twice(&own, file()).await, 2);
    assert_eq!(own.relay.room.used(), 0);
}

#[tokio::test]
async fn one_larger_than_the_room_is_played_to_its_end_within_it() {
    let stage = Stage::at("http://box.example", 16 * BLOCK).await;
    let address = stage.open(file()).await;
    let open = Arc::new(());
    stage.relay.play(&address, Arc::downgrade(&open));
    assert_eq!(play(&address, "0-").await, (206, bytes(0, 0, SIZE - 1)));
    assert!(stage.relay.room.used() <= 16 * BLOCK);
    // Where nothing can be kept at all it is passed on as it comes.
    let none = Stage::at("http://box.example", 0).await;
    let address = none.open(file()).await;
    assert_eq!(play(&address, "0-").await, (206, bytes(0, 0, SIZE - 1)));
}

#[tokio::test]
async fn the_server_is_asked_first_once_its_signature_may_have_ended() {
    let stage = Stage::new().await;
    let address = stage.open(file()).await;
    assert_eq!(play(&address, "0-9").await.0, 206);
    let files = Arc::clone(&lock(&stage.relay.open).files);
    lock(&files)[0].since = SystemTime::now() - SURE;
    let asked = stage.there.times();
    assert_eq!(play(&address, "0-9").await.0, 206);
    assert_eq!(stage.there.times(), asked + 1);
    stage.there.is_gone.store(true, Ordering::SeqCst);
    assert_eq!(play(&address, "0-9").await, (404, Vec::new()));
}

#[tokio::test]
async fn nothing_is_left_when_the_client_is_gone() {
    let stage = Stage::new().await;
    let address = stage.open(file()).await;
    let room = Arc::clone(&stage.relay.room);
    let open = Arc::new(());
    stage.relay.play(&address, Arc::downgrade(&open));
    stage.whole().await;
    // Signed out, or the server was removed.
    drop(stage.relay);
    let gone = async {
        while room.used() > 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    within(gone).await;
    let at = { address.strip_prefix("http://") }.and_then(|rest| rest.split('/').next());
    let refused = async { while TcpStream::connect(at.unwrap()).await.is_ok() {} };
    within(refused).await;
}

#[test]
fn a_file_is_told_by_its_ending() {
    let of = |path| kind_of(path);
    assert_eq!(
        of("/api/assets/t.s/Clip%201.MP4?x=.mp3"),
        (".mp4".to_owned(), "video/mp4")
    );
    assert_eq!(of("/a/b.m4a").1, "audio/mp4");
    assert_eq!(of("/a/b.exe"), (String::new(), "application/octet-stream"));
    assert_eq!(of("/a.mp4/b").0, "");
}

#[tokio::test]
async fn who_reads_in_parts_is_told_which_state_of_the_file_each_is_of() {
    let head = async |address: &str| {
        let mut answer = Vec::new();
        let mut socket = ask(address, "20-29").await;
        within(socket.read_to_end(&mut answer)).await.unwrap();
        String::from_utf8_lossy(&answer).to_lowercase()
    };
    // Kept, and passed on from this computer's own server.
    let own = Stage::at("http://127.0.0.1:3773", 1 << 30).await;
    for (stage, status) in [(Stage::new().await, "410"), (own, "206")] {
        stage.there.state.store(7, Ordering::SeqCst);
        let address = stage.open(file()).await;
        let said = head(&address).await;
        assert!(said.contains("\r\nx-talia-file-revision: 7\r\n"), "{said}");
        stage.there.state.store(8, Ordering::SeqCst);
        // Past what is kept.
        let mut answer = Vec::new();
        let mut socket = ask(&address, &format!("{}-", 100 * BLOCK)).await;
        within(socket.read_to_end(&mut answer)).await.unwrap();
        let said = String::from_utf8_lossy(&answer).to_lowercase();
        assert_eq!(&said[9..12], status);
        let is_new = said.contains("\r\nx-talia-file-revision: 8\r\n");
        assert_eq!(is_new, status == "206");
    }
}
