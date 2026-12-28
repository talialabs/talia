//! The feature as the server assembles it, behind a real listener, with a
//! stand-in for sign-in and Playwright's headless browser.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use axum::Router;
use axum::http::request::Parts;
use axum::http::{StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use futures_util::stream::BoxStream;
use futures_util::{SinkExt as _, StreamExt as _};
use serde_json::{Value, json};
use talia_app::{
    App, ClientSession, Feature, Registry, RpcError, RpcRequest, ServerOptions, assemble,
};
use talia_auth::{Connection, SessionCheck, TicketUse};
use talia_contracts::ServerSettings;
use talia_kernel::{EffectTable, Env, SettingsReader};
use talia_preview::PreviewFeature;
use talia_preview::chrome::install::{Archives, Download};
use talia_prims::{Clock, SeededRandom, SystemClock, Uuids};
use talia_store::{StateDir, Store};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tokio_util::sync::CancellationToken;

/// How long anything may take before a test gives up.
pub const PATIENCE: Duration = Duration::from_secs(30);

/// Who a ticket stands for, and what it may do.
struct Tickets(Arc<Mutex<Vec<CancellationToken>>>);

/// The session a ticket or token of these tests stands for.
fn signed_in(name: Option<&str>) -> Result<ClientSession, Response> {
    let scopes: &[&str] = match name {
        Some("operator") => &["orchestration:read", "preview:operate"],
        Some("reader") => &["orchestration:read"],
        Some("stranger") => &["terminal:operate"],
        _ => return Err(StatusCode::UNAUTHORIZED.into_response()),
    };
    Ok(ClientSession {
        session_id: name.unwrap_or_default().to_owned(),
        client_id: String::new(),
        scopes: scopes.iter().map(|s| (*s).to_owned()).collect(),
        query: BTreeMap::new(),
    })
}

#[async_trait]
impl SessionCheck for Tickets {
    /// A plain HTTP route takes no ticket.
    async fn authenticate(&self, parts: &Parts) -> Result<ClientSession, Response> {
        let bearer = parts.headers.get("authorization");
        signed_in(bearer.and_then(|value| value.to_str().ok()?.strip_prefix("Bearer ")))
    }

    async fn authenticate_for(
        &self,
        parts: &Parts,
        scope: talia_contracts::AuthEnvironmentScope,
    ) -> Result<ClientSession, Response> {
        let session = self.authenticate(parts).await?;
        if session.has_scope(scope.as_str()) {
            Ok(session)
        } else {
            Err(StatusCode::FORBIDDEN.into_response())
        }
    }

    async fn authenticate_upgrade(
        &self,
        parts: &Parts,
        _route: TicketUse,
    ) -> Result<ClientSession, Response> {
        let query = parts.uri.query().unwrap_or_default();
        signed_in(query.split('&').find_map(|p| p.strip_prefix("wsTicket=")))
    }

    fn authorize(&self, _: &ClientSession, _: &str, _: &Value) -> Result<(), RpcError> {
        Ok(())
    }

    async fn connected(&self, _session: &ClientSession) -> Connection {
        let ended = CancellationToken::new();
        if let Ok(mut open) = self.0.lock() {
            open.push(ended.clone());
        }
        Connection::new(ended, ())
    }
}

/// No test reaches the network.
pub struct Offline;

#[async_trait]
impl Archives for Offline {
    async fn get(&self, _url: &str) -> Result<Download, String> {
        Err("the tests are offline".to_owned())
    }
}

/// The server's settings, of which the preview asks for one.
pub struct Settings {
    on: std::sync::atomic::AtomicBool,
    told: tokio::sync::broadcast::Sender<bool>,
}

impl Settings {
    fn new() -> Self {
        Self {
            on: true.into(),
            told: tokio::sync::broadcast::Sender::new(16),
        }
    }

    /// Turns the preview tunnel on or off.
    pub fn set(&self, on: bool) {
        self.on.store(on, Ordering::SeqCst);
        // Nobody may be listening.
        let _ = self.told.send(on);
    }
}

fn settings_with(tunnel: bool) -> Arc<ServerSettings> {
    let on = json!({ "enablePreviewTunnel": tunnel });
    Arc::new(serde_json::from_value(on).unwrap_or_else(|error| panic!("{error}")))
}

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        settings_with(self.on.load(Ordering::SeqCst))
    }

    fn values(&self) -> BoxStream<'static, Arc<ServerSettings>> {
        let told = self.told.subscribe();
        Box::pin(futures_util::stream::unfold(told, |mut told| async {
            let on = told.recv().await.ok()?;
            Some((settings_with(on), told))
        }))
    }
}

/// Stands in for the rest of the server.
struct Around {
    options: ServerOptions,
    open: Arc<Mutex<Vec<CancellationToken>>>,
    store: Store,
    settings: Arc<Settings>,
    clock: Arc<dyn Clock>,
}

impl Feature for Around {
    fn name(&self) -> &'static str {
        "around"
    }

    fn register(&self, app: &mut Registry) {
        let clock = Arc::clone(&self.clock);
        let random = Arc::new(SeededRandom::from_text("preview"));
        app.provides(Arc::new(Env {
            clock: clock.clone(),
            uuids: Arc::new(Uuids::new(random, clock)),
        }));
        app.provides(Arc::new(self.options.clone()));
        app.provides::<dyn SessionCheck>(Arc::new(Tickets(Arc::clone(&self.open))));
        app.provides::<dyn SettingsReader>(Arc::clone(&self.settings) as _);
        // The agents' tools read the threads from it.
        app.provides(Arc::new(self.store.clone()));
        app.slot::<EffectTable>();
    }
}

/// The newest headless shell of Playwright's cache. Without one the tests that
/// need it do nothing, except where `TALIA_NEEDS_BROWSER` says that there must be one.
pub fn installed_browser() -> Option<PathBuf> {
    let found = newest_browser();
    let needed = std::env::var_os("TALIA_NEEDS_BROWSER").is_some();
    assert!(
        found.is_some() || !needed,
        "no headless shell in Playwright's cache"
    );
    found
}

fn newest_browser() -> Option<PathBuf> {
    let cache = std::env::var_os("PLAYWRIGHT_BROWSERS_PATH")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache/ms-playwright"))
        })?;
    let mut found: Vec<(u32, PathBuf)> = std::fs::read_dir(cache)
        .ok()?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let name = entry.file_name().into_string().ok()?;
            let revision = name
                .strip_prefix("chromium_headless_shell-")?
                .parse()
                .ok()?;
            let binary = ["linux64", "linux"].iter().find_map(|system| {
                let binary = entry
                    .path()
                    .join(format!("chrome-headless-shell-{system}"))
                    .join("chrome-headless-shell");
                binary.exists().then_some(binary)
            })?;
            Some((revision, binary))
        })
        .collect();
    found.sort();
    found.pop().map(|(_, binary)| binary)
}

/// Puts `browser` where a server of this home looks for one.
pub fn install(home: &std::path::Path, browser: &std::path::Path) -> anyhow::Result<()> {
    let platform =
        talia_preview::chrome::platform().ok_or_else(|| anyhow::anyhow!("no platform"))?;
    let installed = talia_preview::chrome::install_path(home, platform);
    std::fs::create_dir_all(installed.parent().unwrap_or(home))?;
    std::os::unix::fs::symlink(browser, installed)?;
    Ok(())
}

/// The environment a test's browser starts with.
pub fn environment(home: &std::path::Path) -> Vec<(OsString, OsString)> {
    vec![
        (OsString::from("HOME"), home.as_os_str().to_owned()),
        (OsString::from("PATH"), OsString::from("/usr/bin:/bin")),
        // Test machines forbid the sandbox.
        (
            OsString::from("T3CODE_SERVER_BROWSER_SANDBOX"),
            OsString::from("0"),
        ),
    ]
}

/// A running server of the preview alone.
pub struct Server {
    pub app: App,
    pub address: std::net::SocketAddr,
    pub home: tempfile::TempDir,
    /// One per socket the server took, to end it as a revoked session is.
    pub open: Arc<Mutex<Vec<CancellationToken>>>,
    pub settings: Arc<Settings>,
    serving: tokio::task::JoinHandle<()>,
}

impl Server {
    /// With `browser`, installed where the server looks for one.
    pub async fn start(browser: Option<&PathBuf>) -> anyhow::Result<Self> {
        Self::start_in(tempfile::tempdir()?, browser).await
    }

    /// With what `home` already holds.
    pub async fn start_in(
        home: tempfile::TempDir,
        browser: Option<&PathBuf>,
    ) -> anyhow::Result<Self> {
        Self::start_on(Arc::new(SystemClock::new()), home, browser).await
    }

    /// With `clock` for the server's time.
    pub async fn start_on(
        clock: Arc<dyn Clock>,
        home: tempfile::TempDir,
        browser: Option<&PathBuf>,
    ) -> anyhow::Result<Self> {
        if let Some(browser) = browser {
            install(home.path(), browser)?;
        }
        let open = Arc::default();
        let settings = Arc::new(Settings::new());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let around = Around {
            options: ServerOptions {
                host: None,
                port: address.port(),
                base_dir: home.path().to_owned(),
                state_dir: home.path().join("userdata"),
                cwd: home.path().to_owned(),
                static_dir: None,
                no_browser: true,
                auto_bootstrap_project_from_cwd: false,
            },
            open: Arc::clone(&open),
            settings: Arc::clone(&settings),
            clock,
            store: Store::open(talia_store::Options::new(StateDir::new(
                home.path().join("userdata"),
            )))
            .await?,
        };
        let preview = PreviewFeature {
            environment: environment(home.path()),
            archives: Arc::new(Offline),
        };
        let mut app =
            assemble(&[&around, &preview]).map_err(|problems| anyhow::anyhow!("{problems:?}"))?;
        for (_, _, hook) in &app.start {
            hook(CancellationToken::new())
                .await
                .map_err(|error| anyhow::anyhow!("{error}"))?;
        }
        let mut router = Router::new();
        for route in std::mem::take(&mut app.http) {
            router = router.route(&route.path, route.handler);
        }
        let serving = tokio::spawn(async move {
            let _ = axum::serve(listener, router).await;
        });
        Ok(Self {
            app,
            address,
            home,
            open,
            settings,
            serving,
        })
    }

    pub async fn call(&self, method: &str, payload: Value) -> Result<Value, RpcError> {
        self.app.rpc.call(RpcRequest::local(method, payload)).await
    }

    /// Opens a server tab of thread `t1` and gives its id.
    pub async fn open_tab(&self, url: &str) -> anyhow::Result<String> {
        let payload = json!({ "threadId": "t1", "url": url, "runtime": "server" });
        let snapshot = self
            .call("preview.open", payload)
            .await
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        snapshot["tabId"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| anyhow::anyhow!("no tab in {snapshot}"))
    }

    /// The first tab of thread `t1` as `preview.list` has it.
    pub async fn tab(&self) -> anyhow::Result<Value> {
        let list = self
            .call("preview.list", json!({ "threadId": "t1" }))
            .await
            .map_err(|error| anyhow::anyhow!("{error:?}"))?;
        Ok(list["sessions"][0].clone())
    }

    /// Waits until the first tab of `t1` is as `wanted` says.
    pub async fn until(&self, wanted: impl Fn(&Value) -> bool) -> anyhow::Result<Value> {
        let mut last = Value::Null;
        let found = tokio::time::timeout(PATIENCE, async {
            loop {
                last = self.tab().await?;
                if wanted(&last) {
                    return anyhow::Ok(());
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await;
        match found {
            Ok(result) => result.map(|()| last),
            Err(_) => Err(anyhow::anyhow!("the tab stayed {last}")),
        }
    }

    pub async fn connect(&self, query: &str) -> Result<Viewer, u16> {
        let url = format!("ws://{}/api/preview-stream/ws?{query}", self.address);
        match tokio_tungstenite::connect_async(url).await {
            Ok((socket, _)) => Ok(Viewer {
                socket,
                said: Vec::new(),
                pictures: 0,
                width: 0,
            }),
            Err(tokio_tungstenite::tungstenite::Error::Http(response)) => {
                Err(response.status().as_u16())
            }
            Err(error) => panic!("no socket: {error}"),
        }
    }

    pub async fn watch(&self, tab: &str, ticket: &str) -> anyhow::Result<Viewer> {
        self.connect(&format!(
            "threadId=t1&tabId={tab}&maxWidth=640&maxHeight=400&wsTicket={ticket}"
        ))
        .await
        .map_err(|status| anyhow::anyhow!("refused with {status}"))
    }

    pub async fn stop(self) -> anyhow::Result<()> {
        self.serving.abort();
        for (_, hook) in &self.app.stop {
            hook().await.map_err(|error| anyhow::anyhow!("{error}"))?;
        }
        Ok(())
    }
}

/// A viewer's socket, which answers every picture as the web app does.
pub struct Viewer {
    socket: WebSocketStream<MaybeTlsStream<TcpStream>>,
    /// Every message of the server so far.
    pub said: Vec<Value>,
    /// How many pictures came.
    pub pictures: usize,
    /// How wide the last one is.
    pub width: u16,
}

impl Viewer {
    pub async fn send(&mut self, message: Value) -> anyhow::Result<()> {
        let text = message.to_string();
        Ok(self.socket.send(Message::text(text)).await?)
    }

    /// Reads one message; the close code and reason when the server closes.
    async fn read(&mut self) -> anyhow::Result<Option<(u16, String)>> {
        let message = tokio::time::timeout(PATIENCE, self.socket.next())
            .await
            .map_err(|_| anyhow::anyhow!("nothing came after {:?}", self.said))?;
        match message {
            Some(Ok(Message::Binary(data))) => {
                if !data.is_empty() {
                    assert_eq!(&data[..2], &[0xff, 0xd8], "a picture is a JPEG");
                    self.pictures += 1;
                    self.width = jpeg_width(&data);
                }
                self.send(json!({ "type": "ack" })).await?;
            }
            Some(Ok(Message::Text(text))) => self.said.push(serde_json::from_str(&text)?),
            Some(Ok(Message::Close(frame))) => {
                return Ok(Some(frame.map_or((1005, String::new()), |frame| {
                    (frame.code.into(), frame.reason.to_string())
                })));
            }
            Some(Ok(_)) => {}
            Some(Err(error)) => return Err(error.into()),
            None => anyhow::bail!("the socket ended without a close"),
        }
        Ok(None)
    }

    /// Reads until the server said something `wanted`, now or earlier.
    pub async fn until_said(&mut self, wanted: impl Fn(&Value) -> bool) -> anyhow::Result<Value> {
        let mut seen = 0;
        loop {
            if let Some(found) = self.said[seen..].iter().find(|said| wanted(said)) {
                return Ok(found.clone());
            }
            seen = self.said.len();
            if let Some(closed) = self.read().await? {
                anyhow::bail!("closed with {closed:?} after {:?}", self.said);
            }
        }
    }

    pub async fn until_pictures(&mut self, count: usize) -> anyhow::Result<()> {
        while self.pictures < count {
            if let Some(closed) = self.read().await? {
                anyhow::bail!("closed with {closed:?}");
            }
        }
        Ok(())
    }

    /// Reads until the last picture is `width` across.
    pub async fn until_width(&mut self, width: u16) -> anyhow::Result<()> {
        // A moving page keeps pictures coming, so one read's patience never ends.
        let reading = async {
            while self.width != width {
                if let Some(closed) = self.read().await? {
                    anyhow::bail!("closed with {closed:?}");
                }
            }
            Ok(())
        };
        match tokio::time::timeout(PATIENCE, reading).await {
            Ok(read) => read,
            Err(_) => anyhow::bail!("no picture {width} across; the last is {}", self.width),
        }
    }

    pub async fn until_closed(&mut self) -> anyhow::Result<(u16, String)> {
        loop {
            if let Some(closed) = self.read().await? {
                return Ok(closed);
            }
        }
    }
}

/// The width in a JPEG's frame header.
fn jpeg_width(data: &[u8]) -> u16 {
    let mut at = 2;
    while let Some(&[0xff, marker, high, low]) = data.get(at..at + 4) {
        if matches!(marker, 0xc0..=0xc2) {
            return data
                .get(at + 7..at + 9)
                .map_or(0, |width| u16::from_be_bytes([width[0], width[1]]));
        }
        at += 2 + usize::from(u16::from_be_bytes([high, low]));
    }
    0
}

/// A local site: a button that retitles the page, a field whose text becomes
/// the title, and a second page.
pub async fn site() -> anyhow::Result<String> {
    // The press shows, so that a new picture is due: a title paints nothing.
    const FIRST: &str = "<!doctype html><title>first</title>\
        <button style='position:fixed;left:0;top:0;width:200px;height:100px' \
          onclick=\"document.title='clicked';this.textContent='pressed'\">press</button>\
        <input style='position:fixed;left:0;top:120px;width:200px;height:40px' \
          oninput=\"document.title='typed '+this.value\">";
    const SECOND: &str = "<!doctype html><title>second</title><p>second page</p>";
    // A form whose controls are named like what every element has, over a button.
    const FORM: &str = "<!doctype html><title>form</title>\
        <form style='position:fixed;left:0;top:0;width:200px;height:100px;color:red'>\
          <input type=hidden name=style><input type=hidden name=getAttribute>\
          <input type=hidden name=removeAttribute></form>\
        <button style='position:fixed;left:0;top:120px;width:200px;height:40px;color:blue'>\
          two</button>";
    // Two buttons to select and restyle.
    const PICK: &str = "<!doctype html><title>pick</title>\
        <button style='position:fixed;left:0;top:0;width:200px;height:100px'>one</button>\
        <button style='position:fixed;left:0;top:120px;width:200px;height:40px;color:blue'>\
          two</button>";
    const OPENER: &str = "<!doctype html><title>opener</title>\
        <button style='position:fixed;left:0;top:0;width:200px;height:100px' \
          onclick=\"window.open('/second')\">pop</button>\
        <button style='position:fixed;left:0;top:120px;width:200px;height:40px' \
          onclick=\"window.open('/closer')\">pop and close</button>\
        <button style='position:fixed;left:0;top:170px;width:200px;height:40px' \
          onclick=\"window.open('/second', '_blank', 'noopener')\">no opener</button>\
        <a style='position:fixed;left:0;top:220px;width:200px;height:40px;display:block' \
          href='/second' target='_blank' rel='noreferrer'>link</a>";
    const CLOSER: &str = "<!doctype html><title>closer</title>\
        <script>setTimeout(() => window.close(), 500)</script>";
    // What React 19's development build leaves on a page: its renderer told to the hook, the
    // fibers on the button, and a component whose hook throws where no render is under way,
    // which is how react-grab finds the line it stands on (line 6 here).
    const REACT: &str = r#"<!doctype html><title>react</title>
<button style='position:fixed;left:0;top:0;width:200px;height:100px'>Go</button>
<script>window.__REACT_DEVTOOLS_GLOBAL_HOOK__?.inject({ bundleType: 1, version: '19.0.0',
  rendererPackageName: 'react-dom', currentDispatcherRef: { H: null } });
const button = document.querySelector('button');
function GoButton() { return window.noDispatcher.useState('Go'); }
const owner = { tag: 0, type: GoButton, return: null, child: null };
owner.child = { tag: 5, type: 'button', return: owner, stateNode: button, _debugOwner: owner };
button.__reactFiber$made = owner.child;</script>"#;
    // Says in its title where it heard the pointer: before the pick script, at the capture.
    const DEAF: &str = r#"<!doctype html><title>deaf</title>
<script>for (const type of ['pointerdown', 'mousedown', 'pointerup', 'mouseup', 'click'])
  addEventListener(type, (event) => { document.title = 'heard ' + event.clientX + ' ' + document.title }, true);</script>
<button style='position:fixed;left:0;top:0;width:200px;height:100px'>top</button>
<iframe style='position:fixed;left:0;top:120px;width:200px;height:100px;border:0'
  srcdoc="<body style='margin:0;height:100px' onpointerdown=&quot;parent.document.title='heard '+event.clientX+' '+parent.document.title&quot;>in"></iframe>"#;
    // Its first button raises a dialog a moment later, its second goes to another page.
    const LATER: &str = "<!doctype html><title>later</title>\
        <button style='position:fixed;left:0;top:0;width:200px;height:100px' \
          onclick=\"setTimeout(() => alert('wait'), 3000)\">alert</button>\
        <button style='position:fixed;left:0;top:120px;width:200px;height:40px' \
          onclick=\"setTimeout(() => location = '/second', 3000)\">go</button>";
    // Half a character in its button's text.
    const LONE: &str = "<!doctype html><title>lone</title>\
        <button style='position:fixed;left:0;top:0;width:200px;height:100px'>x</button>\
        <script>document.querySelector('button').textContent = \
          'a' + String.fromCharCode(0xd800) + 'b'</script>";
    const SELECT: &str = "<!doctype html><title>select</title>\
        <select style='position:fixed;left:0;top:0;width:200px;height:40px' \
          onchange=\"document.title='chose '+this.value\">\
          <option value=one>One</option><optgroup label=more><option value=two>Two</option>\
          </optgroup><option value=three disabled>Three</option>\
          <option value=four hidden>Four</option></select>";
    // The second selection is replaced by the page's own handler.
    const COPY: &str = "<!doctype html><title>copy</title><p id=first>copy me</p>\
        <script>getSelection().selectAllChildren(first);\
          onkeydown = (event) => { if (event.key === 'r') \
            document.oncopy = (copy) => { copy.clipboardData.setData('text/plain', 'replaced'); \
              copy.preventDefault(); }; };</script>";
    // A board that zooms itself, and a page that leaves the wheel to the browser.
    const BOARD: &str = "<!doctype html><title>board</title>\
        <style>body{margin:0;overflow:hidden}div{height:100vh;touch-action:none}</style><div></div>\
        <script>document.querySelector('div').addEventListener('wheel', (event) => {\
          event.preventDefault();\
          document.title = [event.ctrlKey || event.metaKey ? 'zoom' : 'pan', event.ctrlKey,\
            event.deltaY, event.clientX, event.clientY].join(' '); }, { passive: false });</script>";
    const TALL: &str = "<!doctype html><title>tall</title><body style='height:5000px'>\
        <script>let wheels = 0;\
          addEventListener('wheel', (event) => { wheels++;\
            document.title = 'wheel ' + wheels + ' ' + event.defaultPrevented; });\
          addEventListener('scroll', () => { document.title = 'scrolled ' + scrollY; });</script>";
    // A box that moves until the button is pressed.
    const MOVING: &str = "<!doctype html><title>moving</title>\
        <style>div{width:200px;height:100px;background:red;animation:m 1s linear infinite alternate}\
          @keyframes m{to{transform:translateX(500px)}}</style><div></div>\
        <button style='position:fixed;left:0;top:120px;width:200px;height:40px' \
          onclick=\"document.querySelector('div').style.animation='none'\">stop</button>";
    // Its service worker sets a badge, which would end a worker left as it is.
    const BADGE: &str = "<!doctype html><title>waiting</title><script>\
        navigator.serviceWorker.onmessage = (event) => { document.title = event.data; };\
        navigator.serviceWorker.register('/worker.js');\
        navigator.serviceWorker.ready.then((ready) => ready.active.postMessage('badge'));</script>";
    const WORKER: &str = "onmessage = async (event) => { let said = 'badged';\
        try { await navigator.setAppBadge(1); await navigator.clearAppBadge(); }\
        catch (error) { said = 'threw ' + error; }\
        event.source.postMessage(said); };";
    let worker = [(header::CONTENT_TYPE, "text/javascript")];
    let router = Router::new()
        .route("/moving", get(|| async { Html(MOVING) }))
        .route("/badge", get(|| async { Html(BADGE) }))
        .route("/worker.js", get(move || async move { (worker, WORKER) }))
        .route("/copy", get(|| async { Html(COPY) }))
        .route("/board", get(|| async { Html(BOARD) }))
        .route("/tall", get(|| async { Html(TALL) }))
        .route("/select", get(|| async { Html(SELECT) }))
        .route("/opener", get(|| async { Html(OPENER) }))
        .route("/closer", get(|| async { Html(CLOSER) }))
        .route("/", get(|| async { Html(FIRST) }))
        .route("/second", get(|| async { Html(SECOND) }))
        .route("/react", get(|| async { Html(REACT) }))
        .route("/deaf", get(|| async { Html(DEAF) }))
        .route("/later", get(|| async { Html(LATER) }))
        .route("/lone", get(|| async { Html(LONE) }))
        .route("/pick", get(|| async { Html(PICK) }))
        .route("/form", get(|| async { Html(FORM) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    Ok(format!("http://{address}/"))
}

/// The processes whose command line names a path under `directory`.
pub fn processes_under(directory: &std::path::Path) -> Vec<u32> {
    let wanted = directory.display().to_string();
    let Ok(entries) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse::<u32>().ok())
        .filter(|pid| {
            std::fs::read(format!("/proc/{pid}/cmdline"))
                .is_ok_and(|line| String::from_utf8_lossy(&line).contains(&wanted))
        })
        .collect()
}

/// What the page of a tab in the app answers the server: one that shows
/// `http://localhost:5173/`, called "In the app", and is 1000 by 600.
pub fn app_page(message: &str) -> anyhow::Result<(String, String)> {
    let asked: Value = serde_json::from_str(message)?;
    let method = asked["method"].as_str().unwrap_or_default().to_owned();
    let result = match method.as_str() {
        "Target.getTargets" => {
            json!({ "targetInfos": [{ "type": "page", "targetId": "page" }] })
        }
        "Target.attachToTarget" => json!({ "sessionId": "session" }),
        "Page.getFrameTree" => json!({
            "frameTree": { "frame": { "id": "main", "url": "http://localhost:5173/" } }
        }),
        "Page.getNavigationHistory" => json!({ "currentIndex": 0, "entries": [{ "id": 1 }] }),
        "Page.createIsolatedWorld" => json!({ "executionContextId": 9 }),
        "Runtime.evaluate" => {
            let expression = asked["params"]["expression"].as_str().unwrap_or_default();
            let value = match expression {
                "document.readyState" => json!("complete"),
                "document.title" => json!("In the app"),
                "navigator.pdfViewerEnabled" => json!(true),
                size if size.contains("innerWidth") => json!({ "width": 1000, "height": 600 }),
                _ => Value::Null,
            };
            json!({ "result": { "value": value } })
        }
        _ => json!({}),
    };
    let mut answer = json!({ "id": asked["id"], "result": result });
    if let Some(session) = asked.get("sessionId") {
        answer["sessionId"] = session.clone();
    }
    Ok((method, answer.to_string()))
}
