//! One server, on a thread of its own. The caller sends [`Action`]s and reads the newest [`View`];
//! nothing it calls waits for the network.
//!
//! What the server says is folded here and published as an immutable [`View`]. A reader that is slow
//! misses the views in between, never the last one.

use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::json;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::{Error as SocketError, Message as Frame};

use crate::commands;
use crate::connection::{self, Effect, State, step};
use crate::http::{self, HttpError, PROTOCOL};
use crate::rpc::{Conversation, Message, Received, Refusal, RequestId, socket_url};
use crate::shell::{ShellFold, ShellView};
use crate::store::Session;
use crate::thread::{Gap, ThreadFold, ThreadView};
use crate::vcs::{self, Changes};
use crate::wire::{HistoryPage, ShellItem, ThreadItem, VcsEvent};

const SOCKET_OPEN_TIMEOUT: Duration = Duration::from_secs(15);
/// The web app's: a `Ping` after this long without a frame…
const PING_AFTER: Duration = Duration::from_secs(10);
/// …and no answer for this long is the end of the socket.
const PING_TIMEOUT: Duration = Duration::from_secs(15);
/// As long as upstream waits for a message to be taken.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);

/// What the user does.
#[derive(Clone, Debug)]
pub enum Action {
    /// Shows a thread, or none.
    Open(Option<String>),
    /// Sends a message to a thread.
    Send { thread: String, text: String },
    /// Stops what runs in a thread.
    Stop { thread: String },
    /// Loads the turns before those of the open thread.
    LoadOlder,
    /// Connects now instead of later.
    RetryNow,
}

/// What happened once, as opposed to what is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The text did not arrive and belongs back into the message field.
    NotSent {
        thread: String,
        text: String,
        reason: String,
    },
    /// Something else the user asked for did not work.
    Failed { reason: String },
}

/// All there is to draw.
#[derive(Clone, Debug)]
pub struct View {
    pub connection: State,
    pub shell: Arc<ShellView>,
    /// The open thread.
    pub thread: Option<Arc<ThreadView>>,
    /// The lines changed in the open thread's checkout, when it is a repository.
    pub changes: Option<Changes>,
}

pub struct Client {
    actions: mpsc::UnboundedSender<Action>,
    view: watch::Receiver<View>,
    events: mpsc::UnboundedReceiver<Event>,
    worker: Option<JoinHandle<()>>,
}

impl Client {
    /// Connects, and stays connected until it is dropped. `wake` is called from another thread
    /// whenever there is something new to read.
    ///
    /// # Errors
    /// When the system gives no thread.
    pub fn start(
        session: Session,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> std::io::Result<Self> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let (actions, inbox) = mpsc::unbounded_channel();
        let (publisher, view) = watch::channel(View {
            connection: State::START,
            shell: Arc::default(),
            thread: None,
            changes: None,
        });
        let (outbox, events) = mpsc::unbounded_channel();
        let worker = Worker {
            session,
            wake: Box::new(wake),
            inbox,
            publisher,
            events: outbox,
            state: State::START,
            shell: ShellFold::default(),
            thread: None,
            commands: Vec::new(),
        };
        let worker = std::thread::Builder::new()
            .name("talia-client".to_owned())
            .spawn(move || runtime.block_on(worker.run()))?;
        Ok(Self {
            actions,
            view,
            events,
            worker: Some(worker),
        })
    }

    pub fn act(&self, action: Action) {
        // Fails only while the worker ends, and then nobody looks.
        let _ = self.actions.send(action);
    }

    /// The view, if it is another one than at the last call.
    pub fn news(&mut self) -> Option<View> {
        // An error only says that the worker ended; its last view still counts.
        let changed = self.view.has_changed().unwrap_or(false);
        changed.then(|| self.view.borrow_and_update().clone())
    }

    pub fn event(&mut self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    /// Waits for a view that `done` accepts. For tests and scripts.
    pub async fn until(&mut self, done: impl FnMut(&View) -> bool) -> Option<View> {
        self.view.wait_for(done).await.ok().map(|view| view.clone())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // Without a sender the worker ends.
        self.actions = mpsc::unbounded_channel().0;
        if let Some(worker) = self.worker.take() {
            // It panicked, which was printed then.
            let _ = worker.join();
        }
    }
}

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// A command without an answer yet. It is sent again after a reconnect: the server knows it by its
/// id and does it once.
struct Command {
    payload: serde_json::Value,
    /// Set while it is under way on the open socket.
    request: Option<RequestId>,
    deadline: Instant,
    /// Thread and text of a message.
    message: Option<(String, String)>,
}

struct Worker {
    session: Session,
    wake: Box<dyn Fn() + Send + Sync>,
    inbox: mpsc::UnboundedReceiver<Action>,
    publisher: watch::Sender<View>,
    events: mpsc::UnboundedSender<Event>,
    state: State,
    shell: ShellFold,
    thread: Option<ThreadFold>,
    commands: Vec<Command>,
}

/// The app is gone.
struct Closed;

/// An open socket and the requests on it.
struct Link {
    socket: Socket,
    conversation: Conversation,
    shell: RequestId,
    thread: Option<RequestId>,
    vcs: Option<Checkout>,
    heard: Instant,
    pinged: Option<Instant>,
    pages: mpsc::UnboundedSender<Page>,
}

/// The folder whose changes are followed.
struct Checkout {
    /// None once the server has ended the stream.
    request: Option<RequestId>,
    cwd: String,
}

/// An answer to [`Action::LoadOlder`].
struct Page {
    thread: String,
    cursor: String,
    page: Result<HistoryPage, HttpError>,
}

fn random() -> [u8; 16] {
    let mut bytes = [0; 16];
    // Without randomness ids would repeat, and a repeated command is not done.
    #[expect(clippy::expect_used, reason = "no system this runs on is without it")]
    getrandom::fill(&mut bytes).expect("the system's random numbers");
    bytes
}

fn fraction() -> f64 {
    f64::from(random()[0]) / 255.0
}

impl Worker {
    async fn run(mut self) {
        loop {
            let event = match self.attempt().await {
                Ok(event) => event,
                Err(Closed) => return,
            };
            let mut effect = step(&mut self.state, event, fraction());
            loop {
                self.publish_connection();
                let event = match effect {
                    Some(Effect::Connect) => break,
                    Some(Effect::Wait(delay)) => self.pause(Some(Instant::now() + delay)).await,
                    None => self.pause(None).await,
                };
                match event {
                    Ok(event) => effect = step(&mut self.state, event, fraction()),
                    Err(Closed) => return,
                }
            }
        }
    }

    /// Until the time has come or the user asks. Other actions are kept or refused.
    async fn pause(&mut self, until: Option<Instant>) -> Result<connection::Event, Closed> {
        loop {
            let deadline = self.commands.iter().map(|command| command.deadline).min();
            tokio::select! {
                action = self.inbox.recv() => match action.ok_or(Closed)? {
                    Action::RetryNow => return Ok(connection::Event::RetryNow),
                    Action::Open(thread) => self.open(thread),
                    Action::Send { thread, text } => self.not_sent(thread, text, "Not connected."),
                    Action::Stop { .. } | Action::LoadOlder => self.fail("Not connected."),
                },
                () = at(until) => return Ok(connection::Event::Due),
                () = at(deadline) => self.expire(),
            }
        }
    }

    /// Connects and stays until the socket ends; the event says why it did.
    async fn attempt(&mut self) -> Result<connection::Event, Closed> {
        let failed = |reason: String| connection::Event::Failed { reason, held: None };
        let refused = |reason: &str, pair_again| connection::Event::Refused {
            reason: reason.to_owned(),
            pair_again,
        };
        let session = self.session.clone();
        let opened = connect(&session);
        tokio::pin!(opened);
        let opened = loop {
            tokio::select! {
                opened = &mut opened => break opened,
                action = self.inbox.recv() => match action.ok_or(Closed)? {
                    Action::Open(thread) => self.open(thread),
                    Action::Send { thread, text } => self.not_sent(thread, text, "Not connected."),
                    Action::Stop { .. } | Action::LoadOlder | Action::RetryNow => {}
                },
            }
        };
        let (socket, window) = match opened {
            Ok(opened) => opened,
            Err(Unopened::Failed(reason)) => return Ok(failed(reason)),
            Err(Unopened::SignIn) => {
                return Ok(refused("This server needs a new pairing link.", true));
            }
            Err(Unopened::OtherServer) => {
                return Ok(refused("Another server answers at this address now.", true));
            }
            Err(Unopened::OtherVersion) => {
                return Ok(refused("This server speaks another version.", false));
            }
        };
        let since = Instant::now();
        step(&mut self.state, connection::Event::Opened, 0.0);
        self.publish_connection();
        let (pages, mut incoming) = mpsc::unbounded_channel();
        let mut link = Link {
            socket,
            conversation: Conversation::new(window),
            shell: 0,
            thread: None,
            vcs: None,
            heard: since,
            pinged: None,
            pages,
        };
        let ended = self.converse(&mut link, &mut incoming).await;
        // Whatever was under way on this socket gets no answer any more.
        for command in &mut self.commands {
            command.request = None;
        }
        if let Some(thread) = &mut self.thread
            && thread.view().older == crate::thread::Older::Loading
        {
            thread.older_failed();
        }
        match ended {
            Ended::Closed => {
                let _ = link.socket.close(None).await;
                Err(Closed)
            }
            Ended::Lost(reason) => Ok(connection::Event::Failed {
                reason,
                held: Some(since.elapsed()),
            }),
        }
    }

    async fn converse(
        &mut self,
        link: &mut Link,
        pages: &mut mpsc::UnboundedReceiver<Page>,
    ) -> Ended {
        if let Err(ended) = self.begin(link).await {
            return ended;
        }
        loop {
            let deadline = self.commands.iter().map(|command| command.deadline).min();
            let silence = match link.pinged {
                Some(pinged) => pinged + PING_TIMEOUT,
                None => link.heard + PING_AFTER,
            };
            let step = tokio::select! {
                frame = link.socket.next() => {
                    link.heard = Instant::now();
                    link.pinged = None;
                    match frame {
                        Some(Ok(Frame::Text(text))) => self.receive(link, &text).await,
                        Some(Ok(Frame::Close(_))) | None => {
                            Err(Ended::Lost("The server closed the connection.".to_owned()))
                        }
                        Some(Ok(_)) => Ok(()),
                        Some(Err(error)) => Err(Ended::Lost(error.to_string())),
                    }
                }
                action = self.inbox.recv() => match action {
                    Some(action) => self.act(link, action).await,
                    None => Err(Ended::Closed),
                },
                Some(page) = pages.recv() => {
                    self.turn_page(page);
                    Ok(())
                }
                () = tokio::time::sleep_until(silence) => {
                    if link.pinged.is_some() {
                        Err(Ended::Lost("The server stopped answering.".to_owned()))
                    } else {
                        link.pinged = Some(Instant::now());
                        link.send(Conversation::ping()).await
                    }
                }
                () = at(deadline) => {
                    self.expire();
                    Ok(())
                }
            };
            if let Err(ended) = step {
                return ended;
            }
        }
    }

    async fn begin(&mut self, link: &mut Link) -> Result<(), Ended> {
        self.subscribe_shell(link).await?;
        self.subscribe_thread(link).await?;
        self.subscribe_vcs(link).await?;
        for command in &mut self.commands {
            command.send(link).await?;
        }
        Ok(())
    }

    async fn subscribe_shell(&mut self, link: &mut Link) -> Result<(), Ended> {
        let mut payload = json!({"requestCompletionMarker": true, "omitIdleSubagents": true});
        if let Some(sequence) = self.shell.sequence() {
            payload["afterSequence"] = sequence.into();
        }
        link.shell = link
            .request("orchestration.subscribeShell", &payload)
            .await?;
        Ok(())
    }

    async fn subscribe_thread(&mut self, link: &mut Link) -> Result<(), Ended> {
        if let Some(old) = link.thread.take()
            && let Some(interrupt) = link.conversation.interrupt(old)
        {
            link.send(interrupt).await?;
        }
        let Some(thread) = &self.thread else {
            return Ok(());
        };
        let mut payload = json!({
            "threadId": thread.id(), "requestCompletionMarker": true,
            // The last ten turns; the ones before come page by page.
            "acceptBoundedSnapshot": true,
            "acceptTextDeltas": true,
        });
        if let Some(sequence) = thread.sequence() {
            payload["afterSequence"] = sequence.into();
        }
        let id = link
            .request("orchestration.subscribeThread", &payload)
            .await?;
        link.thread = Some(id);
        Ok(())
    }

    /// Follows the checkout of the open thread. Nothing happens while it stays the same.
    async fn subscribe_vcs(&mut self, link: &mut Link) -> Result<(), Ended> {
        let cwd = self.thread.as_ref().and_then(|thread| {
            let view = self.publisher.borrow();
            let row = view.shell.thread(thread.id())?;
            (!row.cwd.is_empty()).then(|| row.cwd.clone())
        });
        if link.vcs.as_ref().map(|checkout| &checkout.cwd) == cwd.as_ref() {
            return Ok(());
        }
        if let Some(old) = link.vcs.take().and_then(|checkout| checkout.request)
            && let Some(interrupt) = link.conversation.interrupt(old)
        {
            link.send(interrupt).await?;
        }
        self.publish(|view| view.changes = None);
        if let Some(cwd) = cwd {
            // A passive reader: it does not keep the server asking the remote.
            let payload = json!({"cwd": cwd, "includeRemote": false, "omitWorkingTreeFiles": true});
            let request = link.request("subscribeVcsStatus", &payload).await?;
            link.vcs = Some(Checkout {
                request: Some(request),
                cwd,
            });
        }
        Ok(())
    }

    async fn receive(&mut self, link: &mut Link, text: &str) -> Result<(), Ended> {
        let Received { message, reply } = link.conversation.receive(text).map_err(Ended::Lost)?;
        if let Some(reply) = reply {
            link.send(reply).await?;
        }
        match message {
            None => Ok(()),
            Some(Message::Defect(reason)) => Err(Ended::Lost(reason)),
            Some(Message::Chunk(id, values)) if id == link.shell => {
                let mut changed = false;
                for value in values {
                    // An item this client cannot read must not hide the others.
                    if let Ok(item) = serde_json::from_str::<ShellItem>(value.get()) {
                        changed |= self.shell.apply(item);
                    }
                }
                if changed {
                    let shell = Arc::new(self.shell.view());
                    self.publish(|view| view.shell = shell);
                }
                self.subscribe_vcs(link).await
            }
            Some(Message::Chunk(id, values))
                if { link.vcs.as_ref() }.is_some_and(|it| it.request == Some(id)) =>
            {
                for value in values {
                    let Ok(VcsEvent { local: Some(local) }) = serde_json::from_str(value.get())
                    else {
                        continue;
                    };
                    let changes = vcs::changes(local);
                    self.publish(|view| view.changes = changes);
                }
                Ok(())
            }
            Some(Message::Chunk(id, values)) if Some(id) == link.thread => {
                let Some(thread) = &mut self.thread else {
                    return Ok(());
                };
                let mut changed = false;
                for value in values {
                    let applied = serde_json::from_str::<ThreadItem>(value.get())
                        .map_err(|error| Gap(error.to_string()))
                        .and_then(|item| thread.apply(item));
                    match applied {
                        Ok(change) => changed |= change,
                        Err(Gap(reason)) if thread.sequence().is_none() => {
                            thread.set_problem(format!("This thread cannot be read: {reason}"));
                            changed = true;
                        }
                        Err(Gap(_)) => {
                            thread.forget_place();
                            return self.subscribe_thread(link).await;
                        }
                    }
                }
                if changed {
                    self.publish_thread();
                }
                Ok(())
            }
            Some(Message::Chunk(..)) => Ok(()),
            Some(Message::Exit(id, result)) => {
                if id == link.shell {
                    let why = result
                        .err()
                        .map_or_else(String::new, |refusal| refusal.text);
                    return Err(Ended::Lost(format!("The list of threads ended. {why}")));
                }
                if let Some(checkout) = &mut link.vcs
                    && checkout.request == Some(id)
                {
                    checkout.request = None;
                    return Ok(());
                }
                if Some(id) == link.thread {
                    link.thread = None;
                    if let (Some(thread), Err(refusal)) = (&mut self.thread, result) {
                        thread.set_problem(refusal.text);
                        self.publish_thread();
                    }
                    return Ok(());
                }
                self.answered(id, result);
                Ok(())
            }
        }
    }

    fn answered(&mut self, id: RequestId, result: Result<(), Refusal>) {
        let command = self
            .commands
            .iter()
            .position(|command| command.request == Some(id));
        let Some(command) = command.map(|index| self.commands.remove(index)) else {
            return;
        };
        if let Err(refusal) = result {
            match command.message {
                Some((thread, text)) => self.not_sent(thread, text, &refusal.text),
                None => self.fail(&refusal.text),
            }
        }
    }

    async fn act(&mut self, link: &mut Link, action: Action) -> Result<(), Ended> {
        match action {
            Action::Open(thread) => {
                self.open(thread);
                self.subscribe_thread(link).await?;
                self.subscribe_vcs(link).await
            }
            Action::Send { thread, text } => {
                let shell = Arc::clone(&self.publisher.borrow().shell);
                let running = shell
                    .thread(&thread)
                    .is_some_and(|thread| thread.state.is_running());
                let id = commands::id("command", random());
                let payload = commands::message(&id, &thread, &text, running);
                self.command(link, payload, Some((thread, text))).await
            }
            Action::Stop { thread } => {
                let id = commands::id("command", random());
                self.command(link, commands::stop(&id, &thread), None).await
            }
            Action::LoadOlder => {
                let Some(thread) = &mut self.thread else {
                    return Ok(());
                };
                if let Some(cursor) = thread.load_older() {
                    let (session, pages) = (self.session.clone(), link.pages.clone());
                    let thread = thread.id().to_owned();
                    tokio::spawn(async move {
                        let page = http::history(&session, &thread, &cursor).await;
                        // The socket ended meanwhile.
                        let _ = pages.send(Page {
                            thread,
                            cursor,
                            page,
                        });
                    });
                    self.publish_thread();
                }
                Ok(())
            }
            Action::RetryNow => Ok(()),
        }
    }

    async fn command(
        &mut self,
        link: &mut Link,
        payload: serde_json::Value,
        message: Option<(String, String)>,
    ) -> Result<(), Ended> {
        let mut command = Command {
            payload,
            request: None,
            deadline: Instant::now() + COMMAND_TIMEOUT,
            message,
        };
        let sent = command.send(link).await;
        self.commands.push(command);
        sent
    }

    fn turn_page(&mut self, page: Page) {
        let Some(thread) = &mut self.thread else {
            return;
        };
        if thread.id() != page.thread {
            return;
        }
        match page.page {
            Ok(rows) => {
                thread.add_older(&page.cursor, rows);
            }
            Err(_) => thread.older_failed(),
        }
        self.publish_thread();
    }

    fn open(&mut self, thread: Option<String>) {
        if thread.as_deref() == self.thread.as_ref().map(ThreadFold::id) {
            return;
        }
        self.thread = thread.map(ThreadFold::new);
        self.publish_thread();
    }

    fn expire(&mut self) {
        let now = Instant::now();
        let (late, rest) = std::mem::take(&mut self.commands)
            .into_iter()
            .partition(|command| command.deadline <= now);
        self.commands = rest;
        let late: Vec<Command> = late;
        for command in late {
            const REASON: &str = "The server did not confirm it within 60 seconds.";
            match command.message {
                Some((thread, text)) => self.not_sent(thread, text, REASON),
                None => self.fail(REASON),
            }
        }
    }

    fn not_sent(&self, thread: String, text: String, reason: &str) {
        self.tell(Event::NotSent {
            thread,
            text,
            reason: reason.to_owned(),
        });
    }

    fn fail(&self, reason: &str) {
        self.tell(Event::Failed {
            reason: reason.to_owned(),
        });
    }

    fn tell(&self, event: Event) {
        // Nobody listens when the app is closing.
        let _ = self.events.send(event);
        (self.wake)();
    }

    fn publish(&self, change: impl FnOnce(&mut View)) {
        self.publisher.send_modify(change);
        (self.wake)();
    }

    fn publish_connection(&self) {
        if self.publisher.borrow().connection != self.state {
            let state = self.state.clone();
            self.publish(|view| view.connection = state);
        }
    }

    fn publish_thread(&self) {
        let thread = self.thread.as_ref().map(|thread| Arc::new(thread.view()));
        self.publish(|view| view.thread = thread);
    }
}

enum Ended {
    Closed,
    Lost(String),
}

impl Link {
    async fn send(&mut self, text: String) -> Result<(), Ended> {
        let sent = self.socket.send(Frame::text(text)).await;
        sent.map_err(|error| Ended::Lost(error.to_string()))
    }

    async fn request(
        &mut self,
        method: &str,
        payload: &serde_json::Value,
    ) -> Result<RequestId, Ended> {
        let (id, text) = self.conversation.request(method, payload);
        self.send(text).await?;
        Ok(id)
    }
}

impl Command {
    async fn send(&mut self, link: &mut Link) -> Result<(), Ended> {
        let method = "orchestration.dispatchCommand";
        self.request = Some(link.request(method, &self.payload).await?);
        Ok(())
    }
}

/// Never, without a time.
async fn at(time: Option<Instant>) {
    match time {
        Some(time) => tokio::time::sleep_until(time).await,
        None => std::future::pending().await,
    }
}

enum Unopened {
    Failed(String),
    SignIn,
    OtherServer,
    OtherVersion,
}

async fn connect(session: &Session) -> Result<(Socket, Option<u32>), Unopened> {
    let environment = http::environment(&session.origin).await;
    let environment = environment.map_err(|error| Unopened::Failed(error.to_string()))?;
    // Before the token is sent anywhere.
    if environment.environment_id != session.environment_id {
        return Err(Unopened::OtherServer);
    }
    if environment.orchestration_protocol_version != Some(PROTOCOL) {
        return Err(Unopened::OtherVersion);
    }
    let failed = |error: &dyn std::fmt::Display| Unopened::Failed(error.to_string());
    let mut request = socket_url(&session.origin)
        .into_client_request()
        .map_err(|error| failed(&error))?;
    let bearer = format!("Bearer {}", session.token)
        .parse()
        .map_err(|error| failed(&error))?;
    request.headers_mut().insert("authorization", bearer);
    let opened = tokio_tungstenite::connect_async(request);
    let opened = tokio::time::timeout(SOCKET_OPEN_TIMEOUT, opened).await;
    match opened {
        Ok(Ok((socket, _))) => Ok((socket, environment.capabilities.ws_ack_window)),
        Ok(Err(SocketError::Http(answer))) if matches!(answer.status().as_u16(), 401 | 403) => {
            Err(Unopened::SignIn)
        }
        Ok(Err(error)) => Err(failed(&error)),
        Err(_) => Err(Unopened::Failed("The server did not answer.".to_owned())),
    }
}
