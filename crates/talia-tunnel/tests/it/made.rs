//! `talia tunnel setup --domain` and `remove` against a stand-in for
//! Cloudflare's API, which keeps tunnels and DNS records as the real one does
//! and writes down every call.

use std::collections::BTreeMap;
use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use serde_json::{Value, json};
use talia_kernel::Env;
use talia_prims::{Clock, ManualClock, SeededRandom, Uuids};
use talia_tunnel::Files;
use talia_tunnel::command::{ApiToken, Around, Command, run};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

const API_TOKEN: &str = "the-api-token-of-nobody";
const TUNNEL: &str = "7a11a000-0000-4000-8000-000000000001";

#[derive(Default)]
struct Account {
    tunnels: BTreeMap<String, Value>,
    records: BTreeMap<String, Value>,
    calls: Vec<String>,
    /// The call that is refused, as `METHOD path`.
    refuses: Option<String>,
    /// The call that is done but whose answer is an error.
    loses: Option<String>,
}

impl Account {
    fn answer(&mut self, method: &str, path: &str, body: &Value) -> (u16, Value) {
        let call = format!("{method} {path}");
        self.calls.push(call.clone());
        let refused = |status: u16, message: &str| (status, json!({ "message": message }));
        if self.refuses.as_ref() == Some(&call) {
            return refused(403, "Authentication error");
        }
        let answer = match (method, path) {
            ("GET", "/zones?name=example.org&per_page=50") => json!([
                {"id": "zone", "name": "example.org", "status": "active", "account": {"id": "account"}},
            ]),
            ("GET", _) if path.starts_with("/zones?") => json!([]),
            ("GET", _) if path.starts_with("/zones/zone/dns_records?name.exact=") => {
                let name = path.split(['=', '&']).nth(1).unwrap();
                self.records
                    .values()
                    .filter(|record| record["name"] == name)
                    .cloned()
                    .collect()
            }
            ("POST", "/zones/zone/dns_records") => {
                let mut record = body.clone();
                record["id"] = "record-new".into();
                self.records.insert("record-new".to_owned(), record.clone());
                record
            }
            ("POST", "/accounts/account/cfd_tunnel") => {
                let tunnel = json!({"id": TUNNEL, "name": body["name"], "connections": [], "deleted_at": null});
                self.tunnels.insert(TUNNEL.to_owned(), tunnel.clone());
                tunnel
            }
            ("GET", _) if path.ends_with("/token") => {
                let token = json!({"a": "account", "t": TUNNEL, "s": "c2VjcmV0"}).to_string();
                base64::engine::general_purpose::STANDARD
                    .encode(token)
                    .into()
            }
            ("GET" | "DELETE", _) => {
                let (kind, id) = path.rsplit_once('/').unwrap();
                let all = if kind.ends_with("cfd_tunnel") {
                    &mut self.tunnels
                } else {
                    &mut self.records
                };
                let one = if method == "GET" {
                    all.get(id).cloned()
                } else {
                    all.remove(id)
                };
                match one {
                    Some(one) => one,
                    None => return refused(404, "not found"),
                }
            }
            _ => panic!("{call}"),
        };
        if self.loses.as_ref() == Some(&call) {
            return refused(502, "Bad gateway");
        }
        (200, answer)
    }
}

async fn serve(mut stream: TcpStream, account: &Mutex<Account>) {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.unwrap());
    }
    let head = String::from_utf8(head).unwrap();
    let header = |wanted: &str| {
        let mut headers = head.lines().filter_map(|line| line.split_once(": "));
        let (_, value) = headers.find(|(name, _)| name.eq_ignore_ascii_case(wanted))?;
        Some(value.to_owned())
    };
    assert_eq!(
        header("authorization").unwrap(),
        format!("Bearer {API_TOKEN}")
    );
    let length = header("content-length").map_or(0, |length| length.parse().unwrap());
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await.unwrap();
    let body = serde_json::from_slice(&body).unwrap_or_default();
    let mut line = head.split(' ');
    let (method, path) = (line.next().unwrap(), line.next().unwrap());
    let (status, answer) = account.lock().unwrap().answer(method, path, &body);
    let envelope = match status {
        200 => json!({"success": true, "errors": [], "messages": [], "result": answer}),
        _ => {
            json!({"success": false, "errors": [{"code": 10000, "message": answer["message"]}], "messages": [], "result": null})
        }
    };
    let envelope = envelope.to_string();
    let answer = format!(
        "HTTP/1.1 {status} X\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{envelope}",
        envelope.len()
    );
    let _ = stream.write_all(answer.as_bytes()).await;
}

struct Bench {
    folder: TempDir,
    account: Arc<Mutex<Account>>,
    around: Around,
}

impl Bench {
    async fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let key = folder.path().join("key");
        std::fs::write(&key, format!("{API_TOKEN}\n")).unwrap();
        std::fs::set_permissions(&key, Permissions::from_mode(0o600)).unwrap();
        let socket = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = socket.local_addr().unwrap();
        let account: Arc<Mutex<Account>> = Arc::default();
        let served = Arc::clone(&account);
        tokio::spawn(async move {
            while let Ok((stream, _)) = socket.accept().await {
                serve(stream, &served).await;
            }
        });
        let clock: Arc<dyn Clock> = Arc::new(ManualClock::at(0));
        let random = Arc::new(SeededRandom::from_number(1));
        let around = Around {
            state_dir: folder.path().join("userdata"),
            env: Env {
                uuids: Arc::new(Uuids::new(random.clone(), Arc::clone(&clock))),
                clock,
            },
            random,
            cloudflare: format!("http://{address}"),
            progress: |_| {},
        };
        Self {
            folder,
            account,
            around,
        }
    }

    fn key(&self) -> ApiToken {
        ApiToken::File(self.folder.path().join("key"))
    }

    async fn make(&self) -> Result<String, String> {
        self.make_in("example.org").await
    }

    async fn make_in(&self, domain: &str) -> Result<String, String> {
        let make = Command::Make {
            domain: domain.parse().unwrap(),
            name: "talia".to_owned(),
            api_token: self.key(),
        };
        run(make, &self.around)
            .await
            .map_err(|error| error.to_string())
    }

    async fn remove(&self, with_token: bool) -> Result<String, String> {
        let api_token = with_token.then(|| self.key());
        let removed = run(Command::Remove { api_token }, &self.around).await;
        removed.map_err(|error| error.to_string())
    }

    fn with(&self, change: impl FnOnce(&mut Account)) {
        change(&mut self.account.lock().unwrap());
    }

    /// Tunnels and DNS records that are there.
    fn there(&self) -> (usize, usize) {
        let account = self.account.lock().unwrap();
        (account.tunnels.len(), account.records.len())
    }

    /// What `setup` left on this machine.
    fn files(&self) -> Vec<PathBuf> {
        let state = &self.around.state_dir;
        let files = [
            "tunnel/made.json",
            "tunnel/setting.json",
            "secrets/tunnel-run-token.bin",
        ];
        files
            .map(|file| state.join(file))
            .into_iter()
            .filter(|file| file.exists())
            .collect()
    }
}

#[tokio::test]
async fn a_tunnel_is_made_with_its_name_and_taken_away_again() {
    let bench = Bench::new().await;
    let other =
        json!({"id": "other", "type": "A", "name": "www.example.org", "content": "192.0.2.1"});
    bench.with(|account| drop(account.records.insert("other".to_owned(), other.clone())));

    let said = bench.make().await.unwrap();
    assert!(
        said.contains("https://talia.example.org opens when talia starts"),
        "{said}"
    );
    assert!(said.contains(TUNNEL), "{said}");
    assert!(!said.contains("Others on this machine"), "{said}");
    let record = bench.account.lock().unwrap().records["record-new"].clone();
    assert_eq!(record["type"], "CNAME");
    assert_eq!(record["name"], "talia.example.org");
    assert_eq!(record["content"], format!("{TUNNEL}.cfargotunnel.com"));
    assert_eq!(record["proxied"], true);

    // Only the run token stays, for the owner of the files alone.
    let files = bench.files();
    assert_eq!(files.len(), 3);
    for file in &files {
        assert!(!std::fs::read_to_string(file).unwrap().contains(API_TOKEN));
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
    }
    let (_, setting) = Files::of(&bench.around.state_dir)
        .setting()
        .unwrap()
        .unwrap();
    assert_eq!(setting.host.as_str(), "talia.example.org");

    // Who else could use the API token's file is told, and only then.
    let key = bench.folder.path().join("key");
    std::fs::set_permissions(&key, Permissions::from_mode(0o640)).unwrap();
    let again = bench.make().await.unwrap_err();
    assert!(again.contains("set up already"), "{again}");
    let said = bench.remove(true).await.unwrap();
    assert!(said.contains("key (mode 640)"), "{said}");
    assert!(said.contains("The tunnel is deleted."), "{said}");
    assert_eq!(bench.files(), Vec::<PathBuf>::new());
    let account = bench.account.lock().unwrap();
    assert!(account.tunnels.is_empty());
    assert_eq!(account.records.values().collect::<Vec<_>>(), [&other]);
}

#[tokio::test]
async fn a_name_that_has_a_record_is_never_touched() {
    let bench = Bench::new().await;
    let taken =
        json!({"id": "taken", "type": "A", "name": "talia.example.org", "content": "192.0.2.1"});
    bench.with(|account| drop(account.records.insert("taken".to_owned(), taken)));
    let refused = bench.make().await.unwrap_err();
    assert!(
        refused.contains("already has a DNS record (A 192.0.2.1)"),
        "{refused}"
    );
    let account = bench.account.lock().unwrap();
    assert!(
        account.calls.iter().all(|call| call.starts_with("GET ")),
        "{:?}",
        account.calls
    );
}

#[tokio::test]
async fn a_domain_of_somebody_else_is_refused() {
    let bench = Bench::new().await;
    let refused = bench.make_in("example.com").await.unwrap_err();
    assert!(
        refused.contains("example.com is not an active domain"),
        "{refused}"
    );
    assert_eq!(bench.files(), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn a_setup_that_breaks_off_leaves_nothing() {
    let token = format!("GET /accounts/account/cfd_tunnel/{TUNNEL}/token");
    let record = "POST /zones/zone/dns_records".to_owned();
    for (refuses, loses) in [
        (Some(token), None),
        (Some(record.clone()), None),
        // The record is there, though the answer says otherwise.
        (None, Some(record)),
    ] {
        let bench = Bench::new().await;
        bench.with(|account| {
            account.refuses = refuses;
            account.loses = loses;
        });
        bench.make().await.unwrap_err();
        assert_eq!(bench.there(), (0, 0));
        assert_eq!(bench.files(), Vec::<PathBuf>::new());
    }
}

#[tokio::test]
async fn a_tunnel_that_may_be_there_is_named() {
    let create = "POST /accounts/account/cfd_tunnel".to_owned();
    let bench = Bench::new().await;
    bench.with(|account| account.loses = Some(create.clone()));
    let lost = bench.make().await.unwrap_err();
    assert_eq!(bench.there(), (1, 0));
    assert!(
        lost.contains("may have made the tunnel talia.example.org"),
        "{lost}"
    );
    // What was refused is not there.
    let bench = Bench::new().await;
    bench.with(|account| account.refuses = Some(create));
    let refused = bench.make().await.unwrap_err();
    assert!(!refused.contains("may have made"), "{refused}");
}

#[tokio::test]
async fn what_could_not_be_undone_is_known_and_goes_later() {
    let bench = Bench::new().await;
    // The tunnel that was made in vain is deleted, but nobody hears of it.
    bench.with(|account| {
        account.refuses = Some("POST /zones/zone/dns_records".to_owned());
        account.loses = Some(format!("DELETE /accounts/account/cfd_tunnel/{TUNNEL}"));
    });
    let half = bench.make().await.unwrap_err();
    assert!(half.contains("is still there"), "{half}");
    assert!(bench.files().iter().any(|file| file.ends_with("made.json")));
    bench.with(|account| account.loses = None);
    let said = bench.remove(true).await.unwrap();
    assert!(said.contains("The tunnel was gone already."), "{said}");
    assert_eq!(bench.files(), Vec::<PathBuf>::new());
}

#[tokio::test]
async fn without_the_api_token_the_tunnel_is_closed_and_stays_at_cloudflare() {
    let bench = Bench::new().await;
    bench.make().await.unwrap();
    let said = bench.remove(false).await.unwrap();
    assert!(said.contains("still at Cloudflare"), "{said}");
    assert_eq!(bench.there(), (1, 1));
    assert!(
        Files::of(&bench.around.state_dir)
            .chosen()
            .unwrap()
            .is_none()
    );

    // Somebody led the name elsewhere since: that record is theirs.
    bench.with(|account| {
        let record = account.records.get_mut("record-new").unwrap();
        record["content"] = "elsewhere.example.org".into();
    });
    let said = bench.remove(true).await.unwrap();
    assert!(said.contains("so it stays"), "{said}");
    assert_eq!(bench.there(), (0, 1));
    let nothing = bench.remove(true).await.unwrap_err();
    assert!(nothing.contains("made no tunnel"), "{nothing}");
}
