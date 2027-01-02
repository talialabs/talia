//! A machine made of shell scripts, a device hub that answers from a table and
//! the parts of the server the feature needs. No real device tool is run.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use axum::Router;
use axum::body::Bytes;
use axum::extract::State as Shared;
use axum::http::request::Parts;
use axum::http::{Method, StatusCode, Uri, header};
use axum::response::{IntoResponse as _, Response};
use futures_util::StreamExt as _;
use futures_util::stream::BoxStream;
use serde_json::{Value, json};
use talia_app::{ClientSession, Feature, Registry, RpcError, ServerOptions};
use talia_auth::{Connection, SessionCheck, TicketUse};
use talia_contracts::{SecretReference, ServerSettings};
use talia_kernel::{Cause, Env, SecretReader, SettingsReader, SettingsWriter};
use talia_prims::{SeededRandom, SystemClock, Uuids};
use talia_provider::Secret;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

const TOOLS: [(&str, &str, &str); 2] = [
    ("expo-device-hub", "0.26.1", "dist/server/cli.mjs"),
    ("agent-device", "0.22.0", "bin/agent-device.mjs"),
];

pub fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

fn executable(path: &Path, text: &str) -> anyhow::Result<()> {
    fs::create_dir_all(path.parent().unwrap_or(path))?;
    // Written by a child of its own: a file this process still has open for
    // writing elsewhere cannot be run (`ETXTBSY`).
    let mut file = fs::File::create(path)?;
    file.write_all(text.as_bytes())?;
    file.set_permissions(fs::Permissions::from_mode(0o755))?;
    Ok(())
}

/// The script of one program: it notes how it was called and answers from the
/// table.
fn program(name: &str, table: &Value, log: &Path) -> String {
    let mut script = String::from("#!/bin/sh\n");
    // The server's own Node also runs the maintenance and encoder scripts.
    script.push_str(
        "if [ \"$1\" = -e ]; then case \"$2\" in *-encoders*) echo ' V....D libx264';; esac; \
         exit 0; fi\n",
    );
    if name == "node" {
        script.push_str(
            "case \"$1\" in *cli.mjs) echo '  Local: http://localhost/?token=hub-token'; exec \
             /bin/sleep 600;; esac\n",
        );
    }
    let log = quoted(&log.to_string_lossy());
    script.push_str(&format!("printf '%s\\n' \"{name} $*\" >> {log}\n"));
    script.push_str("case \"$*\" in\n");
    for (args, answer) in table.as_object().into_iter().flatten() {
        let text = |key: &str| answer.get(key).and_then(Value::as_str).unwrap_or_default();
        let code = answer.get("code").and_then(Value::as_i64).unwrap_or(0);
        script.push_str(&format!(
            "{}) printf '%s' {}; printf '%s' {} >&2; exit {code};;\n",
            quoted(args),
            quoted(text("stdout")),
            quoted(text("stderr")),
        ));
    }
    script.push_str("esac\nexit 1\n");
    script
}

/// What programs note in a file, one after another. The file stays: a note that came between a look at it
/// and its removal would be lost.
pub struct Notes {
    file: PathBuf,
    /// So many bytes were looked at.
    seen: Mutex<usize>,
}

impl Notes {
    pub fn new(file: PathBuf) -> Self {
        let seen = Mutex::default();
        Self { file, seen }
    }

    /// Those since the last look that are there as a whole: each ends with `end`.
    pub fn take(&self, end: &str) -> String {
        let all = fs::read(&self.file).unwrap_or_default();
        let mut seen = lock(&self.seen);
        let new = String::from_utf8_lossy(&all[*seen..]).into_owned();
        let whole = new.rfind(end).map_or(0, |at| at + end.len());
        *seen += whole;
        new[..whole].to_owned()
    }
}

/// The files of one scenario.
pub struct Machine {
    pub dir: tempfile::TempDir,
    commands: Notes,
    pub environment: Vec<(OsString, OsString)>,
}

impl Machine {
    pub fn new(scenario: &Value) -> anyhow::Result<Self> {
        let dir = tempfile::tempdir()?;
        let base = dir.path().to_owned();
        let bin = base.join("bin");
        let log = base.join("commands.log");
        let programs = &scenario["programs"];
        executable(&bin.join("node"), &program("node", &programs["node"], &log))?;
        if let Some(table) = programs.get("xcrun") {
            executable(&bin.join("xcrun"), &program("xcrun", table, &log))?;
        }
        let mut environment: Vec<(OsString, OsString)> = vec![
            ("HOME".into(), base.join("home").into()),
            ("PATH".into(), bin.into()),
        ];
        if scenario["sdk"] == true {
            let sdk = base.join("sdk");
            for (folder, name) in [("platform-tools", "adb"), ("emulator", "emulator")] {
                executable(
                    &sdk.join(folder).join(name),
                    &program(name, &programs[name], &log),
                )?;
            }
            environment.push(("ANDROID_HOME".into(), sdk.into()));
        }
        if scenario["tools"] == true {
            for (name, version, entry) in TOOLS {
                let install = base.join("tools").join(name).join(version);
                let entry = install.join("node_modules").join(name).join(entry);
                fs::create_dir_all(entry.parent().unwrap_or(&install))?;
                fs::write(entry, "")?;
                fs::write(install.join(".install-complete"), version)?;
            }
        }
        fs::create_dir_all(base.join("userdata"))?;
        Ok(Self {
            dir,
            commands: Notes::new(log),
            environment,
        })
    }

    /// The programs run since the last look, in no particular order.
    pub fn take_commands(&self) -> Vec<String> {
        let text = self.commands.take("\n");
        let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
        lines.sort();
        lines
    }

    pub fn options(&self) -> ServerOptions {
        let base: PathBuf = self.dir.path().to_owned();
        ServerOptions {
            host: None,
            port: 0,
            state_dir: base.join("userdata"),
            cwd: base.clone(),
            base_dir: base,
            static_dir: None,
            no_browser: true,
            auto_bootstrap_project_from_cwd: false,
        }
    }
}

#[derive(Clone)]
struct HubTable {
    answers: Arc<BTreeMap<String, Value>>,
    requests: Arc<Mutex<Vec<String>>>,
}

async fn answer(
    Shared(hub): Shared<HubTable>,
    method: Method,
    uri: Uri,
    body: Bytes,
) -> (StatusCode, String) {
    if uri.path() == "/readyz" {
        return (StatusCode::OK, "ok".to_owned());
    }
    let mut request = format!("{method} {}", uri);
    if !body.is_empty() {
        request.push(' ');
        request.push_str(&String::from_utf8_lossy(&body));
    }
    lock(&hub.requests).push(request);
    let Some(found) = hub.answers.get(&format!("{method} {}", uri.path())) else {
        return (StatusCode::NOT_FOUND, "{}".to_owned());
    };
    let status = found
        .get("status")
        .and_then(Value::as_u64)
        .and_then(|code| u16::try_from(code).ok())
        .and_then(|code| StatusCode::from_u16(code).ok())
        .unwrap_or(StatusCode::OK);
    let body = match found.get("body") {
        Some(Value::String(text)) => text.clone(),
        Some(value) => value.to_string(),
        None => "{}".to_owned(),
    };
    (status, body)
}

/// The device hub on a loopback port.
pub struct Hub {
    pub port: u16,
    table: HubTable,
    server: tokio::task::JoinHandle<()>,
}

impl Hub {
    pub async fn start(answers: &Value) -> anyhow::Result<Self> {
        let table = HubTable {
            answers: Arc::new(
                answers
                    .as_object()
                    .into_iter()
                    .flatten()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
            ),
            requests: Arc::default(),
        };
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let app = Router::new().fallback(answer).with_state(table.clone());
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self {
            port,
            table,
            server,
        })
    }

    /// The requests since the last look, in no particular order.
    pub fn take_requests(&self) -> Vec<String> {
        let mut requests = std::mem::take(&mut *lock(&self.table.requests));
        requests.sort();
        requests
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.server.abort();
    }
}

/// The server settings, changed as `server.updateSettings` changes them.
pub struct Settings(Mutex<Value>, watch::Sender<()>);

impl Settings {
    pub fn new(initial: &Value) -> Arc<Self> {
        Arc::new(Self(Mutex::new(initial.clone()), watch::Sender::new(())))
    }
}

impl SettingsReader for Settings {
    fn current(&self) -> Arc<ServerSettings> {
        let value = lock(&self.0).clone();
        Arc::new(serde_json::from_value(value).unwrap_or_else(|error| {
            panic!("the test's settings do not decode: {error}");
        }))
    }

    fn changes(&self) -> BoxStream<'static, ()> {
        futures_util::stream::unfold(self.1.subscribe(), |mut changed| async move {
            changed.changed().await.ok()?;
            Some(((), changed))
        })
        .boxed()
    }
}

#[async_trait]
impl SettingsWriter for Settings {
    async fn update(&self, patch: Value) -> Result<Arc<ServerSettings>, Cause> {
        {
            let mut current = lock(&self.0);
            for (key, value) in patch.as_object().into_iter().flatten() {
                current[key] = value.clone();
            }
        }
        self.1.send_replace(());
        Ok(SettingsReader::current(self))
    }
}

/// The sessions of two tokens: `read` may look, `operate` may also control. The
/// ticket `good` is the reader's.
#[derive(Default)]
pub struct Sessions {
    /// Cancelled when the sessions are revoked.
    pub ended: CancellationToken,
}

fn session(operate: bool) -> ClientSession {
    let mut scopes = vec!["orchestration:read"];
    if operate {
        scopes.push("orchestration:operate");
    }
    ClientSession {
        session_id: "session".to_owned(),
        client_id: "client".to_owned(),
        scopes: scopes.into_iter().map(str::to_owned).collect(),
        query: BTreeMap::new(),
    }
}

#[async_trait]
impl SessionCheck for Sessions {
    async fn authenticate(&self, parts: &Parts) -> Result<ClientSession, Response> {
        let header = parts.headers.get(header::AUTHORIZATION);
        match header.and_then(|value| value.to_str().ok()) {
            Some("Bearer read") => Ok(session(false)),
            Some("Bearer operate") => Ok(session(true)),
            _ => Err(StatusCode::UNAUTHORIZED.into_response()),
        }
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
        if query.split('&').any(|pair| pair == "wsTicket=good") {
            return Ok(session(false));
        }
        self.authenticate(parts).await
    }

    fn authorize(&self, _: &ClientSession, _: &str, _: &Value) -> Result<(), RpcError> {
        Ok(())
    }

    async fn connected(&self, _session: &ClientSession) -> Connection {
        Connection::new(self.ended.clone(), ())
    }
}

/// Stands in for the rest of the server.
pub struct Around {
    pub options: ServerOptions,
    pub settings: Arc<Settings>,
}

impl Feature for Around {
    fn name(&self) -> &'static str {
        "around"
    }

    fn register(&self, app: &mut Registry) {
        let clock = Arc::new(SystemClock::new());
        let random = Arc::new(SeededRandom::from_text("devices"));
        app.provides(Arc::new(Env {
            clock: clock.clone(),
            uuids: Arc::new(Uuids::new(random, clock)),
        }));
        app.provides(Arc::new(self.options.clone()));
        app.provides::<dyn SettingsReader>(self.settings.clone());
        app.provides::<dyn SettingsWriter>(self.settings.clone());
        app.provides::<dyn SessionCheck>(Arc::new(Sessions::default()));
        app.provides::<dyn SecretReader>(Arc::new(Vault(self.settings.clone())));
    }
}

/// A vault that holds one secret, `item/readable`.
struct Vault(Arc<Settings>);

#[async_trait]
impl SecretReader for Vault {
    async fn read(&self, references: &[SecretReference], _: bool) -> Vec<Option<Secret>> {
        let held = |reference: &SecretReference| reference.reference.as_ref() == "item/readable";
        references
            .iter()
            .map(|reference| held(reference).then(|| Secret::new("vault-token")))
            .collect()
    }

    async fn invalidate(&self, _: Option<&[SecretReference]>) {}

    fn label(&self, provider: &str) -> String {
        let settings = serde_json::to_value(&self.0.current().secret_providers);
        let label = settings.unwrap_or_default()[provider]["label"]
            .as_str()
            .map(str::to_owned);
        label.unwrap_or_else(|| provider.to_owned())
    }
}

/// A scenario's machine with the feature on it.
pub fn settings_of(scenario: &Value) -> Value {
    match &scenario["settings"] {
        Value::Object(map) => Value::Object(map.clone()),
        _ => json!({}),
    }
}
