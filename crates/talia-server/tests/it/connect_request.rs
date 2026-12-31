//! `talia connect --for` with the real binary: nobody signs in on this machine,
//! and the server links it once somebody said yes elsewhere. The account service
//! is a stand-in on 127.0.0.1, and `cloudflared` is that of `tunnel.rs`.
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::Request;
use axum::http::StatusCode;
use axum::routing::any;
use axum::{Json, Router};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use crate::server::{PATIENCE, mode};
use crate::tunnel::{Bench, HOST, token};

const PERSON: &str = "theo@example.com";
pub const KEY: &str = "-----BEGIN PUBLIC KEY-----\n\
    MCowBQYDK2VwAyEAiojj3XQJ8ZX9UtstPLpdcspnCb8dlBIb83SIAbQPb1w=\n-----END PUBLIC KEY-----\n";

/// The account service, as far as a request goes.
#[derive(Clone)]
pub struct Service {
    pub address: String,
    /// How the request stands, and what was asked.
    pub status: Arc<Mutex<&'static str>>,
    /// What it says to whoever asks whether it is there.
    pub health: Arc<Mutex<StatusCode>>,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Service {
    pub async fn open(environment_id: &Path) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let service = Self {
            address: format!("http://{}", listener.local_addr().unwrap()),
            status: Arc::new(Mutex::new("pending")),
            health: Arc::default(),
            asked: Arc::default(),
        };
        let (at, id) = (service.clone(), environment_id.to_owned());
        let answer = move |request: Request| {
            let path = request.uri().path();
            let status = match path {
                "/health" => *at.health.lock().unwrap(),
                _ => StatusCode::OK,
            };
            let answer = at.answer(path, &id);
            async move { (status, Json(answer)) }
        };
        let app = Router::new().fallback(any(answer));
        tokio::spawn(async move { axum::serve(listener, app).await });
        service
    }

    fn answer(&self, path: &str, environment_id: &Path) -> Value {
        let last = path.rsplit('/').next().unwrap();
        self.asked.lock().unwrap().push(last.to_owned());
        let mut status = self.status.lock().unwrap();
        let tunnel = json!({
            "endpoint": {
                "httpBaseUrl": format!("https://{HOST}"),
                "wsBaseUrl": format!("wss://{HOST}"),
                "providerKind": "cloudflare_tunnel",
            },
            "endpointRuntime": {
                "providerKind": "cloudflare_tunnel", "connectorToken": token(),
                "tunnelId": "tunnel-1", "tunnelName": "the-tunnel",
            },
        });
        match last {
            "link" => {
                assert_eq!(*status, "approved");
                *status = "linked";
                let mut link = tunnel;
                link["ok"] = true.into();
                link["cloudUserId"] = "user_who_said_yes".into();
                let id = std::fs::read_to_string(environment_id).unwrap();
                link["environmentId"] = id.trim().into();
                link["relayIssuer"] = self.address.as_str().into();
                link["environmentCredential"] = "the-credential".into();
                link["cloudMintPublicKey"] = KEY.into();
                return link;
            }
            // After a restart talia has another port, and the tunnel follows.
            "tunnel" => return tunnel,
            "live-activity-preference" => return json!({ "ok": true }),
            "cancel" => *status = "cancelled",
            "host-requests" => *status = "pending",
            "poll" => {}
            _ => return json!({ "status": "ready" }),
        }
        json!({
            "requestId": "hr_aaaaaaaaaaaaaaaa",
            "status": *status,
            "expiresAt": "2099-01-01T00:00:00.000Z",
            "challenge": (*status == "approved").then_some("the-challenge"),
        })
    }

    /// Has the commands go to this one.
    pub fn variables(&self) -> [(&'static str, String); 4] {
        let host = self.address.strip_prefix("http://").unwrap();
        let key = format!("pk_test_{}", STANDARD.encode(format!("{host}$")));
        [
            ("TALIA_CONNECT_URL", self.address.clone()),
            ("TALIA_CONNECT_PAGE_URL", "https://page.example".to_owned()),
            ("TALIA_CONNECT_CLERK_KEY", key),
            ("TALIA_CONNECT_CLI_CLIENT_ID", "the-client".to_owned()),
        ]
    }

    pub async fn hears(&self, what: &str) {
        let heard = async {
            while !self.asked.lock().unwrap().iter().any(|asked| asked == what) {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        let heard = tokio::time::timeout(PATIENCE, heard).await;
        assert!(heard.is_ok(), "{what}");
    }
}

#[tokio::test]
async fn a_machine_that_asked_is_linked_after_the_yes_also_when_talia_was_killed() {
    let bench = Bench::new().await;
    let state = bench.home.state_dir();
    let service = Service::open(&state.join("environment-id")).await;
    let variables = service.variables();
    let variables = variables
        .each_ref()
        .map(|(name, value)| (*name, value.as_str()));
    let mut all_said = Vec::new();
    let mut ask = async |arguments: &[&str]| {
        let (well, said) = bench.talia(arguments, &variables).await;
        assert!(well, "{arguments:?}: {said}");
        all_said.push(said.clone());
        said
    };
    // Before talia ever ran here.
    let arguments = ["connect", "--for", PERSON, "--json"];
    let (well, answer, beside) = bench.talia_apart(&arguments, &variables).await;
    assert!(well, "{answer}{beside}");
    let asked: Value = serde_json::from_str(&answer).expect("nothing but JSON");
    assert!(beside.contains(asked["code"].as_str().unwrap()), "{beside}");
    assert_eq!(
        (&asked["status"], &asked["for"]),
        (&json!("pending"), &json!("t***@example.com"))
    );
    assert_eq!(mode(&state.join("secrets/connect-request.bin")), "600");
    let said = ask(&["connect", "status"]).await;
    assert!(said.contains(asked["code"].as_str().unwrap()), "{said}");

    let (server, _) = bench.start().await;
    service.hears("poll").await;
    let first = server.log.clone();
    server.kill().await;
    *service.status.lock().unwrap() = "approved";
    let (server, _) = bench.start().await;
    let open = async {
        loop {
            let status = ["connect", "status", "--json"];
            let (_, status, _) = bench.talia_apart(&status, &variables).await;
            let status: Value = serde_json::from_str(&status).unwrap();
            if status["state"] == "open" {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let status = tokio::time::timeout(PATIENCE * 2, open).await;
    let status = status.unwrap_or_else(|_| panic!("it is not open:\n{}", server.log.text()));
    assert_eq!(status["address"], format!("https://{HOST}"));
    // The server that runs was asked, and nothing is at that name.
    let looked = &status["reachability"];
    assert_eq!(looked["status"], "unreachable", "{looked}");
    assert!(looked["reason"].is_string(), "{looked}");
    assert_eq!(
        (&status["signedIn"], &status["byRequest"]),
        (&json!(false), &json!(true))
    );
    let said = ask(&["connect", "request", "status"]).await;
    assert!(said.contains("Linked."), "{said}");
    let said = ask(&["connect", "--for", "ann@example.org"]).await;
    assert!(said.contains("already linked"), "{said}");

    let said = ask(&["connect", "unlink"]).await;
    assert!(said.contains("can no longer be reached"), "{said}");
    assert!(!state.join("secrets/connect-link.bin").exists());
    assert!(!state.join("secrets/connect-request.bin").exists());
    // Asked once more, and thought better of.
    let said = ask(&["connect", "--for", PERSON]).await;
    assert!(said.contains("talia runs here and links it."), "{said}");
    let said = ask(&["connect", "request", "cancel"]).await;
    assert_eq!(said, "Request cancelled. It cannot be approved now.\n");

    all_said.extend([first.text(), server.log.text(), answer, beside]);
    let token = token();
    for text in all_said {
        for secret in ["theo", "the-credential", "the-challenge", &token] {
            assert!(!text.contains(secret), "{secret}: {text}");
        }
    }
    server.stop().await;
}

/// On a machine where talia never ran, one command is enough: the server that it
/// starts links the machine after the yes.
#[tokio::test]
#[cfg(target_os = "linux")]
async fn asking_starts_talia_in_the_background() {
    let bench = Bench::new().await;
    let state = bench.home.state_dir();
    let user = bench.home.path().join("home");
    let _started = crate::service::stand_in(&bench.managers(), &user);
    let service = Service::open(&state.join("environment-id")).await;
    let of_service = service.variables();
    let mut variables: Vec<_> = of_service
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    // The usual port may be that of a talia which is in use.
    let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let first = free.local_addr().unwrap().port().to_string();
    drop(free);
    variables.push(("TALIA_TEST_FIRST_PORT", &first));
    let (well, said) = bench.talia(&["connect", "--for", PERSON], &variables).await;
    assert!(well, "{said}");
    for part in [
        "Asked to add this machine to the Talia Connect account for t***@example.com.\n",
        "even after a restart. This command can exit now.\nService installed · ",
        "~/.local/share/talia-app/talia connect request status --base-dir ",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    service.hears("poll").await;
    let record = std::fs::read(state.join("server-runtime.json")).unwrap();
    let record: Value = serde_json::from_slice(&record).unwrap();
    let port = record["port"].as_u64().unwrap();
    assert!(port >= first.parse().unwrap(), "{port}, from {first} on");
    bench.lead_to(&format!("127.0.0.1:{port}"));
    let pid = || std::fs::read_to_string(bench.managers().join("pid")).unwrap();
    let server = pid();
    *service.status.lock().unwrap() = "approved";
    let open = async {
        loop {
            let status = ["connect", "status", "--json"];
            let (_, status, _) = bench.talia_apart(&status, &variables).await;
            let status: Value = serde_json::from_str(&status).unwrap();
            if status["state"] == "open" {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let open = tokio::time::timeout(PATIENCE * 2, open).await;
    let log = std::fs::read_to_string(state.join("logs/talia.log")).unwrap_or_default();
    assert!(open.is_ok(), "{log}");
    assert_eq!(pid(), server, "nothing is restarted");
}

#[tokio::test]
async fn what_is_typed_wrong_is_one_line_and_the_help_has_examples() {
    let bench = Bench::new().await;
    let run = |arguments: &[&str]| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_talia"))
            .env_clear()
            .env("PATH", bench.managers())
            .env("HOME", bench.home.path().join("home"))
            .env(talia_agent_scope::SWITCH, "")
            .args(arguments)
            .output()
            .unwrap();
        let said = [output.stdout, output.stderr].concat();
        (output.status.success(), String::from_utf8(said).unwrap())
    };
    for (typed, says, command) in [
        (
            "connect --four a@b.org",
            "connect does not take --four.",
            "connect",
        ),
        (
            "connect --for me",
            "Enter a valid email address.",
            "connect",
        ),
        (
            "up --lam",
            "unknown option --lam. Did you mean `--lan`? See `",
            "up",
        ),
        ("status here", "unexpected argument here.", "status"),
        ("service instal", "service install`? See `", "service"),
        ("connect statsu", "connect status`? See `", "connect"),
        ("conect status", " connect`? See `", ""),
        (
            "conect",
            "no folder conect. To start talia in a new folder, name its path, as in ./conect. Did",
            "",
        ),
        (
            "tunnel --domian x",
            " tunnel setup --domain`? See `",
            "tunnel",
        ),
        (
            "uninstall --yse",
            "Did you mean `--yes`? See `",
            "uninstall",
        ),
        ("update now", "it installs the newest one", "update"),
        ("import here", "import does not take here.", "import"),
        ("install it", "install does not take it", "install"),
        (
            "methods --mising",
            "Did you mean `--missing`? See `",
            "methods",
        ),
        ("--nope", "unknown option --nope.", ""),
    ] {
        let arguments: Vec<&str> = typed.split(' ').collect();
        let (well, said) = run(&arguments);
        assert!(!well && said.lines().count() == 1, "{typed}: {said}");
        let help = format!("{command} --help`.\n");
        assert!(
            said.contains(says) && said.ends_with(help.trim_start()),
            "{typed}: {said}"
        );
        if !command.is_empty() {
            let (well, help) = run(&[command, "--help"]);
            assert!(
                well && help.starts_with(&format!("Usage: talia {command}")),
                "{help}"
            );
            assert!(
                help.contains(&format!("\nExamples:\n  talia {command}")),
                "{help}"
            );
        }
    }
}
