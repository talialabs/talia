use std::collections::HashMap;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use talia_prims::ManualClock;
use talia_tunnel::{Connector, FOLDER, Files, OVERRIDE, RelayClient, Setting, State, Variables};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

pub const HOST: &str = "talia.example.org";
/// Where talia listens, as far as the connector knows.
pub const PORT: u16 = 41_234;
const PATIENCE: Duration = Duration::from_secs(30);

pub const REGISTERED: &str = "INF Registered tunnel connection connIndex=0 protocol=quic";
pub const RECONFIGURED: &str = "INF Updated to new configuration config=\"{}\" version=1";

/// `HOME` is talia's folder for the tunnel; so is the working directory.
const PROGRAM: &str = r#"#!/bin/sh
if [ "$1" = version ]; then echo "cloudflared version 2026.12.2 (built today)"; exit 0; fi
trap 'echo ended >> ends; [ -e lingers ] || exit 0' TERM
env > environment
echo "$*" >> starts
cat says >&2
if [ -e quits ]; then exit 1; fi
while :; do sleep 1 & wait $!; done
"#;

pub fn token() -> String {
    let json = r#"{"a":"account","t":"7a11a000-0000-4000-8000-000000000001","s":"c2VjcmV0"}"#;
    base64::engine::general_purpose::STANDARD.encode(json)
}

/// Status and body by path.
type Answers = HashMap<String, (u16, Vec<u8>)>;

/// Answers `GET`s of `/config`, `/ready` and whatever else a test puts here.
#[derive(Clone)]
pub struct Site {
    pub address: String,
    answers: Arc<Mutex<Answers>>,
}

impl Site {
    pub async fn open() -> Self {
        let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let site = Self {
            address: socket.local_addr().unwrap().to_string(),
            answers: Arc::default(),
        };
        let answers = Arc::clone(&site.answers);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = socket.accept().await {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    match stream.read_u8().await {
                        Ok(byte) => head.push(byte),
                        Err(_) => break,
                    }
                }
                let head = String::from_utf8(head).unwrap();
                let path = head.split(' ').nth(1).unwrap_or_default();
                let answer = answers.lock().unwrap().get(path).cloned();
                let (status, body) = answer.unwrap_or((404, Vec::new()));
                let head = format!(
                    "HTTP/1.1 {status} X\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
            }
        });
        site
    }

    pub fn answers(&self, path: &str, status: u16, body: impl Into<Vec<u8>>) {
        let mut answers = self.answers.lock().unwrap();
        answers.insert(path.to_owned(), (status, body.into()));
    }

    pub fn leads_to(&self, service: &str) {
        self.leads(&format!(
            r#"{{"hostname":"{HOST}","service":"{service}"}},"#
        ));
    }

    /// With these rules before the last one, which answers 404.
    pub fn leads(&self, rules: &str) {
        let config = format!(
            r#"{{"version":0,"config":{{"ingress":[{rules}{{"hostname":"","path":"","service":"http_status:404","Handlers":null,"originRequest":{{"connectTimeout":30}}}}],"warp-routing":{{}},"originRequest":{{}}}}}}"#
        );
        self.answers("/config", 200, config);
    }
}

pub struct Bench {
    pub folder: TempDir,
    pub clock: ManualClock,
    pub metrics: Site,
    pub variables: Variables,
    pub state: watch::Receiver<State>,
    stop: CancellationToken,
    run: Option<JoinHandle<()>>,
    connector: Arc<Connector>,
}

impl Bench {
    pub async fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("cloudflared");
        std::fs::write(&program, PROGRAM).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let variables: HashMap<&str, String> = [
            (OVERRIDE, program.display().to_string()),
            ("PATH", std::env::var("PATH").unwrap()),
            ("TUNNEL_TOKEN", "another tunnel's".to_owned()),
            ("TUNNEL_URL", "http://127.0.0.1:22".to_owned()),
            ("TUNNEL_REGION", "us".to_owned()),
        ]
        .into();
        let variables: Variables = Arc::new(move |name| variables.get(name).cloned());
        let clock = ManualClock::at(0);
        let shared: Arc<dyn talia_prims::Clock> = Arc::new(clock.clone());
        let client = RelayClient::new(folder.path(), Arc::clone(&variables), Arc::clone(&shared));
        let setting = Setting {
            host: HOST.parse().unwrap(),
            token_file: Files::of(folder.path()).token(),
        };
        let connector = Connector::new(
            setting,
            PORT,
            folder.path(),
            Arc::new(client),
            Arc::clone(&variables),
            shared,
        );
        let metrics = Site::open().await;
        metrics.leads_to(&format!("http://127.0.0.1:{PORT}"));
        metrics.answers("/ready", 200, r#"{"status":200,"readyConnections":4}"#);
        let bench = Self {
            state: connector.state(),
            connector: Arc::new(connector),
            folder,
            clock,
            metrics,
            variables,
            stop: CancellationToken::new(),
            run: None,
        };
        std::fs::create_dir(bench.path("")).unwrap();
        std::fs::create_dir(bench.folder.path().join("secrets")).unwrap();
        bench.write_token(0o600);
        bench.registers();
        bench
    }

    /// In talia's folder for the tunnel.
    pub fn path(&self, name: &str) -> PathBuf {
        self.folder.path().join(FOLDER).join(name)
    }

    pub fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap_or_default()
    }

    pub fn token_file(&self) -> PathBuf {
        Files::of(self.folder.path()).token()
    }

    pub fn write_token(&self, mode: u32) {
        let path = self.token_file();
        std::fs::write(&path, token() + "\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    /// What the program says from its next start on.
    pub fn says(&self, lines: &[&str]) {
        let metrics = format!(
            "INF Starting metrics server on {}/metrics",
            self.metrics.address
        );
        let lines: Vec<&str> = [metrics.as_str()]
            .into_iter()
            .chain(lines.iter().copied())
            .collect();
        std::fs::write(self.path("says"), lines.join("\n") + "\n").unwrap();
    }

    /// With settings of Cloudflare's, which come next.
    pub fn registers(&self) {
        self.says(&[REGISTERED, RECONFIGURED]);
    }

    /// The program is started by a script, as some packages do, which then
    /// does `rest`.
    pub fn wrapped(&self, rest: &str) {
        let program = self.folder.path().join("cloudflared");
        std::fs::rename(&program, program.with_extension("real")).unwrap();
        let script =
            format!("#!/bin/sh\n[ \"$1\" = version ] && exec \"$0.real\" \"$@\"\n{rest}\n");
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    pub fn quits(&self) {
        std::fs::write(self.path("quits"), "").unwrap();
    }

    pub fn start(&mut self) {
        let (connector, stop) = (Arc::clone(&self.connector), self.stop.clone());
        self.run = Some(tokio::spawn(async move { connector.run(stop).await }));
    }

    pub async fn reaches(&mut self, wanted: impl Fn(&State) -> bool) -> State {
        let state = tokio::time::timeout(PATIENCE, self.state.wait_for(wanted)).await;
        state.expect("the state in time").unwrap().clone()
    }

    pub fn starts(&self) -> usize {
        self.read("starts").lines().count()
    }

    pub async fn stop(&mut self) {
        self.stop.cancel();
        let run = self.run.take().expect("it runs");
        tokio::time::timeout(PATIENCE, run)
            .await
            .expect("it ends")
            .unwrap();
    }
}

/// Waits for something outside the test's own tasks.
pub async fn until(what: &str, holds: impl Fn() -> bool) {
    let waiting = async {
        while !holds() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let waited = tokio::time::timeout(PATIENCE, waiting).await;
    assert!(waited.is_ok(), "{what}");
}

pub fn mode(path: &Path) -> u32 {
    path.metadata().unwrap().permissions().mode() & 0o777
}
