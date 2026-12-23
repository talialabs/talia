//! Pull request sharing between two real servers, with a stand-in for GitHub in front of each:
//! a comment on a pull request of one goes to the code host through the other, and stays at home
//! once sharing is off.
//!
//! Each server reaches GitHub through a proxy of its own (`https_proxy`), which answers for
//! `api.github.com` under a root the test made, with the answers that upstream's server was
//! recorded to be given.

use std::cell::RefCell;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, date_time_ymd,
};
use rune::{Env, Runtime};
use rustls::pki_types::PrivateKeyDer;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::app::settings::Page;
use talia_native::{SIZE, host_with};
use talia_native_client::client::Call;
use talia_native_client::{Refusal, Store};
use talia_native_testing::{Home, Server, ask, call};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

use crate::server::{now, until};
use crate::{FRAME, enter, settle};

const TOKEN: &str = "ghp_invented0123456789";
const RECORDED: &str =
    include_str!("../../../../../crates/talia-pull-requests/tests/upstream/expected/act.json");

/// What one server asked its code host.
#[derive(Clone, Default)]
struct Host(Arc<Mutex<Vec<Value>>>);

impl Host {
    /// The bodies of the comments it was told to add.
    fn comments(&self) -> Vec<String> {
        let asked = self.0.lock().expect("the notes");
        let added = asked.iter().filter(|one| {
            let query = one["query"].as_str().unwrap_or_default();
            query.starts_with("mutation AddComment")
        });
        added
            .map(|one| {
                one["variables"]["body"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned()
            })
            .collect()
    }
}

/// The reply upstream's server was given to the query of this name, when it commented.
fn recorded(query: &str) -> Value {
    let cases: Vec<Value> = serde_json::from_str(RECORDED).expect("the recorded answers");
    let comment = cases.iter().find(|case| case["method"] == "comment");
    let exchanges = comment.and_then(|case| case["exchanges"].as_array());
    let found = exchanges.into_iter().flatten().find(|one| {
        let sent = one["request"]["body"]["query"].as_str().unwrap_or_default();
        sent.contains(query)
    });
    found.map_or(Value::Null, |one| one["reply"]["body"].clone())
}

fn answered(sent: &Value) -> Value {
    let query = sent["query"].as_str().unwrap_or_default();
    for name in ["ViewerPermissions", "PullRequestNodeId", "AddComment"] {
        if query.contains(name) {
            return recorded(name);
        }
    }
    json!({"data": null, "errors": [{"message": "the stand-in does not know this"}]})
}

/// A request's head, read to its blank line, and what came after it.
async fn head(stream: &mut (impl AsyncRead + Unpin), held: &mut Vec<u8>) -> Option<String> {
    loop {
        if let Some(end) = held.windows(4).position(|part| part == b"\r\n\r\n") {
            let rest = held.split_off(end + 4);
            let head = std::mem::replace(held, rest);
            return String::from_utf8(head).ok();
        }
        let mut bytes = [0; 4096];
        match stream.read(&mut bytes).await {
            Ok(0) | Err(_) => return None,
            Ok(length) => held.extend_from_slice(&bytes[..length]),
        }
    }
}

async fn serve(mut socket: TcpStream, tls: TlsAcceptor, host: Host) {
    let mut held = Vec::new();
    let Some(first) = head(&mut socket, &mut held).await else {
        return;
    };
    // Only the API: what else it asks the world for is refused.
    if !first.starts_with("CONNECT api.github.com:443 ") {
        let refused = b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n";
        let _ = socket.write_all(refused).await;
        return;
    }
    let open = b"HTTP/1.1 200 Connection Established\r\n\r\n";
    if socket.write_all(open).await.is_err() {
        return;
    }
    let Ok(mut stream) = tls.accept(socket).await else {
        return;
    };
    let mut held = Vec::new();
    while let Some(request) = head(&mut stream, &mut held).await {
        let length = request.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            (name.eq_ignore_ascii_case("content-length")).then(|| value.trim().parse().ok())?
        });
        let length: usize = length.unwrap_or_default();
        while held.len() < length {
            let mut bytes = [0; 4096];
            match stream.read(&mut bytes).await {
                Ok(0) | Err(_) => return,
                Ok(read) => held.extend_from_slice(&bytes[..read]),
            }
        }
        let rest = held.split_off(length);
        let body = std::mem::replace(&mut held, rest);
        let sent: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        host.0.lock().expect("the notes").push(sent.clone());
        // Whose token it is, is asked without a body.
        let reply = if request.starts_with("GET /user ") {
            json!({"id": 1, "login": "octo"})
        } else {
            answered(&sent)
        };
        let reply = reply.to_string();
        let reply = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{reply}",
            reply.len()
        );
        if stream.write_all(reply.as_bytes()).await.is_err() {
            return;
        }
    }
}

/// A proxy that is GitHub: its address, and what it is asked.
async fn stand_in(tls: TlsAcceptor) -> (String, Host) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let url = format!("http://{}", listener.local_addr().expect("its address"));
    let host = Host::default();
    let notes = host.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            tokio::spawn(serve(socket, tls.clone(), notes.clone()));
        }
    });
    (url, host)
}

/// A root, written to `file`, and a server for `api.github.com` under it.
#[expect(deprecated, reason = "ring has no post-quantum algorithms")]
fn certificate(file: &Path) -> TlsAcceptor {
    let since_1970 = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = date_time_ymd(1970, 1, 1) + since_1970.expect("a time");
    let day = Duration::from_secs(24 * 60 * 60);

    let key = KeyPair::generate().expect("a key");
    let mut params = CertificateParams::new(Vec::<String>::new()).expect("a root");
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    params
        .distinguished_name
        .push(DnType::CommonName, "test root of a code host");
    (params.not_before, params.not_after) = (now - day, now + day);
    let root = params.self_signed(&key).expect("a root");
    let body = base64::engine::general_purpose::STANDARD.encode(root.der());
    let lines: Vec<&str> = body
        .as_bytes()
        .chunks(64)
        .map(|line| std::str::from_utf8(line).expect("ASCII"))
        .collect();
    let pem = format!(
        "-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n",
        lines.join("\n")
    );
    std::fs::write(file, pem).expect("the root");
    let issuer = Issuer::new(params, key);

    let key = KeyPair::generate().expect("a key");
    let mut params = CertificateParams::new(["api.github.com".to_owned()]).expect("a certificate");
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    (params.not_before, params.not_after) = (now - day, now + day);
    let certificate = params.signed_by(&key, &issuer).expect("a certificate");
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_no_client_auth()
        .with_single_cert(
            vec![certificate.der().clone()],
            PrivateKeyDer::Pkcs8(key.serialize_der().into()),
        )
        .expect("a server");
    TlsAcceptor::from(Arc::new(config))
}

/// A home whose server calls itself `name` and has a checkout of `Acme/App`.
fn machine(name: &str) -> Home {
    let home = Home::new();
    let path = home.path().join("base/userdata/settings.json");
    let kept = std::fs::read_to_string(&path).expect("the settings");
    let mut settings: Value = serde_json::from_str(&kept).expect("JSON");
    settings["environmentName"] = name.into();
    std::fs::write(path, settings.to_string()).expect("the settings");

    let folder = home.path().join("project");
    let git = |arguments: &[&str]| {
        let done = Command::new("git")
            .args(arguments)
            .current_dir(&folder)
            .env("HOME", home.path().join("home"))
            .output()
            .expect("git runs");
        assert!(done.status.success(), "{arguments:?}: {done:?}");
    };
    git(&["init", "--quiet", "--initial-branch=main"]);
    git(&["remote", "add", "origin", "https://github.com/Acme/App.git"]);
    home
}

async fn start(home: &Home, root: &Path, proxy: &str) -> Server {
    let root = root.display().to_string();
    let variables = [
        ("GH_TOKEN", TOKEN),
        ("NODE_EXTRA_CA_CERTS", root.as_str()),
        ("NODE_USE_ENV_PROXY", "1"),
        ("NO_PROXY", ""),
        ("no_proxy", ""),
        ("http_proxy", proxy),
        ("https_proxy", proxy),
    ];
    Server::start_with(home, 0, &variables).await
}

fn paired(runtime: &mut Runtime<App>, link: &str) {
    runtime.click("link");
    enter(runtime, link);
    until(runtime, "pairing", |runtime| runtime.state.main().is_some());
}

fn press(runtime: &mut Runtime<App>, key: &str) {
    assert!(runtime.find(key).is_some(), "no {key}");
    runtime.click(key);
    settle(runtime);
}

fn choose(runtime: &mut Runtime<App>, machine: &str, value: &str) {
    let list = format!("sharing-permission:{machine}");
    press(runtime, &format!("{list}-trigger"));
    press(runtime, &format!("{list}-option-{value}"));
}

/// Comments on pull request 7 of the shown machine's project, and waits for the answer.
fn comment(runtime: &mut Runtime<App>, project: &str, words: &str) -> Result<Value, Refusal> {
    let answer = Rc::new(RefCell::new(None));
    let heard = Rc::clone(&answer);
    let input = json!({"projectId": project, "repository": "Acme/App", "number": 7, "body": words});
    runtime.update(move |app, _| {
        let main = app.main_mut().expect("the screen");
        main.call(
            Call::change("pullRequests.comment", input),
            move |_, said| *heard.borrow_mut() = Some(said),
        );
    });
    until(runtime, "the comment's answer", |_| {
        answer.borrow().is_some()
    });
    settle(runtime);
    answer.borrow_mut().take().expect("an answer")
}

#[test]
fn a_comment_goes_through_the_other_machine_once_and_stays_at_home_after_off() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let (far, near) = (machine("Tower"), machine("Desk"));
    let root = far.path().join("root.pem");
    let tls = certificate(&root);
    let (tower, desk, links, at_tower, at_desk, ids) = tokio.block_on(async {
        let (proxy, at_tower) = stand_in(tls.clone()).await;
        let (other, at_desk) = stand_in(tls).await;
        let tower = start(&far, &root, &proxy).await;
        let desk = start(&near, &root, &other).await;
        let theirs = tower.pair().await;
        let mine = desk.pair().await;
        tower.create_project(&far, &theirs).await;
        let project = json!({
            "type": "project.create", "commandId": "command-desk", "projectId": "desk-app",
            "title": "App", "workspaceRoot": near.path().join("project").display().to_string(),
        });
        call(&mine, "projects.mutate", &project).await;
        let mut ids = Vec::new();
        for session in [&theirs, &mine] {
            let config = ask(session, "server.getConfig", &json!({})).await;
            let id = config["environment"]["environmentId"].as_str();
            ids.push(id.expect("its id").to_owned());
        }
        // The first is another computer's: its address is not this computer's own.
        let link = tower.new_pairing_url(&theirs).await;
        let links = [
            desk.new_pairing_url(&mine).await,
            link.replace("127.0.0.1", "0.0.0.0"),
        ];
        (tower, desk, links, at_tower, at_desk, ids)
    });
    let _servers = (tower, desk);
    let [tower_id, desk_id] = [ids[0].clone(), ids[1].clone()];

    let store = Store::in_home(&far.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    runtime.frame(FRAME);
    let [desk_link, tower_link] = links;
    paired(&mut runtime, &desk_link);
    runtime.update(|app, _| app.add_machine());
    settle(&mut runtime);
    paired(&mut runtime, &tower_link);
    until(&mut runtime, "both machines", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.links_offered())
    });

    runtime.update(|app, _| {
        let main = app.main_mut().expect("the screen");
        main.open_settings(Page::Links);
    });
    settle(&mut runtime);
    press(&mut runtime, "sharing-head");
    choose(&mut runtime, &tower_id, "read-write");
    choose(&mut runtime, &desk_id, "read-write");

    let project = talia_native_testing::PROJECT;
    let said = comment(&mut runtime, project, "Is the lamp lit?");
    said.unwrap_or_else(|refusal| {
        panic!("{refusal:?}; the other was asked {:?}", at_desk.0.lock())
    });
    assert_eq!(at_desk.comments(), ["Is the lamp lit?"]);
    assert_eq!(at_tower.comments(), Vec::<String>::new());

    runtime.update(|app, _| {
        let main = app.main_mut().expect("the screen");
        main.open_settings(Page::Links);
    });
    settle(&mut runtime);
    // Opened anew, the section is folded again.
    press(&mut runtime, "sharing-head");
    choose(&mut runtime, &desk_id, "off");
    let said = comment(&mut runtime, project, "And now?");
    said.unwrap_or_else(|refusal| panic!("{refusal:?}"));
    assert_eq!(at_tower.comments(), ["And now?"]);
    assert_eq!(at_desk.comments(), ["Is the lamp lit?"]);
}
