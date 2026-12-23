//! What a guest may cost this server: what is read, stored and asked of the
//! database before a request is refused, and what stays open after it is not.
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use futures_util::FutureExt as _;
use futures_util::stream::BoxStream;
use serde_json::json;
use talia_app::{Need, PublicHost, ServerOptions, Want};
use talia_contracts::ServerSettings;
use talia_kernel::testing::{FakeReads, FakeSink};
use talia_kernel::{
    AttachmentTexts, DispatchError, DispatchOptions, Dispatched, Dispatcher, Env, EventSink as _,
    SettingsReader, ThreadGuard, Write,
};
use talia_model::{Command, Thread, ThreadId, ThreadRecords};
use talia_prims::{ManualClock, SeededRandom, Uuids};
use talia_store::{Options, StateDir, Store};
use talia_thread_stream::CommandOutputHub;
use talia_thread_stream::shared::SharedThreads;
use tempfile::TempDir;
use tokio::sync::{mpsc, watch};
use tower_service::Service as _;

use super::*;
use crate::credentials::Credentials;
use crate::images::SentReplies;
use crate::limits::{ANSWERS, Kind, Limits, STREAMS, TURNS};
use crate::service::{GRACE, RECHECK};

const THREAD: &str = "thread:example";
const SHARE: &str = "share-one";
const COMMAND: &str = "item:command:1";
const MB: usize = 1024 * 1024;

fn changes_of(changes: watch::Receiver<bool>) -> BoxStream<'static, ()> {
    let each = stream::unfold(changes, |mut changes| async move {
        changes.changed().await.ok()?;
        Some(((), changes))
    });
    each.boxed()
}

/// Guest links switched on and off, and the tunnel's name.
struct Lab(watch::Sender<bool>);

impl SettingsReader for Lab {
    fn current(&self) -> Arc<ServerSettings> {
        let on = *self.0.borrow();
        Arc::new(serde_json::from_value(json!({ "guestSharingEnabled": on })).unwrap())
    }
    fn changes(&self) -> BoxStream<'static, ()> {
        changes_of(self.0.subscribe())
    }
}

impl PublicHost for Lab {
    fn configured(&self) -> Option<String> {
        self.serving()
    }
    fn serving(&self) -> Option<String> {
        Some("guest.example.org".to_owned())
    }
}

/// Takes or refuses every command, and writes down what is asked of it, with
/// the files that are stored by then.
struct Engine {
    folder: PathBuf,
    takes: AtomicBool,
    /// The message is dismissed while the text is taken out of its files.
    dismisses: AtomicBool,
    asked: Mutex<Vec<(&'static str, usize)>>,
}

impl Engine {
    fn stored(&self) -> usize {
        std::fs::read_dir(&self.folder).map_or(0, Iterator::count)
    }
    fn note(&self, what: &'static str) {
        self.asked.lock().unwrap().push((what, self.stored()));
    }
    fn asked(&self) -> Vec<(&'static str, usize)> {
        std::mem::take(&mut *self.asked.lock().unwrap())
    }
}

#[async_trait::async_trait]
impl Dispatcher for Engine {
    async fn lock_thread(&self, _: &ThreadId) -> ThreadGuard {
        unreachable!("no guest's request holds a lock")
    }

    async fn dispatch(
        &self,
        command: Command,
        _: DispatchOptions,
    ) -> Result<Dispatched, DispatchError> {
        self.note(command.kind());
        if !self.takes.load(Ordering::SeqCst) {
            return Err(DispatchError::rejected(&command, "no"));
        }
        Ok(Dispatched {
            sequence: 1,
            events: Vec::new(),
            replayed: false,
        })
    }
}

#[async_trait::async_trait]
impl AttachmentTexts for Engine {
    async fn prepare(&self, _: &[ChatAttachment]) {
        self.note("text");
        if self.dismisses.load(Ordering::SeqCst) {
            for file in std::fs::read_dir(&self.folder).unwrap() {
                let file = file.unwrap().path();
                std::fs::remove_file(&file).unwrap();
                std::fs::write(file.with_extension("txt.txt"), "late").unwrap();
            }
        }
    }
}

struct World {
    shares: Arc<Shares>,
    engine: Arc<Engine>,
    lab: Arc<Lab>,
    clock: ManualClock,
    sink: Arc<FakeSink>,
    store: Arc<Store>,
    thread: Thread,
    session: String,
    invite: String,
    _folder: TempDir,
}

/// A message that waits, with so many bytes of files.
fn waiting(id: usize, bytes: usize) -> Value {
    json!({
        "id": format!("guest-message:{id}"), "text": "x", "status": "pending",
        "submittedAt": "1970-01-01T00:00:00.000Z",
        "attachments": [{
            "type": "file", "id": format!("file-{id}"), "name": "a.txt",
            "mimeType": "text/plain", "sizeBytes": bytes,
        }],
    })
}

/// A share that Ada has joined, with these messages.
async fn world(messages: Vec<Value>) -> World {
    let thread = json!({
        "id": THREAD, "projectId": "project:example", "title": "Example",
        "providerInstanceId": "claudeAgent",
        "modelSelection": { "instanceId": "claudeAgent", "model": "claude-opus-5-5" },
        "runtimeMode": "full-access", "interactionMode": "default",
        "createdBy": "user", "creationSource": "web", "branch": null, "worktreePath": null,
        "activeProviderThreadId": null, "forkedFrom": null, "pullRequests": [],
        "lineage": {
            "parentThreadId": null, "relationshipToParent": null, "rootThreadId": THREAD,
        },
        "createdAt": "1970-01-01T00:00:00.000Z", "updatedAt": "1970-01-01T00:00:00.000Z",
        "archivedAt": null, "deletedAt": null, "settledAt": null, "settledOverride": null,
        "snoozedAt": null, "snoozedUntil": null, "lastVisitedAt": null,
        "guestShare": {
            "id": SHARE, "host": "guest.example.org", "guestName": "Ada", "messages": messages,
            "createdAt": "1970-01-01T00:00:00.000Z", "expiresAt": "1970-01-02T00:00:00.000Z",
        },
    });
    let command = json!({
        "id": COMMAND, "threadId": THREAD, "type": "command_execution", "status": "completed",
        "input": "ls", "output": "a\n", "exitCode": 0, "ordinal": 0, "title": null,
        "runId": null, "nodeId": null, "providerThreadId": null, "providerTurnId": null,
        "nativeItemRef": null, "parentItemId": null, "startedAt": "1970-01-01T00:00:00.000Z",
        "completedAt": "1970-01-01T00:00:00.000Z", "updatedAt": "1970-01-01T00:00:00.000Z",
    });
    let folder = tempfile::tempdir().unwrap();
    let state_dir = folder.path().join("userdata");
    let store = Store::open(Options::new(StateDir::new(&state_dir))).await;
    let store = Arc::new(store.unwrap());
    let rows = (thread.to_string(), command.to_string());
    let put = store.write(move |tx| {
        tx.execute(
            "INSERT INTO orchestration_v2_projection_threads (thread_id, project_id, title, \
             default_provider, runtime_mode, interaction_mode, created_at, updated_at, \
             payload_json) VALUES (?1, 'project:example', 'Example', 'claudeAgent', \
             'full-access', 'default', '1970-01-01T00:00:00.000Z', '1970-01-01T00:00:00.000Z', ?2)",
            [THREAD, &rows.0],
        )?;
        tx.execute(
            "INSERT INTO orchestration_v2_projection_turn_items (turn_item_id, thread_id, \
             ordinal, type, status, updated_at, payload_json) VALUES (?1, ?2, 0, \
             'command_execution', 'completed', '1970-01-01T00:00:00.000Z', ?3)",
            [COMMAND, THREAD, &rows.1],
        )?;
        Ok::<_, talia_store::Error>(())
    });
    put.await.unwrap();

    let random = Arc::new(SeededRandom::from_number(1));
    let manual = ManualClock::at(0);
    let clock: Arc<dyn Clock> = Arc::new(manual.clone());
    let options = Arc::new(ServerOptions {
        host: None,
        port: 0,
        base_dir: folder.path().to_owned(),
        state_dir: state_dir.clone(),
        cwd: folder.path().to_owned(),
        static_dir: None,
        no_browser: true,
        auto_bootstrap_project_from_cwd: false,
    });
    let credentials = Credentials::new(Need::ready(Arc::clone(&options)), random.clone());
    let share = SHARE.to_owned().try_into().unwrap();
    let thread: Thread = serde_json::from_value(thread).unwrap();
    let session = credentials.session(&thread.id, &share).await.unwrap();
    let invite = credentials.invite(&share).await.unwrap();
    let engine = Arc::new(Engine {
        folder: state_dir.join("attachments"),
        takes: AtomicBool::new(true),
        dismisses: AtomicBool::new(false),
        asked: Mutex::default(),
    });
    let lab = Arc::new(Lab(watch::Sender::new(true)));
    let sink = Arc::new(FakeSink::default());
    let hub = Arc::new(CommandOutputHub::default());
    let shares = Shares {
        options: Need::ready(options),
        env: Need::ready(Arc::new(Env {
            uuids: Arc::new(Uuids::new(random.clone(), Arc::clone(&clock))),
            clock,
        })),
        settings: Need::ready(lab.clone()),
        public: Need::ready(lab.clone()),
        reads: Need::ready(Arc::new(FakeReads::with(ThreadRecords::of(thread.clone())))),
        store: Need::ready(Arc::clone(&store)),
        sink: Need::ready(sink.clone()),
        dispatcher: Need::ready(engine.clone()),
        threads: Need::ready(Arc::new(SharedThreads::new(
            store.clone(),
            sink.clone(),
            hub,
        ))),
        texts: Need::ready(engine.clone()),
        providers: Want::absent(),
        random,
        credentials,
        sent: SentReplies::default(),
        limits: Limits::default(),
    };
    World {
        shares: Arc::new(shares),
        engine,
        lab,
        clock: manual,
        sink,
        store,
        thread,
        session,
        invite,
        _folder: folder,
    }
}

/// What a request's body saw when it was first read: `None` if it never was,
/// else whether somebody had vouched for its sender by then.
type Seen = Arc<Mutex<Option<bool>>>;

impl World {
    fn request(&self, route: &str, switch: &BodyDeadline) -> axum::http::request::Builder {
        Request::builder()
            .uri(format!("/api/guest/{route}"))
            .header(header::COOKIE, format!("t3_guest_{SHARE}={}", self.session))
            .extension(switch.clone())
    }

    /// A form with one text file, and its length if `declared`.
    fn form(&self, bytes: usize, declared: bool, switch: &BodyDeadline) -> (Request, Seen) {
        let field = "--part\r\nContent-Disposition: form-data; name=";
        let body = format!(
            "{field}\"shareId\"\r\n\r\n{SHARE}\r\n{field}\"text\"\r\n\r\nHello\r\n\
             {field}\"file\"; filename=\"a.txt\"\r\nContent-Type: text/plain\r\n\r\n{}\r\n\
             --part--\r\n",
            "x".repeat(bytes)
        );
        let kind = "multipart/form-data; boundary=part";
        let mut request = self
            .request(&format!("messages?share={SHARE}"), switch)
            .header(header::CONTENT_TYPE, kind);
        if declared {
            request = request.header(header::CONTENT_LENGTH, body.len());
        }
        let (body, seen) = watched(body, switch);
        (request.body(body).unwrap(), seen)
    }

    async fn submit(&self, request: Request) -> StatusCode {
        told(submit(Arc::clone(&self.shares), request).await).status()
    }
}

fn watched(body: String, switch: &BodyDeadline) -> (Body, Seen) {
    let seen = Seen::default();
    let (note, switch) = (Arc::clone(&seen), switch.clone());
    let body = stream::once(async move {
        *note.lock().unwrap() = Some(switch.vouched());
        Ok::<_, Infallible>(body)
    });
    (Body::from_stream(body), seen)
}

fn told(answer: Answer) -> Response {
    answer.unwrap_or_else(IntoResponse::into_response)
}

#[tokio::test]
async fn a_message_there_is_no_room_for_is_not_read() {
    let full = || (0..3).map(|id| waiting(id, 1)).collect();
    // Its length alone says that the files do not fit beside the others.
    for (messages, bytes, declared) in [
        (full(), 9 * MB, true),
        (full(), 1, false),
        (vec![waiting(0, 15 * MB)], 6 * MB, true),
    ] {
        let world = world(messages).await;
        for _ in 0..30 {
            let switch = BodyDeadline::default();
            let (request, seen) = world.form(bytes, declared, &switch);
            assert_eq!(world.submit(request).await, StatusCode::CONFLICT);
            assert_eq!(*seen.lock().unwrap(), None);
            assert!(!switch.vouched());
        }
        assert_eq!((world.engine.asked(), world.engine.stored()), (vec![], 0));
    }
}

/// Upstream says first what is wrong with the message itself.
#[tokio::test]
async fn a_short_message_without_room_costs_no_file_and_no_command() {
    let world = world((0..3).map(|id| waiting(id, 1)).collect()).await;
    for (text, expected) in [(" ", "empty"), ("four", "busy")] {
        let body = json!({ "shareId": SHARE, "text": text }).to_string();
        let request = world
            .request(&format!("messages?share={SHARE}"), &BodyDeadline::default())
            .header(header::CONTENT_LENGTH, body.len())
            .body(Body::from(body))
            .unwrap();
        let answer = told(submit(Arc::clone(&world.shares), request).await);
        let body = axum::body::to_bytes(answer.into_body(), MB).await.unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(body["reason"], expected);
    }
    let (request, _) = world.form(1, true, &BodyDeadline::default());
    assert_eq!(world.submit(request).await, StatusCode::CONFLICT);
    let (request, seen) = world.form(11 * MB, true, &BodyDeadline::default());
    assert_eq!(world.submit(request).await, StatusCode::BAD_REQUEST);
    assert_eq!(*seen.lock().unwrap(), None);
    assert_eq!((world.engine.asked(), world.engine.stored()), (vec![], 0));
}

#[tokio::test]
async fn files_that_turn_out_too_large_are_never_stored() {
    let world = world(vec![waiting(0, 15 * MB)]).await;
    let (request, seen) = world.form(6 * MB, false, &BodyDeadline::default());
    assert_eq!(world.submit(request).await, StatusCode::CONFLICT);
    assert!(seen.lock().unwrap().is_some());
    assert_eq!((world.engine.asked(), world.engine.stored()), (vec![], 0));
    // What fits is taken.
    let (request, _) = world.form(4 * MB, false, &BodyDeadline::default());
    assert_eq!(world.submit(request).await, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn text_is_taken_out_of_files_once_the_message_is_accepted() {
    let world = world(Vec::new()).await;
    let switch = BodyDeadline::default();
    let (request, seen) = world.form(10, true, &switch);
    assert_eq!(world.submit(request).await, StatusCode::NO_CONTENT);
    let command = "thread.guest-message.submit";
    assert_eq!(world.engine.asked(), [(command, 1), ("text", 1)]);
    // The cookie was good before the body was asked for.
    assert_eq!(*seen.lock().unwrap(), Some(true));

    world.engine.takes.store(false, Ordering::SeqCst);
    let (request, _) = world.form(10, true, &switch);
    assert_eq!(world.submit(request).await, StatusCode::CONFLICT);
    assert_eq!(world.engine.asked(), [(command, 2)]);
    assert_eq!(world.engine.stored(), 1);
}

#[tokio::test]
async fn text_that_comes_after_its_message_is_gone_does_not_stay() {
    let world = world(Vec::new()).await;
    world.engine.dismisses.store(true, Ordering::SeqCst);
    let (request, _) = world.form(10, true, &BodyDeadline::default());
    assert_eq!(world.submit(request).await, StatusCode::NO_CONTENT);
    assert_eq!(world.engine.asked().last(), Some(&("text", 1)));
    assert_eq!(world.engine.stored(), 0);
}

#[tokio::test]
async fn a_share_sends_one_message_at_a_time() {
    let world = world(Vec::new()).await;
    let (piece, pieces) = mpsc::channel::<Result<String, Infallible>>(1);
    let pieces = stream::unfold(pieces, |mut pieces| async move {
        Some((pieces.recv().await?, pieces))
    });
    let slow = world
        .request(&format!("messages?share={SHARE}"), &BodyDeadline::default())
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=part")
        .body(Body::from_stream(pieces))
        .unwrap();
    let shares = Arc::clone(&world.shares);
    let slow = tokio::spawn(async move { told(submit(shares, slow).await).status() });
    piece.send(Ok("--part\r\n".to_owned())).await.unwrap();
    // The second is only taken from the channel's one place by a reader.
    piece.send(Ok(String::new())).await.unwrap();

    let (request, seen) = world.form(10, true, &BodyDeadline::default());
    assert_eq!(world.submit(request).await, StatusCode::CONFLICT);
    assert_eq!(*seen.lock().unwrap(), None);
    // Whoever hangs up gives the place back.
    slow.abort();
    assert!(slow.await.unwrap_err().is_cancelled());
    let (request, _) = world.form(10, true, &BodyDeadline::default());
    assert_eq!(world.submit(request).await, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn a_link_that_was_used_costs_no_command() {
    let world = world(Vec::new()).await;
    let switch = BodyDeadline::default();
    let body = json!({ "credential": world.invite, "name": "Eve" }).to_string();
    let (body, seen) = watched(body, &switch);
    let request = world.request("redeem", &switch).body(body).unwrap();
    let answer = redeem(Arc::clone(&world.shares), request).await;
    assert!(matches!(answer, Err(Refusal::Used)));
    assert_eq!(world.engine.asked(), []);
    // Its sender is a stranger while the body is on its way.
    assert_eq!(*seen.lock().unwrap(), Some(false));
}

#[tokio::test]
async fn a_share_has_so_many_streams_open_and_its_guest_is_known() {
    let world = world(Vec::new()).await;
    let ask = async |route: String, cookie: bool| {
        let switch = BodyDeadline::default();
        let mut request = world.request(&route, &switch).body(Body::empty()).unwrap();
        if !cookie {
            request.headers_mut().remove(header::COOKIE);
        }
        let mut answer = match route.starts_with("stream") {
            true => reads(&world.shares, stream_thread),
            false => reads(&world.shares, command_output),
        };
        let answer = answer.call(request).await.unwrap();
        (answer, switch.vouched())
    };
    let routes = [
        format!("stream?share={SHARE}"),
        format!("command-output?share={SHARE}&item={COMMAND}"),
    ];
    let mut open = Vec::new();
    for route in routes.iter().cycle().take(STREAMS) {
        let (answer, known) = ask(route.clone(), true).await;
        assert_eq!((answer.status(), known), (StatusCode::OK, true), "{route}");
        open.push(answer);
    }
    for route in &routes {
        let (answer, known) = ask(route.clone(), true).await;
        let expected = (StatusCode::TOO_MANY_REQUESTS, false);
        assert_eq!((answer.status(), known), expected, "{route}");
        let (answer, known) = ask(route.clone(), false).await;
        let expected = (StatusCode::FORBIDDEN, false);
        assert_eq!((answer.status(), known), expected, "{route}");
    }
    // One that is closed makes room.
    open.pop();
    let (answer, _) = ask(routes[0].clone(), true).await;
    assert_eq!(answer.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_stream_ends_when_guest_links_are_switched_off() {
    let world = world(Vec::new()).await;
    let request = world
        .request(&format!("stream?share={SHARE}"), &BodyDeadline::default())
        .body(Body::empty())
        .unwrap();
    let parts = request.into_parts().0;
    let answer = told(stream_thread(Arc::clone(&world.shares), parts).await);
    let mut body = answer.into_body().into_data_stream();
    let mut read = String::new();
    while !read.contains("\"type\":\"thread\"") {
        read += &String::from_utf8_lossy(&body.next().await.unwrap().unwrap());
    }
    // It stays open, whatever is still on its way, such as the heartbeat.
    while let Some(more) = body.next().now_or_never() {
        assert!(more.is_some(), "it ended by itself");
    }
    // The clock stands still, so it is not the look every half minute.
    world.lab.0.send_replace(false);
    let rest: Vec<_> = body.collect().await;
    assert!(rest.iter().all(Result::is_ok));
}

impl World {
    fn read(&self, route: &str, switch: &BodyDeadline) -> impl Future<Output = Response> + use<> {
        let request = self
            .request(&format!("{route}?share={SHARE}"), switch)
            .body(Body::empty())
            .unwrap();
        let mut route = match route {
            "stream" => reads(&self.shares, stream_thread),
            _ => reads(&self.shares, joined),
        };
        async move { route.call(request).await.unwrap() }
    }

    fn answers(&self) -> usize {
        let share = SHARE.to_owned().try_into().unwrap();
        self.shares.limits.taken(&share, Kind::Answer)
    }
}

/// Lets everything run that can.
async fn rest() {
    for _ in 0..200 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn what_a_guest_reads_is_counted_until_it_ends_though_they_hang_up() {
    let world = world(Vec::new()).await;
    // Nothing is read from the database until these end.
    let mut held = Vec::new();
    let mut readers = Vec::new();
    for _ in 0..16 {
        let (free, wait) = std::sync::mpsc::channel::<()>();
        let store = Arc::clone(&world.store);
        held.push(free);
        readers.push(tokio::spawn(async move {
            let hold = move |_: &talia_store::rusqlite::Connection| {
                let _ = wait.recv();
                Ok::<_, talia_store::Error>(())
            };
            store.read(hold).await.unwrap();
        }));
    }
    rest().await;
    for hung_up in 1..=10 {
        let asked = tokio::spawn(world.read("stream", &BodyDeadline::default()));
        rest().await;
        asked.abort();
        assert!(asked.await.unwrap_err().is_cancelled());
        rest().await;
        assert_eq!(world.answers(), TURNS.min(hung_up));
    }
    let next = tokio::spawn(world.read("session", &BodyDeadline::default()));
    rest().await;
    // Even what needs no database waits for its turn.
    assert!(!next.is_finished());
    drop(held);
    assert_eq!(next.await.unwrap().status(), StatusCode::NO_CONTENT);
    for reader in readers {
        reader.await.unwrap();
    }
    while world.answers() > 0 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn a_share_has_so_many_answers_at_once_whatever_is_asked() {
    let world = world(Vec::new()).await;
    let share = SHARE.to_owned().try_into().unwrap();
    let take = || world.shares.limits.take(&share, Kind::Answer).unwrap();
    let mut taken: Vec<_> = (0..ANSWERS).map(|_| take()).collect();
    let refused = StatusCode::TOO_MANY_REQUESTS;
    let switch = BodyDeadline::default();
    for route in ["session", "stream"] {
        assert_eq!(world.read(route, &switch).await.status(), refused);
    }
    let (message, _) = world.form(10, true, &switch);
    assert_eq!(world.submit(message).await, refused);
    let join = json!({ "credential": world.invite, "name": "Eve" }).to_string();
    let join = world.request("redeem", &switch).body(join.into()).unwrap();
    let answer = redeem(Arc::clone(&world.shares), join).await;
    assert_eq!(told(answer).status(), refused);
    assert!(!switch.vouched());

    taken.pop();
    let answer = world.read("session", &switch).await;
    assert_eq!(answer.status(), StatusCode::NO_CONTENT);
    // A guest is no stranger, and no user who may stop reading either.
    assert!(switch.vouched() && !switch.pauses_allowed());
    // The place goes with the connection, not with the answer.
    assert_eq!(world.answers(), ANSWERS);
    drop(switch.take_pass());
    assert_eq!(world.answers(), ANSWERS - 1);
}

#[tokio::test]
async fn what_a_command_printed_is_read_in_turn() {
    let world = world(Vec::new()).await;
    // Still running, so its stream stays open.
    let running = world.store.write(|tx| {
        tx.execute(
            "UPDATE orchestration_v2_projection_turn_items SET status = 'running', \
             payload_json = json_set(payload_json, '$.status', 'running', '$.completedAt', null)",
            [],
        )?;
        Ok::<_, talia_store::Error>(())
    });
    running.await.unwrap();
    let request = world
        .request(
            &format!("command-output?share={SHARE}&item={COMMAND}"),
            &BodyDeadline::default(),
        )
        .body(Body::empty())
        .unwrap();
    let mut route = reads(&world.shares, command_output);
    let answer = route.call(request).await.unwrap();
    let share = SHARE.to_owned().try_into().unwrap();
    let place = world.shares.limits.take(&share, Kind::Answer).unwrap();
    let turns = (place.turn().await, place.turn().await);

    let mut body = answer.into_body().into_data_stream();
    // Long enough for the read, if it did not wait.
    let soon = Duration::from_millis(300);
    while let Ok(line) = tokio::time::timeout(soon, body.next()).await {
        assert_eq!(line.unwrap().unwrap(), ": ping\n\n");
    }
    drop(turns);
    assert!(body.next().await.unwrap().unwrap().starts_with(b"data: "));
    // It is open for as long as the command runs, and holds no turn then.
    let first = place.turn().now_or_never().flatten();
    assert!(first.is_some() && place.turn().now_or_never().flatten().is_some());
}

#[tokio::test]
async fn a_message_on_its_way_ends_with_the_share() {
    let world = world(Vec::new()).await;
    let never = stream::pending::<Result<Bytes, Infallible>>();
    let request = world
        .request(&format!("messages?share={SHARE}"), &BodyDeadline::default())
        .header(header::CONTENT_TYPE, "multipart/form-data; boundary=part")
        .body(Body::from_stream(never))
        .unwrap();
    let shares = Arc::clone(&world.shares);
    let message = tokio::spawn(async move { told(submit(shares, request).await).status() });
    rest().await;
    world.lab.0.send_replace(false);
    for _ in 0..2 {
        assert!(!message.is_finished());
        world.clock.advance(GRACE).await;
        rest().await;
    }
    assert_eq!(message.await.unwrap(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn the_connections_of_a_share_are_cut_soon_after_it_ends() {
    for end in ["switched off", "archived", "a day later"] {
        let world = world(Vec::new()).await;
        let switch = BodyDeadline::default();
        world.read("session", &switch).await;
        let pass = switch.take_pass().unwrap();
        for _ in 0..10 {
            rest().await;
            world.clock.advance(RECHECK).await;
        }
        rest().await;
        assert!(!pass.ended.is_cancelled());
        match end {
            "switched off" => {
                world.lab.0.send_replace(false);
            }
            "archived" => {
                let event = json!({
                    "id": "event:1", "threadId": THREAD, "type": "thread.archived",
                    "occurredAt": "1970-01-01T00:00:00.000Z", "payload": world.thread,
                });
                let write = Write {
                    events: vec![serde_json::from_value(event).unwrap()],
                    ..Write::default()
                };
                world.sink.write(write).await.unwrap();
            }
            // To the moment it ends, and not beyond.
            _ => world.clock.advance(SHARE_TTL - RECHECK * 10).await,
        }
        rest().await;
        // Whoever reads is told first.
        assert!(!pass.ended.is_cancelled(), "{end}");
        world.clock.advance(GRACE).await;
        rest().await;
        assert!(pass.ended.is_cancelled(), "{end}");
    }
}

#[test]
fn a_page_is_saved_under_a_plain_name() {
    assert_eq!(page_name(" Plan: a/b\n\u{7}c "), "Plan a b c.html");
    assert_eq!(page_name("  "), "Page.html");
    assert_eq!(page_name(&"x".repeat(200)).len(), 125);
}

#[test]
fn the_session_is_that_of_the_share_the_page_names() {
    let request = Request::builder()
        .uri("/api/guest/session?share=two")
        .header(header::COOKIE, "t3_guest_one=a.b; t3_guest_two=c.d")
        .body(Body::empty())
        .unwrap();
    assert_eq!(session(&request.into_parts().0), "c.d");
    let request = Request::builder()
        .uri("/api/guest/session")
        .header(header::COOKIE, "t3_guest_=a.b")
        .body(Body::empty())
        .unwrap();
    assert_eq!(session(&request.into_parts().0), "");
}
