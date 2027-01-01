//! A tunnel from `talia tunnel setup` to `remove`, and who gets in through it.
//! `cloudflared` is a script here that only says it is connected; the test
//! takes its place, and Cloudflare's, and sends what those would.
#![allow(clippy::unwrap_used)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use p256::ecdsa::signature::hazmat::PrehashSigner as _;
use p256::ecdsa::{Signature, SigningKey};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;

use crate::client::QUERY;
use crate::server::{Home, PATIENCE, Server, command_on, mode, path};
use crate::sign_in::http_with;
use crate::strangers;

/// Ends its first part as the names that the account service of Talia Connect
/// gives.
pub const HOST: &str = "talia-0123456789abcdef.example.org";

const PROGRAM: &str = r#"#!/bin/sh
if [ "$1" = version ]; then echo "cloudflared version 2026.12.2 (built today)"; exit 0; fi
echo $$ >> pids
echo "INF Starting metrics server on ADDRESS/metrics" >&2
echo "INF Registered tunnel connection connIndex=0 protocol=quic" >&2
echo 'INF Updated to new configuration config="{}" version=1' >&2
while :; do sleep 1 & wait $!; done
"#;

pub fn token() -> String {
    let json = r#"{"a":"account","t":"7a11a000-0000-4000-8000-000000000001","s":"c2VjcmV0"}"#;
    base64::engine::general_purpose::STANDARD.encode(json)
}

/// What `cloudflared` says of itself: it hands `HOST` to `service`.
async fn metrics(service: Arc<Mutex<String>>) -> String {
    let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = socket.accept().await {
            let mut asked = [0; 4096];
            let _ = stream.read(&mut asked).await;
            let service = service.lock().unwrap().clone();
            let body = format!(
                r#"{{"version":1,"config":{{"ingress":[{{"hostname":"{HOST}","service":"{service}"}},{{"service":"http_status:404"}}]}}}}"#
            );
            let head = "HTTP/1.1 200 OK\r\nConnection: close\r\n";
            let answer = format!("{head}Content-Length: {}\r\n\r\n{body}", body.len());
            let _ = stream.write_all(answer.as_bytes()).await;
        }
    });
    address
}

pub struct Answer {
    pub status: u16,
    pub head: String,
    pub body: String,
}

/// No command of a test gets to the services of whoever runs it: these are found
/// first, and say that there is no manager to talk to.
fn no_managers(folder: &std::path::Path) {
    std::fs::create_dir(folder).unwrap();
    let script = "#!/bin/sh\necho 'Failed to connect to bus: No medium found' >&2\nexit 1\n";
    for name in [
        "systemctl",
        "systemd-run",
        "loginctl",
        "journalctl",
        "launchctl",
        "sudo",
    ] {
        let program = folder.join(name);
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// Cloudflare and `cloudflared`, on their way to a server.
pub struct Tunnel {
    pub to: String,
}

impl Tunnel {
    pub async fn ask(&self, line: &str, headers: &[(&str, &str)], body: &str) -> Answer {
        let mut request = format!("{line} HTTP/1.1\r\nConnection: close\r\nHost: {HOST}\r\n");
        for (name, value) in headers {
            request += &format!("{name}: {value}\r\n");
        }
        request += &format!(
            "CF-Ray: 8a1\r\nCF-Connecting-IP: 203.0.113.9\r\nX-Forwarded-Proto: https\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        exchange(&self.to, &request).await
    }
}

pub async fn exchange(to: &str, request: &str) -> Answer {
    let mut socket = TcpStream::connect(to).await.unwrap();
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut answer = Vec::new();
    let read = socket.read_to_end(&mut answer);
    let read = tokio::time::timeout(PATIENCE, read).await;
    read.expect("an answer in time").unwrap();
    let answer = String::from_utf8_lossy(&answer).into_owned();
    let (head, body) = answer.split_once("\r\n\r\n").expect("an answer");
    Answer {
        status: head.split(' ').nth(1).unwrap().parse().unwrap(),
        head: head.to_owned(),
        body: body.to_owned(),
    }
}

pub struct Bench {
    pub home: Home,
    program: PathBuf,
    /// Where the tunnel leads to at Cloudflare.
    service: Arc<Mutex<String>>,
}

impl Bench {
    pub async fn new() -> Self {
        let home = Home::new();
        let service = Arc::default();
        let address = metrics(Arc::clone(&service)).await;
        let program = home.path().join("cloudflared");
        std::fs::write(&program, PROGRAM.replace("ADDRESS", &address)).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        no_managers(&home.path().join("managers"));
        let web = home.path().join("web");
        std::fs::create_dir(&web).unwrap();
        std::fs::write(web.join("index.html"), "<title>the app</title>").unwrap();
        std::fs::write(home.path().join("key"), token() + "\n").unwrap();
        let owners = std::fs::Permissions::from_mode(0o600);
        std::fs::set_permissions(home.path().join("key"), owners).unwrap();
        Self {
            home,
            program,
            service,
        }
    }

    /// A server with real sign-in, and its way out for the pairing links.
    pub async fn start(&self) -> (Server, Tunnel) {
        self.spawn(self.command()).await
    }

    /// The same with these arguments too.
    pub async fn start_with(&self, arguments: &[&str]) -> (Server, Tunnel) {
        let mut command = self.command();
        command.args(arguments);
        self.spawn(command).await
    }

    /// The same as a desktop app starts it.
    #[cfg(target_os = "linux")]
    pub async fn start_by_app(&self) -> (Server, Tunnel) {
        use std::os::fd::AsRawFd as _;

        let line = self.home.path().join("envelope");
        std::fs::write(&line, crate::desktop::envelope()).unwrap();
        let line = std::fs::File::open(&line).unwrap();
        // Inherited, as what a parent hands over is.
        rustix::io::fcntl_setfd(&line, rustix::io::FdFlags::empty()).unwrap();
        self.start_with(&[&format!("--bootstrap-fd={}", line.as_raw_fd())])
            .await
    }

    /// What [`Bench::start`] runs, but for where its output goes.
    fn command(&self) -> Command {
        let mut command = command_on(&self.home, "0");
        command
            .env_remove("TALIA_TEST_SESSION")
            .env("T3CODE_CLOUDFLARED_PATH", &self.program)
            .arg("--log-level=debug")
            .arg("--static-dir")
            .arg(self.home.path().join("web"));
        command
    }

    async fn spawn(&self, mut command: Command) -> (Server, Tunnel) {
        command.stdout(Stdio::piped());
        let server = Server::spawn(command).await;
        let to = server.origin.strip_prefix("http://").unwrap().to_owned();
        self.lead_to(&to);
        (server, Tunnel { to })
    }

    /// Has Cloudflare send what comes for `HOST` to this address.
    pub fn lead_to(&self, address: &str) {
        *self.service.lock().unwrap() = format!("http://{address}");
    }

    /// `talia tunnel …`: whether it went well, and all that it said.
    async fn tunnel(&self, arguments: &[&str]) -> (bool, String) {
        self.talia(&[&["tunnel"], arguments].concat(), &[]).await
    }

    /// Any command of `talia` about this server.
    pub async fn talia(&self, arguments: &[&str], variables: &[(&str, &str)]) -> (bool, String) {
        let (well, answer, beside) = self.talia_apart(arguments, variables).await;
        (well, answer + &beside)
    }

    /// The same, with the answer apart from what is said to a person meanwhile:
    /// scripts read only the answer.
    pub async fn talia_apart(
        &self,
        arguments: &[&str],
        variables: &[(&str, &str)],
    ) -> (bool, String, String) {
        let mut command = Command::new(env!("CARGO_BIN_EXE_talia"));
        command
            .env_clear()
            .env("PATH", format!("{}:{}", self.managers().display(), path()))
            .env("HOME", self.home.path().join("home"))
            // Nor is one fetched.
            .env("T3CODE_CLOUDFLARED_PATH", &self.program)
            .env("TALIA_MODEL_MANIFEST_URL", "")
            .env(talia_agent_scope::SWITCH, "")
            .envs(variables.iter().copied())
            .current_dir(self.home.path())
            .args(arguments)
            .arg("--base-dir")
            .arg(self.home.base_dir())
            .stdin(Stdio::null())
            .kill_on_drop(true);
        let output = tokio::time::timeout(PATIENCE, command.output()).await;
        let output = output.expect("it ends in time").unwrap();
        let text = |said| String::from_utf8(said).unwrap();
        let (answer, beside) = (text(output.stdout), text(output.stderr));
        (output.status.success(), answer, beside)
    }

    /// Where `systemctl` and the like are looked for first.
    pub fn managers(&self) -> PathBuf {
        self.home.path().join("managers")
    }

    pub async fn set_up(&self) -> (bool, String) {
        let address = format!("https://{HOST}");
        self.tunnel(&["setup", "--token-file", "key", "--address", &address])
            .await
    }

    fn state(&self, name: &str) -> PathBuf {
        self.home.state_dir().join(name)
    }

    /// Each `cloudflared` that was started.
    fn pids(&self) -> Vec<String> {
        let pids = std::fs::read_to_string(self.state("tunnel/pids")).unwrap_or_default();
        pids.lines().map(str::to_owned).collect()
    }
}

/// A test that fails does not get to its `stop`: end what it leaves running.
impl Drop for Bench {
    fn drop(&mut self) {
        let program = self.program.display().to_string();
        for pid in self.pids() {
            let line = std::fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default();
            if String::from_utf8_lossy(&line).contains(&program) {
                let _ = std::process::Command::new("kill").arg(&pid).status();
            }
        }
    }
}

/// Whether a process lives. Only Linux says; elsewhere what is expected.
fn runs(pid: &str, expected: bool) -> bool {
    if !cfg!(target_os = "linux") {
        return expected;
    }
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    let state = stat
        .rsplit(") ")
        .next()
        .and_then(|rest| rest.chars().next());
    state.is_some_and(|state| state != 'Z')
}

pub async fn connected(server: &Server) {
    let mut log = server.log.clone();
    let registered = log.wait(|line| line.contains("connection registered").then_some(()));
    let registered = tokio::time::timeout(PATIENCE, registered).await;
    registered.expect("in time").expect("a tunnel");
}

pub async fn public_link(server: &mut Server) -> String {
    let mut lines = BufReader::new(server.take_stdout()).lines();
    let link = async {
        while let Some(line) = lines.next_line().await.unwrap() {
            if let Some(link) = line.strip_prefix("Public pairing URL: ") {
                return link.to_owned();
            }
        }
        panic!("the server prints no public link");
    };
    tokio::time::timeout(PATIENCE, link).await.expect("a link")
}

#[tokio::test]
async fn a_tunnel_is_taken_up_shown_and_let_go_while_talia_runs() {
    let bench = Bench::new().await;
    assert_eq!(bench.tunnel(&["status"]).await.1, "No tunnel is set up.\n");
    let (server, _) = bench.start().await;

    let (well, said) = bench.set_up().await;
    assert!(
        well && said.contains(&format!("The tunnel is open: https://{HOST}")),
        "{said}"
    );
    let kept = bench.state("secrets/tunnel-run-token.bin");
    assert_eq!(std::fs::read_to_string(&kept).unwrap(), token() + "\n");
    assert_eq!(mode(&kept), "600");
    assert_eq!(mode(&bench.state("tunnel")), "700");
    // The program is told of talia's copy; the first file may go.
    std::fs::remove_file(bench.home.path().join("key")).unwrap();
    let (well, said) = bench.tunnel(&["status"]).await;
    assert!(
        well && said.starts_with(&format!("https://{HOST}: it is open, since ")),
        "{said}"
    );
    let pids = bench.pids();
    assert!(pids.len() == 1 && runs(&pids[0], true), "{pids:?}");

    // What a setup that broke off can leave.
    let partial = bench.state("secrets/tunnel-run-token.partial");
    std::fs::write(&partial, token()).unwrap();

    // It does not take a second one in the place of the first.
    std::fs::write(bench.home.path().join("key"), token()).unwrap();
    let (well, said) = bench.set_up().await;
    assert!(!well && said.contains("is set up already"), "{said}");

    let (well, said) = bench.tunnel(&["remove"]).await;
    assert!(
        well && said.contains("the run token is forgotten"),
        "{said}"
    );
    assert!(!runs(&pids[0], false));
    assert!(!kept.exists() && !partial.exists());
    assert_eq!(bench.tunnel(&["status"]).await.1, "No tunnel is set up.\n");
    assert!(
        !server.log.text().contains(&token()),
        "the log has the token"
    );
    server.stop().await;
    assert_eq!(bench.pids().len(), 1);
}

#[tokio::test]
async fn the_token_file_is_the_persons_own_and_closed_to_others() {
    let bench = Bench::new().await;
    // Of root, as it is on every machine.
    let of_root = "/etc/hosts";
    if !rustix::process::geteuid().is_root() {
        let address = format!("https://{HOST}");
        let setup = ["setup", "--token-file", of_root, "--address", &address];
        let (well, said) = bench.tunnel(&setup).await;
        assert!(!well && said.contains("belongs to another user"), "{said}");
    }
    let key = bench.home.path().join("key");
    std::fs::set_permissions(&key, std::fs::Permissions::from_mode(0o644)).unwrap();
    let (well, said) = bench.set_up().await;
    assert!(
        well && said.contains("others on this machine can read it (mode 644)"),
        "{said}"
    );
    assert_eq!(mode(&bench.state("secrets/tunnel-run-token.bin")), "600");
}

/// It still leads to talia's port, and without a setting nothing tells its
/// requests from those of this machine.
#[tokio::test]
async fn one_left_by_a_killed_talia_is_ended_by_whatever_talia_does_next() {
    let bench = Bench::new().await;
    bench.set_up().await;
    let mut ended = 0;
    let mut left = async || {
        let (server, _) = bench.start().await;
        connected(&server).await;
        server.kill().await;
        let pid = bench.pids().pop().unwrap();
        assert!(runs(&pid, true), "it has nobody to end it");
        ended += 1;
        assert_eq!(bench.pids().len(), ended);
        pid
    };

    // `status`, which could not say otherwise that the tunnel is closed.
    let pid = left().await;
    let (well, said) = bench.tunnel(&["status"]).await;
    assert!(well && said.contains("talia does not run"), "{said}");
    assert!(!runs(&pid, false), "after status");

    // `setup`, also when it refuses.
    let pid = left().await;
    let (well, said) = bench.set_up().await;
    assert!(!well && said.contains("is set up already"), "{said}");
    assert!(!runs(&pid, false), "after setup");

    // A server that never opens a tunnel, before it answers anything.
    let pid = left().await;
    let server = Server::spawn(command_on(&bench.home, "0")).await;
    assert!(!runs(&pid, false), "with a session for tests");
    server.stop().await;

    // One that finds none set up any more.
    let pid = left().await;
    let setting = bench.state("tunnel/setting.json");
    std::fs::remove_file(&setting).unwrap();
    let (server, _) = bench.start().await;
    assert!(!runs(&pid, false), "without a setting");
    server.stop().await;
}

#[tokio::test]
async fn a_tunnel_that_leads_elsewhere_is_ended_and_says_why() {
    let bench = Bench::new().await;
    let (server, _) = bench.start().await;
    *bench.service.lock().unwrap() = "ssh://127.0.0.1:22".to_owned();
    let (well, said) = bench.set_up().await;
    assert!(
        !well && said.contains(&format!("{HOST} to ssh://127.0.0.1:22")),
        "{said}"
    );
    assert!(!runs(&bench.pids()[0], false));
    let (_, said) = bench.tunnel(&["status"]).await;
    assert!(
        said.contains("there is none") && said.contains("ssh://"),
        "{said}"
    );
    server.stop().await;
}

const PRETENDING: &[(&str, &str)] = &[
    ("X-Forwarded-For", "127.0.0.1"),
    ("X-Forwarded-Host", "127.0.0.1"),
    ("Forwarded", "for=127.0.0.1;host=localhost"),
    ("X-Real-IP", "127.0.0.1"),
    ("Origin", "http://127.0.0.1"),
    ("Sec-Fetch-Site", "same-origin"),
];

#[tokio::test]
async fn nobody_gets_in_from_the_internet_without_a_code() {
    let bench = Bench::new().await;
    let (_, said) = bench.set_up().await;
    assert!(said.contains("opens when talia starts"), "{said}");
    let (mut server, tunnel) = bench.start().await;
    let link = public_link(&mut server).await;
    connected(&server).await;

    // What there is without a session: the web app and who the server is.
    let page = tunnel.ask("GET /", &[], "").await;
    assert_eq!((page.status, page.body.contains("the app")), (200, true));
    let about = tunnel.ask("GET /.well-known/t3/environment", &[], "").await;
    assert_eq!(about.status, 200);
    // The page asks for notices on a phone only where the machine says that it has them.
    let about = talia_json::parse(&about.body).unwrap();
    assert_eq!(about["capabilities"]["phoneNotices"], Value::Bool(true));
    let session = tunnel.ask("GET /api/auth/session", PRETENDING, "").await;
    assert_eq!(session.status, 200);
    let session = talia_json::parse(&session.body).unwrap();
    assert_eq!(session["authenticated"], Value::Bool(false));

    // Everything else that answers the internet at all, with nothing to show.
    let upgrade: Vec<(&str, &str)> = [
        ("Upgrade", "websocket"),
        ("Sec-WebSocket-Version", "13"),
        ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
    ]
    .iter()
    .chain(PRETENDING)
    .copied()
    .collect();
    for line in [
        "GET /ws?orchestrationProtocol=2",
        "GET /ws/voice",
        "GET /api/preview-stream/ws",
        "GET /api/device-hub/api/devices/ws",
    ] {
        let answer = tunnel.ask(line, &upgrade, "").await;
        assert!(answer.status >= 400, "{line}: {}", answer.head);
        assert!(!answer.head.contains("101 "), "{line}: {}", answer.head);
    }
    let json: Vec<(&str, &str)> = PRETENDING
        .iter()
        .chain(&[("Content-Type", "application/json")])
        .copied()
        .collect();
    for (line, body) in [
        (
            "POST /api/auth/browser-session",
            r#"{"credential":"AAAAAAAAAAAA"}"#,
        ),
        ("POST /oauth/token", "{}"),
        ("POST /oauth/mcp/decision", "{}"),
        ("POST /oauth/mcp/token", "{}"),
        ("POST /api/peer-link/client-pairing", "{}"),
        ("GET /api/links/thread/stream?threadId=a", ""),
        ("GET /api/links/thread/history?threadId=a", ""),
        ("GET /api/links/thread/item?threadId=a", ""),
        (
            "POST /mcp",
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        ),
        (
            "POST /mcp/up/any",
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#,
        ),
        ("GET /api/voice/synthesis/audio?token=wrong", ""),
        (
            "GET /api/preview-stream/download?threadId=a&tabId=b&id=c",
            "",
        ),
        (
            "GET /api/preview-stream/download?threadId=a&tabId=b&id=c&wsTicket=wrong",
            "",
        ),
        (
            "POST /api/preview-stream/upload?threadId=a&tabId=b&wsTicket=wrong",
            "",
        ),
        ("GET /api/device-hub", ""),
        ("GET /api/device-hub/api/devices", ""),
        (
            "GET /api/voice/cloud/openrouter/callback?code=a&state=b",
            "",
        ),
        ("POST /api/hooks/one/wrong", "{}"),
        ("POST /api/hooks/one/wrong/", "{}"),
        ("POST /api/observability/v1/traces", "{}"),
        ("POST /api/attachments/upload/wrong", "a"),
        ("GET /api/assets/wrong/a.png", ""),
        // Closed before their own checks.
        ("GET /api/orchestration/shell", ""),
        ("POST /api/auth/pairing-token", "{}"),
        ("POST /api/projects/mutate", "{}"),
    ] {
        let answer = tunnel.ask(line, &json, body).await;
        assert!(
            answer.status >= 400,
            "{line}: {}\n{}",
            answer.head,
            answer.body
        );
        assert!(
            answer.status < 500,
            "{line}: {}\n{}",
            answer.head,
            answer.body
        );
    }
    // The printed code opens it, once.
    let (address, code) = link.split_once("#token=").unwrap();
    assert_eq!(address, format!("https://{HOST}/pair"));
    let credential = format!(r#"{{"credential":"{code}"}}"#);
    let origin = format!("https://{HOST}");
    let from = [
        ("Content-Type", "application/json"),
        ("Origin", origin.as_str()),
    ];
    let pair = "POST /api/auth/browser-session";
    let paired = tunnel.ask(pair, &from, &credential).await;
    assert_eq!(paired.status, 200, "{}", paired.head);
    assert_eq!(tunnel.ask(pair, &from, &credential).await.status, 401);
    let cookie = paired.head.lines().find_map(|line| {
        let (name, value) = line.split_once(": ")?;
        name.eq_ignore_ascii_case("set-cookie").then_some(value)
    });
    let cookie = cookie.expect("a cookie");
    assert!(cookie.contains("; Secure"), "{cookie}");
    let cookie = ("Cookie", cookie.split(';').next().unwrap());
    let shell = "GET /api/orchestration/shell";
    let protocol = ("X-T3-Orchestration-Protocol", "2");
    assert_eq!(tunnel.ask(shell, &[cookie, protocol], "").await.status, 200);
    // Not when another site's page sends it.
    let other = [cookie, protocol, ("Origin", "https://evil.example")];
    assert!(tunnel.ask(shell, &other, "").await.status >= 400);

    // Nothing says the token.
    let said = server.log.text();
    assert!(!said.contains(&token()), "the log has the run token");
    assert!(!said.contains(code), "the log has the code");
    server.stop().await;
}

/// A phone's proof (DPoP) for a request of `url`.
pub fn proof(method: &str, url: &str, id: &str, token: Option<&str>) -> String {
    let base64 = |bytes: &[u8]| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
    let key = SigningKey::from_slice(&Sha256::digest("a phone")).unwrap();
    let point = key.verifying_key().to_sec1_point(false);
    let (x, y) = point.as_bytes()[1..].split_at(32);
    let header = json!({ "typ": "dpop+jwt", "alg": "ES256", "jwk": {
        "kty": "EC", "crv": "P-256", "x": base64(x), "y": base64(y),
    }});
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let mut claims = json!({ "htm": method, "htu": url, "jti": id, "iat": now.as_secs() });
    if let Some(token) = token {
        claims["ath"] = json!(base64(&Sha256::digest(token)));
    }
    let part = |value: &Value| base64(value.to_string().as_bytes());
    let signed = format!("{}.{}", part(&header), part(&claims));
    let signature: Signature = key.sign_prehash(&Sha256::digest(&signed)).unwrap();
    format!("{signed}.{}", base64(&signature.to_bytes()))
}

pub const SHELL: &str = "/api/orchestration/shell";

/// An address of the server as the internet has it.
pub fn public(path: &str) -> String {
    format!("https://{HOST}{path}")
}

/// The token a pairing code gives the phone through the tunnel.
pub async fn paired(tunnel: &Tunnel, code: &str) -> String {
    let form = format!(
        "grant_type=urn:ietf:params:oauth:grant-type:token-exchange&subject_token={code}\
         &subject_token_type=urn:t3:params:oauth:token-type:environment-bootstrap\
         &requested_token_type=urn:ietf:params:oauth:token-type:access_token"
    );
    let pairing = proof("POST", &public("/oauth/token"), "pair", None);
    let sent = [
        ("Content-Type", "application/x-www-form-urlencoded"),
        ("DPoP", pairing.as_str()),
    ];
    let answer = tunnel.ask("POST /oauth/token", &sent, &form).await;
    assert_eq!(answer.status, 200, "{}", answer.head);
    let answer = talia_json::parse(&answer.body).unwrap();
    answer["access_token"].as_str().unwrap().to_owned()
}

/// The gate looks at the session before the route does: the two share the
/// request's one proof.
#[tokio::test]
async fn a_bound_device_gets_in_from_the_internet_with_its_proofs() {
    let bench = Bench::new().await;
    bench.set_up().await;
    let (mut server, tunnel) = bench.start().await;
    let link = public_link(&mut server).await;
    connected(&server).await;
    let code = link.split_once("#token=").unwrap().1;

    let token = paired(&tunnel, code).await;

    let authorization = format!("DPoP {token}");
    let first = proof("GET", &public(SHELL), "shell", Some(&token));
    let sent = [
        ("Authorization", authorization.as_str()),
        ("DPoP", first.as_str()),
        ("X-T3-Orchestration-Protocol", "2"),
    ];
    let line = format!("GET {SHELL}");
    assert_eq!(tunnel.ask(&line, &sent, "").await.status, 200);
    assert_eq!(tunnel.ask(&line, &sent, "").await.status, 401);
    server.stop().await;
}

/// The status a socket with `ticket` is answered with.
async fn upgraded(server: &Server, ticket: &str, proof: Option<&str>) -> String {
    let host = server.origin.strip_prefix("http://").unwrap();
    let proof = proof.map_or_else(String::new, |proof| format!("DPoP: {proof}\r\n"));
    let request = format!(
        "GET /ws?{QUERY}&wsTicket={ticket} HTTP/1.1\r\nHost: {host}\r\nConnection: Upgrade\r\n\
         Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n{proof}\r\n"
    );
    let mut socket = TcpStream::connect(host).await.unwrap();
    socket.write_all(request.as_bytes()).await.unwrap();
    let mut answer = [0; 12];
    let read = socket.read_exact(&mut answer);
    let read = tokio::time::timeout(PATIENCE, read).await;
    read.expect("an answer in time").unwrap();
    String::from_utf8_lossy(&answer[9..]).into_owned()
}

/// While strangers hold all their connections, a request on one more is looked
/// at once before its route does: a phone's proof still counts once, and a copy
/// of its ticket without its key stays a stranger's.
#[tokio::test]
async fn a_bound_device_gets_in_beside_as_many_strangers_as_there_can_be() {
    let bench = Bench::new().await;
    bench.set_up().await;
    let command = strangers::under(&bench.command(), &format!("-n {}", strangers::DESCRIPTORS));
    let (mut server, tunnel) = bench.spawn(command).await;
    let link = public_link(&mut server).await;
    connected(&server).await;
    let held = strangers::crowd(&server).await;
    let token = paired(&tunnel, link.split_once("#token=").unwrap().1).await;
    let authorization = format!("DPoP {token}");
    let line = format!("GET {SHELL}");

    // Through the tunnel, where there are three looks.
    let through = proof("GET", &public(SHELL), "through", Some(&token));
    let sent = [
        ("Authorization", authorization.as_str()),
        ("DPoP", through.as_str()),
        ("X-T3-Orchestration-Protocol", "2"),
    ];
    assert_eq!(tunnel.ask(&line, &sent, "").await.status, 200);

    // Directly. The proof a second time is a stranger's, and there are enough.
    let url = format!("{}{SHELL}", server.origin);
    let direct = proof("GET", &url, "direct", Some(&token));
    let sent = format!(
        "Authorization: {authorization}\r\nDPoP: {direct}\r\nX-T3-Orchestration-Protocol: 2\r\n"
    );
    let answer = http_with(&server, &line, &sent, None).await;
    assert_eq!(answer.status, 200, "{}", answer.head);
    let answer = http_with(&server, &line, &sent, None).await;
    assert_eq!(answer.status, 503, "{}", answer.head);

    let path = "/api/auth/websocket-ticket/rpc";
    let url = format!("{}{path}", server.origin);
    let asked = proof("POST", &url, "ticket", Some(&token));
    let sent = format!("Authorization: {authorization}\r\nDPoP: {asked}\r\n");
    let line = format!("POST {path}");
    let answer = http_with(&server, &line, &sent, Some(&json!({}))).await;
    assert_eq!(answer.status, 200, "{}", answer.head);
    let ticket = answer.body["ticket"].as_str().unwrap();
    // Without the key it is not let past the strangers' limit, to be told more.
    assert_eq!(upgraded(&server, ticket, None).await, "503");
    let url = format!("{}/ws", server.origin);
    let socket = proof("GET", &url, "socket", Some(ticket));
    assert_eq!(upgraded(&server, ticket, Some(&socket)).await, "101");
    drop(held);
    server.stop().await;
}

#[tokio::test]
async fn a_killed_talia_leaves_no_second_tunnel_behind() {
    let bench = Bench::new().await;
    bench.set_up().await;
    let (server, _) = bench.start().await;
    connected(&server).await;
    let left = bench.pids().remove(0);
    server.kill().await;
    assert!(runs(&left, true), "it has nobody to end it");
    // The next start opens it again by itself, as after a restart of the
    // machine.
    let (server, _) = bench.start().await;
    connected(&server).await;
    let pids = bench.pids();
    assert_eq!(pids.len(), 2);
    assert!(!runs(&left, false) && runs(&pids[1], true));
    // An orderly end takes it along.
    server.stop().await;
    assert!(!runs(&pids[1], false));

    // Letting it go ends one that was left behind, too.
    let (server, _) = bench.start().await;
    connected(&server).await;
    server.kill().await;
    let left = bench.pids().remove(2);
    assert!(runs(&left, true));
    let (well, said) = bench.tunnel(&["remove"]).await;
    assert!(well, "{said}");
    assert!(!runs(&left, false));
}

/// As claude.ai would: from the refusal of `/mcp` to a token for it, with a
/// person in between who has a pairing code and no session.
#[tokio::test]
async fn an_agent_outside_gets_in_with_a_code_and_not_without() {
    let (verifier, challenge) = (VERIFIER, CHALLENGE);
    let back = "https://assistant.example/callback";
    let bench = Bench::new().await;
    bench.set_up().await;
    let (mut server, tunnel) = bench.start().await;
    let link = public_link(&mut server).await;
    let (_, code) = link.split_once("#token=").unwrap();
    connected(&server).await;
    let header = |answer: &Answer, wanted: &str| {
        let value = answer.head.lines().find_map(|line| {
            let (name, value) = line.split_once(": ")?;
            name.eq_ignore_ascii_case(wanted).then(|| value.to_owned())
        });
        value.unwrap_or_else(|| panic!("no {wanted}: {}", answer.head))
    };
    let json = [("Content-Type", "application/json")];
    let parse = |answer: &Answer| talia_json::parse(&answer.body).unwrap();

    // Each step is found by the one before it.
    let hello = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":
        "2025-06-18","capabilities":{},"clientInfo":{"name":"assistant","version":"1"}}}"#;
    let refused = tunnel.ask("POST /mcp", &json, hello).await;
    assert_eq!(refused.status, 401);
    let metadata = "/.well-known/oauth-protected-resource/mcp";
    let named = format!(r#"resource_metadata="https://{HOST}{metadata}""#);
    assert!(header(&refused, "www-authenticate").contains(&named));
    let resource = parse(&tunnel.ask(&format!("GET {metadata}"), &[], "").await);
    assert_eq!(resource["resource"], format!("https://{HOST}/mcp"));
    let issuer = &resource["authorization_servers"][0];
    assert_eq!(*issuer, format!("https://{HOST}"));
    let endpoints = "GET /.well-known/oauth-authorization-server";
    let endpoints = parse(&tunnel.ask(endpoints, &[], "").await);
    let at = |name: &str| {
        let address = endpoints[name].as_str().unwrap();
        address
            .strip_prefix(&format!("https://{HOST}"))
            .unwrap()
            .to_owned()
    };

    let client = format!(r#"{{"client_name":"Assistant","redirect_uris":["{back}"]}}"#);
    let registered = format!("POST {}", at("registration_endpoint"));
    let registered = tunnel.ask(&registered, &json, &client).await;
    assert_eq!(registered.status, 201, "{}", registered.body);
    let client = parse(&registered)["client_id"].as_str().unwrap().to_owned();
    let query = |back: &str| {
        format!(
            "response_type=code&client_id={client}&redirect_uri={back}&code_challenge={challenge}\
             &code_challenge_method=S256&state=s&resource=https://{HOST}/mcp"
        )
    };
    let authorize = format!("GET {}", at("authorization_endpoint"));
    let page = tunnel
        .ask(&format!("{authorize}?{}", query(back)), &[], "")
        .await;
    assert_eq!(page.status, 302);
    assert!(header(&page, "location").starts_with("/connect-agent?"));
    // It sends nobody to an address the client did not register.
    let astray = query("https://evil.example/callback");
    let astray = tunnel.ask(&format!("{authorize}?{astray}"), &[], "").await;
    assert_eq!(astray.status, 400);
    assert!(!astray.head.to_ascii_lowercase().contains("location:"));

    let request = serde_json::json!({
        "response_type": "code", "client_id": client, "redirect_uri": back,
        "code_challenge": challenge, "code_challenge_method": "S256", "state": "s",
        "resource": format!("https://{HOST}/mcp"),
    });
    // The page hears who asks, and without a session no token to approve with.
    let approval = "POST /oauth/mcp/approval";
    let approval = tunnel.ask(approval, &json, &request.to_string()).await;
    let approval = parse(&approval);
    assert_eq!(approval["clientName"], "Assistant");
    assert_eq!(approval["redirectHost"], "assistant.example");
    assert!(approval.get("csrfToken").is_none() && approval.get("oneClickAccess").is_none());

    let decide = async |decision: Value| {
        let body = serde_json::json!({ "authorization": request, "decision": decision });
        let line = "POST /oauth/mcp/decision";
        tunnel.ask(line, &json, &body.to_string()).await
    };
    let by_code = |code: &str| serde_json::json!({ "_tag": "pairing-code", "access": "read-only", "code": code });
    let by_session = serde_json::json!({
        "_tag": "browser-session", "access": "read-only", "csrfToken": "guessed",
    });
    for wrong in [by_code("AAAAAAAAAAAA"), by_session] {
        let refused = decide(wrong).await;
        assert!(refused.status >= 400, "{}", refused.body);
        assert!(!refused.body.contains("code="), "{}", refused.body);
    }
    let approved = parse(&decide(by_code(code)).await);
    let approved = approved["redirectTo"].as_str().unwrap();
    let grant = approved.strip_prefix(&format!("{back}?code=")).unwrap();
    let grant = grant.split('&').next().unwrap();

    let form = [("Content-Type", "application/x-www-form-urlencoded")];
    let body = format!(
        "grant_type=authorization_code&code={grant}&redirect_uri={back}&client_id={client}\
         &code_verifier={verifier}&resource=https://{HOST}/mcp"
    );
    let token = tunnel.ask("POST /oauth/mcp/token", &form, &body).await;
    assert_eq!(token.status, 200, "{}", token.body);
    let token = parse(&token)["access_token"].as_str().unwrap().to_owned();
    let bearer = format!("Bearer {token}");
    let accept = ("Accept", "application/json, text/event-stream");
    let signed = [json[0], ("Authorization", bearer.as_str()), accept];
    let greeted = tunnel.ask("POST /mcp", &signed, hello).await;
    assert_eq!(greeted.status, 200, "{}", greeted.body);
    assert!(greeted.body.contains("serverInfo"), "{}", greeted.body);
    // It opens `/mcp` and nothing else.
    let protocol = ("X-T3-Orchestration-Protocol", "2");
    let shell = [signed[1], protocol];
    let shell = tunnel.ask("GET /api/orchestration/shell", &shell, "").await;
    assert!(shell.status == 401 || shell.status == 403, "{}", shell.head);
    // And the code was good once.
    assert!(decide(by_code(code)).await.status >= 400);
    server.stop().await;
}

/// Of RFC 7636.
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
const BACK: &str = "https://client.example/callback";
const JSON: (&str, &str) = ("Content-Type", "application/json");

/// Somebody who registered themselves, and what they ask for.
struct Client {
    request: Value,
}

impl Client {
    async fn register(tunnel: &Tunnel, software: Option<&str>) -> Self {
        let mut client = json!({ "client_name": "Assistant", "redirect_uris": [BACK] });
        if let Some(software) = software {
            client["software_id"] = json!(software);
        }
        let line = "POST /oauth/mcp/register";
        let registered = tunnel.ask(line, &[JSON], &client.to_string()).await;
        assert_eq!(registered.status, 201, "{}", registered.body);
        let registered: Value = serde_json::from_str(&registered.body).unwrap();
        let request = json!({
            "response_type": "code", "client_id": registered["client_id"], "redirect_uri": BACK,
            "code_challenge": CHALLENGE, "code_challenge_method": "S256", "state": "s",
        });
        Self { request }
    }

    /// What a browser opens that follows the client's link.
    fn address(&self) -> String {
        let fields = self.request.as_object().unwrap().iter();
        let fields: Vec<_> = fields
            .map(|(name, value)| format!("{name}={}", value.as_str().unwrap()))
            .collect();
        format!("/oauth/mcp/authorize?{}", fields.join("&"))
    }

    fn decision(&self, decision: &Value) -> String {
        json!({ "authorization": self.request, "decision": decision }).to_string()
    }
}

fn has_location(answer: &Answer) -> bool {
    answer.head.to_ascii_lowercase().contains("\r\nlocation:")
}

/// Anybody can register, so an address of this server must not lead on to
/// theirs before a person has approved or refused.
#[tokio::test]
async fn a_strangers_sign_in_link_sends_nobody_on_from_the_internet() {
    let bench = Bench::new().await;
    bench.set_up().await;
    let (server, tunnel) = bench.start().await;
    let good = Client::register(&tunnel, None).await;
    for (field, wrong) in [
        ("response_type", "x"),
        ("code_challenge_method", "plain"),
        ("resource", "https://elsewhere.example/mcp"),
    ] {
        let mut client = Client {
            request: good.request.clone(),
        };
        client.request[field] = json!(wrong);
        let line = format!("GET {}", client.address());
        let page = tunnel.ask(&line, &[], "").await;
        assert_eq!(page.status, 400, "{field}: {}", page.head);
        assert!(!has_location(&page), "{field}: {}", page.head);
        let approval = client.request.to_string();
        let deny = client.decision(&json!({ "_tag": "deny" }));
        for (route, body) in [("approval", approval), ("decision", deny)] {
            let line = format!("POST /oauth/mcp/{route}");
            let answer = tunnel.ask(&line, &[JSON], &body).await;
            assert_eq!(answer.status, 400, "{field}, {route}: {}", answer.body);
            assert!(!answer.body.contains("client.example"), "{}", answer.body);
        }
        // On this machine it is as upstream has it: the client is told.
        let line = format!("GET {}", client.address());
        let here = locally(&tunnel, &line, &[], "").await;
        assert_eq!(here.status, 302, "{field}: {}", here.head);
        let to = format!("\r\nlocation: {BACK}?error=");
        assert!(
            here.head.to_ascii_lowercase().contains(&to),
            "{}",
            here.head
        );
    }
    server.stop().await;
}

/// A request that did not come through the tunnel.
async fn locally(tunnel: &Tunnel, line: &str, headers: &[(&str, &str)], body: &str) -> Answer {
    let mut request = format!(
        "{line} HTTP/1.1\r\nConnection: close\r\nHost: {}\r\n",
        tunnel.to
    );
    for (name, value) in headers {
        request += &format!("{name}: {value}\r\n");
    }
    request += &format!("Content-Length: {}\r\n\r\n{body}", body.len());
    exchange(&tunnel.to, &request).await
}

/// Another environment links with a code and no page. A page that said so little
/// must not be what gives a stranger such a link.
#[tokio::test]
async fn a_link_from_the_internet_takes_a_code_and_no_page() {
    let bench = Bench::new().await;
    bench.set_up().await;
    let (mut server, tunnel) = bench.start().await;
    let public_link = public_link(&mut server).await;
    let (_, code) = public_link.split_once("#token=").unwrap();
    let origin = format!("https://{HOST}");
    let credential = json!({ "credential": code }).to_string();
    let from = [JSON, ("Origin", origin.as_str())];
    let paired = tunnel
        .ask("POST /api/auth/browser-session", &from, &credential)
        .await;
    let cookie = paired.head.lines().find_map(|line| {
        let (name, value) = line.split_once(": ")?;
        name.eq_ignore_ascii_case("set-cookie").then_some(value)
    });
    let cookie = cookie.expect("a cookie").split(';').next().unwrap();
    let owner = [JSON, ("Origin", origin.as_str()), ("Cookie", cookie)];

    let parse = |answer: &Answer| serde_json::from_str::<Value>(&answer.body).unwrap();
    let approval = "POST /oauth/mcp/approval";
    // What the owner may do for an agent, they may not do for a link.
    let agent = Client::register(&tunnel, None).await;
    let asked = tunnel
        .ask(approval, &owner, &agent.request.to_string())
        .await;
    assert!(parse(&asked)["csrfToken"].is_string(), "{}", asked.body);
    let link = Client::register(&tunnel, Some("t3code-peer-link")).await;
    let page = tunnel
        .ask(&format!("GET {}", link.address()), &[], "")
        .await;
    assert_eq!((page.status, has_location(&page)), (400, false));
    let asked = tunnel
        .ask(approval, &owner, &link.request.to_string())
        .await;
    assert_eq!(asked.status, 400, "{}", asked.body);
    // On this machine the page gives its token, which counts for the same
    // session and request, and still approves nothing out there.
    let here = [JSON, ("Cookie", cookie)];
    let asked = locally(&tunnel, approval, &here, &link.request.to_string()).await;
    let csrf = parse(&asked)["csrfToken"].clone();
    assert!(csrf.is_string(), "{}", asked.body);
    let one_click = json!({ "_tag": "browser-session", "access": "read-only", "csrfToken": csrf });
    let decision = "POST /oauth/mcp/decision";
    let decided = tunnel
        .ask(decision, &owner, &link.decision(&one_click))
        .await;
    assert_eq!(decided.status, 400, "{}", decided.body);
    assert!(
        decided.body.contains("another environment"),
        "{}",
        decided.body
    );
    let decided = locally(&tunnel, decision, &here, &link.decision(&one_click)).await;
    assert!(decided.body.contains("?code="), "{}", decided.body);

    // As an environment really links: with a code of the owner's.
    let line = "POST /api/auth/pairing-token";
    let made = tunnel.ask(line, &owner, r#"{"label":"Laptop"}"#).await;
    assert_eq!(made.status, 200, "{}", made.body);
    let made = parse(&made);
    let by_code =
        json!({ "_tag": "pairing-code", "access": "read-only", "code": made["credential"] });
    let decided = tunnel
        .ask(decision, &[JSON], &link.decision(&by_code))
        .await;
    assert_eq!(decided.status, 200, "{}", decided.body);
    let decided = parse(&decided);
    let decided = decided["redirectTo"].as_str().unwrap();
    let grant = decided.split_once("?code=").unwrap().1;
    let grant = grant.split('&').next().unwrap();
    let client = link.request["client_id"].as_str().unwrap();
    let form = [("Content-Type", "application/x-www-form-urlencoded")];
    let body = format!(
        "grant_type=authorization_code&code={grant}&redirect_uri={BACK}&client_id={client}\
         &code_verifier={VERIFIER}"
    );
    let token = tunnel.ask("POST /oauth/mcp/token", &form, &body).await;
    assert_eq!(token.status, 200, "{}", token.body);
    let bearer = format!("Bearer {}", parse(&token)["access_token"].as_str().unwrap());
    // A link's token is known at the routes of links, an agent's is not.
    let thread = "GET /api/links/thread/history?threadId=thread:none";
    let known = tunnel.ask(thread, &[("Authorization", &bearer)], "").await;
    let unknown = tunnel.ask(thread, &[], "").await;
    assert_eq!(unknown.status, 401, "{}", unknown.head);
    assert!(known.status != 401 && known.status != 403, "{}", known.head);
    server.stop().await;
}
