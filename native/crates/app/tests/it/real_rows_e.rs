//! More rows against a real talia server. Row 32, reading an answer aloud: the speech service is a
//! scripted one of the test's own, which the server reaches as it would the real one, through
//! `HTTPS_PROXY` and a certificate made here. It passes nothing on, and nothing makes a sound.
//! Row 63, the buttons of a pull request that delete a branch, revert and let workflows run.

use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rcgen::{
    BasicConstraints, CertificateParams, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, date_time_ymd,
};
use rune::{Env, Runtime};
use rustls::pki_types::PrivateKeyDer;
use serde_json::{Value, json};
use talia_native::app::App;
use talia_native::read_aloud_scenes::{self, Told};
use talia_native::{SIZE, host_with};
use talia_native_client::Store;
use talia_native_testing::{Home, Server};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;

use crate::pull_review::{reach, typed};
use crate::real_rows::{Real, github_says, name_of};
use crate::server::{has_answer, now, until};
use crate::window::toasted;
use crate::{FRAME, enter, settle};

const SERVICE: &str = "api.elevenlabs.io";
/// Not a key of anyone.
const KEY: &str = "made-up-key";
/// What the service answers with, and its base64.
const SOUND: &str = "made-up sound";
const SOUND_64: &str = "bWFkZS11cCBzb3VuZA==";

/// A request the service got: its first line, its headers in lower case, its body.
#[derive(Clone, Debug)]
struct Asked {
    line: String,
    headers: String,
    body: String,
}

#[derive(Default)]
struct Heard {
    asked: Vec<Asked>,
    /// The next speech is refused, as for a key that is not taken.
    refuse: bool,
}

struct Speech {
    heard: Arc<Mutex<Heard>>,
    proxy: String,
    /// The file that holds the root the service's certificate is signed with.
    root: std::path::PathBuf,
}

/// A certificate as `NODE_EXTRA_CA_CERTS` reads it.
fn pem(der: &[u8]) -> String {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for three in der.chunks(3) {
        let mut four = [0; 4];
        four[1..=three.len()].copy_from_slice(three);
        let bits = u32::from_be_bytes(four);
        for at in 0..4 {
            let letter = LETTERS[(bits >> (18 - 6 * at)) as usize & 63] as char;
            text.push(if at <= three.len() { letter } else { '=' });
        }
    }
    format!("-----BEGIN CERTIFICATE-----\n{text}\n-----END CERTIFICATE-----\n")
}

/// A root, written to `file`, and a server for [`SERVICE`] signed by it.
#[expect(deprecated, reason = "ring has no post-quantum algorithms")]
fn certificate(file: &std::path::Path) -> TlsAcceptor {
    let since_1970 = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = date_time_ymd(1970, 1, 1) + since_1970.expect("a time");
    let day = Duration::from_secs(24 * 60 * 60);
    let key = KeyPair::generate().expect("a key");
    let mut params = CertificateParams::new(Vec::<String>::new()).expect("a root");
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
    (params.not_before, params.not_after) = (now - day, now + day);
    let root = params.self_signed(&key).expect("a root");
    std::fs::write(file, pem(root.der())).expect("the root's file");
    let issuer = Issuer::new(params, key);

    let key = KeyPair::generate().expect("a key");
    let mut params = CertificateParams::new([SERVICE.to_owned()]).expect("a certificate");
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

/// One request's head and body.
async fn request(from: &mut (impl tokio::io::AsyncRead + Unpin)) -> Option<Asked> {
    let mut bytes = Vec::new();
    let mut some = [0; 4096];
    loop {
        if let Some(end) = bytes.windows(4).position(|four| four == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&bytes[..end]).into_owned();
            let (line, headers) = head.split_once("\r\n").unwrap_or((&head, ""));
            let headers = headers.to_lowercase();
            let long = headers
                .lines()
                .find_map(|one| one.strip_prefix("content-length:"))
                .map_or(0, |long| long.trim().parse().expect("a length"));
            if bytes.len() >= end + 4 + long {
                return Some(Asked {
                    line: line.to_owned(),
                    headers: headers.clone(),
                    body: String::from_utf8_lossy(&bytes[end + 4..end + 4 + long]).into_owned(),
                });
            }
        }
        let read = from.read(&mut some).await.ok()?;
        if read == 0 {
            return None;
        }
        bytes.extend_from_slice(&some[..read]);
    }
}

/// What the service says to `asked`.
fn answer(asked: &Asked, refuse: bool) -> (&'static str, String) {
    if asked.line.contains("/v1/models") {
        let models = json!([
            { "model_id": "eleven_multilingual_v2", "name": "Multilingual v2" },
            { "model_id": "eleven_flash_v2_5", "name": "Flash v2.5" },
        ]);
        ("200 OK", models.to_string())
    } else if asked.line.contains("/v2/voices") {
        let voices = json!({ "voices": [
            { "voice_id": "voice-ada", "name": "Ada" },
            { "voice_id": "voice-bo", "name": "Bo" },
        ]});
        ("200 OK", voices.to_string())
    } else if asked.line.contains("/v1/text-to-speech/") && !refuse {
        let line = json!({ "audio_base64": SOUND_64, "alignment": null });
        ("200 OK", format!("{line}\n"))
    } else {
        ("401 Unauthorized", "{}".to_owned())
    }
}

async fn serve(mut one: TcpStream, tls: TlsAcceptor, heard: Arc<Mutex<Heard>>) -> Option<()> {
    let connect = request(&mut one).await?;
    if !connect.line.starts_with(&format!("CONNECT {SERVICE}:443 ")) {
        // Nowhere else is reached.
        let refused = b"HTTP/1.1 403 Forbidden\r\ncontent-length: 0\r\n\r\n";
        return one.write_all(refused).await.ok();
    }
    let open = b"HTTP/1.1 200 Connection established\r\n\r\n";
    one.write_all(open).await.ok()?;
    let mut inside = tls.accept(one).await.ok()?;
    let asked = request(&mut inside).await?;
    let (status, body) = {
        let mut heard = heard.lock().expect("heard");
        eprintln!("speech service: {}", asked.line);
        heard.asked.push(asked.clone());
        answer(&asked, heard.refuse)
    };
    let head = format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n",
        body.len()
    );
    inside.write_all(head.as_bytes()).await.ok()?;
    inside.write_all(body.as_bytes()).await.ok()?;
    inside.shutdown().await.ok()
}

impl Speech {
    async fn start(home: &Home) -> Self {
        let root = home.path().join("speech-root.pem");
        let tls = certificate(&root);
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
        let proxy = format!("http://{}", listener.local_addr().expect("a port"));
        let heard = Arc::new(Mutex::new(Heard::default()));
        let kept = Arc::clone(&heard);
        tokio::spawn(async move {
            while let Ok((one, _)) = listener.accept().await {
                tokio::spawn(serve(one, tls.clone(), Arc::clone(&kept)));
            }
        });
        Self { heard, proxy, root }
    }

    /// The requests for speech so far.
    fn spoken(&self) -> Vec<Asked> {
        let heard = self.heard.lock().expect("heard");
        let asked = heard.asked.iter();
        asked
            .filter(|one| one.line.starts_with("POST "))
            .cloned()
            .collect()
    }
}

/// Waits for what is drawn under `key`, brings it into view and presses it.
fn press(runtime: &mut Runtime<App>, key: &str) {
    until(runtime, key, |runtime| runtime.find(key).is_some());
    // The Voice page is several screens long, and it has a list of models that scrolls by
    // itself where the middle of the window is: the wheel is turned in the page's left margin.
    // Which way goes down is found by trying.
    let mut down = 1.0;
    for _ in 0..6 {
        let at = runtime.find(key).expect("seen").1;
        if (100.0..750.0).contains(&at) {
            break;
        }
        runtime.wheel(340.0, 450.0, down * (at - 450.0));
        runtime.frame(FRAME);
        runtime.frame(FRAME);
        let now = runtime.find(key).expect("seen").1;
        // Farther than before, or not moved at all at an end of the page.
        if (now - 450.0).abs() >= (at - 450.0).abs() {
            down = -down;
        }
    }
    reach(runtime, key);
}

/// Opens the select `key` and takes the option `id`, whose list stands by it.
fn choose(runtime: &mut Runtime<App>, key: &str, id: &str) {
    press(runtime, &format!("{key}-trigger"));
    let option = format!("{key}-option-{id}");
    until(runtime, &option, |runtime| runtime.find(&option).is_some());
    runtime.click(&option);
    settle(runtime);
}

fn label(runtime: &Runtime<App>, key: &str) -> Option<String> {
    let elements = runtime.elements();
    let one = elements
        .iter()
        .find(|one| one.key.as_deref() == Some(key))?;
    one.label.clone()
}

/// Presses what is called `words`.
fn press_named(runtime: &mut Runtime<App>, words: &str) {
    until(runtime, words, |runtime| {
        let mut elements = runtime.elements().into_iter();
        elements.any(|one| one.accessible_name.as_deref() == Some(words))
    });
    let elements = runtime.elements();
    let one = elements
        .iter()
        .find(|one| one.accessible_name.as_deref() == Some(words))
        .expect("seen");
    let [left, top, wide, high] = one.rect;
    let (x, y) = (left + wide / 2.0, top + high / 2.0);
    runtime.pointer_move(x, y);
    runtime.pointer_down(x, y);
    runtime.pointer_up(x, y);
    runtime.frame(FRAME);
}

fn log(told: &Told) -> Vec<String> {
    std::mem::take(&mut told.log.borrow_mut())
}

#[test]
fn an_answer_is_read_aloud_by_the_servers_speech() {
    let tokio = tokio::runtime::Runtime::new().expect("a runtime");
    let home = Home::new();
    let (speech, server, link) = tokio.block_on(async {
        let speech = Speech::start(&home).await;
        let root = speech.root.to_str().expect("a path").to_owned();
        let variables = [
            // Without this one the server ignores the proxy, as Node does, and asks the real
            // service.
            ("NODE_USE_ENV_PROXY", "1"),
            ("HTTPS_PROXY", speech.proxy.as_str()),
            ("NODE_EXTRA_CA_CERTS", root.as_str()),
        ];
        let server = Server::start_with(&home, 0, &variables).await;
        let session = server.pair().await;
        server.create_project(&home, &session).await;
        server.create_thread(&session, "one", "First thread").await;
        let link = server.new_pairing_url(&session).await;
        (speech, server, link)
    });
    let store = Store::in_home(&home.path().join("home"));
    let host = host_with(store, now);
    let mut runtime = host.headless_runtime_with_on_ready(SIZE, Env::new(false, 1.0));
    let told = Rc::<Told>::default();
    runtime.state.speaker = Some(read_aloud_scenes::speaker(&told));
    // The Voice page has the keys where this app can record. Nothing does here.
    runtime.state.microphone = Some(Rc::new(|_, _, _| Err("no microphone".to_owned())));
    runtime.frame(FRAME);
    runtime.click("link");
    enter(&mut runtime, &link);
    until(&mut runtime, "opening the thread", |runtime| {
        let main = runtime.state.main();
        main.is_some_and(|main| main.thread().is_some())
    });
    runtime.click("message");
    enter(&mut runtime, "Is the lamp on?");
    until(&mut runtime, "an answer", |runtime| {
        has_answer(runtime, "You said: Is the lamp on?")
    });
    until(&mut runtime, "the end of the turn", |runtime| {
        !runtime.state.main().is_some_and(|main| main.is_running())
    });
    // No voice is chosen yet: nothing offers to read.
    assert!(runtime.find("read-answer").is_none());

    // The key, typed on the Voice page and kept by the server.
    press(&mut runtime, "open-settings");
    press_named(&mut runtime, "Voice");
    // The server's own models come late and push what is below them down.
    until(&mut runtime, "the server's speech models", |runtime| {
        runtime
            .state
            .main()
            .is_some_and(|main| main.speech_models().is_some())
    });
    settle(&mut runtime);
    press(&mut runtime, "key-add-elevenlabs");
    until(&mut runtime, "the form", |runtime| {
        runtime.find("voice-key-field").is_some()
    });
    typed(&mut runtime, "voice-key-field", KEY);
    press(&mut runtime, "voice-key-save");
    until(&mut runtime, "the saved key", |runtime| {
        runtime.find("key-change-elevenlabs").is_some() && runtime.find("voice-key-field").is_none()
    });

    // The provider, after its consent; its models and voices come from the service.
    choose(&mut runtime, "reader", "elevenlabs");
    until(&mut runtime, "the question", |runtime| {
        runtime.find("reader-use").is_some()
    });
    crate::double_press::wait(&mut runtime, 0.6);
    press(&mut runtime, "reader-use");
    choose(&mut runtime, "reader-model", "eleven_flash_v2_5");
    choose(&mut runtime, "reader-voice", "voice-bo");
    let settings = runtime.state.main().expect("main").read_aloud_settings();
    assert_eq!(
        (settings.model.as_str(), settings.voice.as_str()),
        ("eleven_flash_v2_5", "voice-bo")
    );
    assert!(speech.spoken().is_empty());

    press(&mut runtime, "close-settings");
    press(&mut runtime, "read-answer");
    until(&mut runtime, "the sound", |_| {
        told.log.borrow().iter().any(|line| line == "play")
    });
    assert_eq!(
        log(&told),
        [format!("recording {SOUND} at 1"), "play".to_owned()]
    );
    let spoken = speech.spoken();
    assert_eq!(spoken.len(), 1, "{spoken:?}");
    assert!(
        spoken[0]
            .line
            .contains("/v1/text-to-speech/voice-bo/stream/with-timestamps?"),
        "{spoken:?}"
    );
    assert!(
        spoken[0].headers.contains(&format!("xi-api-key: {KEY}")),
        "{spoken:?}"
    );
    let body: Value = serde_json::from_str(&spoken[0].body).expect("a body");
    assert_eq!(body["model_id"], "eleven_flash_v2_5");
    assert_eq!(body["text"], "You said: Is the lamp on?");

    assert_eq!(
        label(&runtime, "read-answer").as_deref(),
        Some("Stop reading")
    );
    press(&mut runtime, "read-stop");
    until(&mut runtime, "silence", |runtime| {
        runtime.find("read-bar").is_none()
    });
    assert_eq!(log(&told), ["silent"]);

    // A refusal by the service is said, in the server's words.
    speech.heard.lock().expect("heard").refuse = true;
    press(&mut runtime, "read-answer");
    until(&mut runtime, "the refusal", |runtime| {
        toasted(runtime).is_some_and(|(title, text)| {
            format!("{title} {text}").contains("ElevenLabs rejected the API key")
        })
    });
    assert_eq!(log(&told), Vec::<String>::new());
    assert_eq!(
        label(&runtime, "read-answer").as_deref(),
        Some("Read aloud")
    );
    drop(runtime);
    tokio.block_on(server.kill());
}

const HEAD: &str = "1111111111111111111111111111111111111111";
const OTHER: &str = "3333333333333333333333333333333333333333";

/// The reply upstream got under this name in the recorded case `case` of the server's tests.
fn acted(case: &str, name: &str) -> Option<Value> {
    let file: Value = serde_json::from_str(include_str!(
        "../../../../../crates/talia-pull-requests/tests/upstream/expected/act.json"
    ))
    .ok()?;
    let case = file.as_array()?.iter().find(|one| one["name"] == case)?;
    let exchange = case["exchanges"].as_array()?.iter().find(|exchange| {
        let request = &exchange["request"];
        let method = request["method"].as_str().unwrap_or_default();
        let path = request["path"].as_str().unwrap_or_default();
        name_of(&format!("{method} {path}"), &request["body"]).starts_with(name)
    })?;
    Some(exchange["reply"]["body"].clone())
}

/// The branch of the merged pull request has commits the pull request does not.
static BRANCH_MOVED: AtomicBool = AtomicBool::new(false);

/// The pull request is merged and its branch is still there.
fn merged_says(name: &str, asked: &[(String, Value)]) -> Option<Value> {
    let short = name_of(name, &asked.last()?.1);
    let case = "the merged branch deleted";
    match short.as_str() {
        "PullRequestBranchToDelete" | "DeletePullRequestBranch" => acted(case, &short),
        "PullRequestSourceBranch" => {
            let mut answer = acted(case, &short)?;
            if BRANCH_MOVED.load(Ordering::SeqCst) {
                answer["data"]["node"]["ref"]["target"]["oid"] = json!(OTHER);
            }
            Some(answer)
        }
        "GET /user" => acted(case, &short),
        "PullRequestNodeId" | "RevertPullRequest" => acted("reverted", &short),
        _ => {
            let mut answer = github_says(name, asked)?;
            if short == "PullRequestCore" || short == "PullRequestActionState" {
                let pull = &mut answer["data"]["repository"]["pullRequest"];
                pull["state"] = json!("MERGED");
                pull["mergedAt"] = json!("2026-01-23T00:00:00Z");
            }
            Some(answer)
        }
    }
}

#[test]
fn a_merged_branch_is_deleted_and_the_change_reverted_on_a_real_server() {
    let mut real = Real::start_with(merged_says);
    real.opens_the_pull_request();

    // The branch gets commits between the question and the yes: it is kept.
    real.press("pull-do:delete-branch");
    real.reads("This deletes feature/one from Acme/App.");
    assert!(real.github.sent("DeletePullRequestBranch").is_none());
    BRANCH_MOVED.store(true, Ordering::SeqCst);
    real.a_moment();
    real.press("pull-do:delete-branch");
    real.reads("The source branch has new commits and was not deleted.");
    assert!(real.github.sent("DeletePullRequestBranch").is_none());

    BRANCH_MOVED.store(false, Ordering::SeqCst);
    real.a_moment();
    real.twice("pull-do:delete-branch");
    let sent = real.sent("DeletePullRequestBranch");
    assert_eq!(
        sent["variables"]["input"],
        json!({"repositoryId": "R_1", "refUpdates": [{"name": "refs/heads/feature/one",
            "beforeOid": HEAD, "afterOid": "0".repeat(40)}]})
    );

    real.press("pull-do:revert");
    real.reads("takes #7 (feature/one) out of main.");
    assert!(real.github.sent("RevertPullRequest").is_none());
    real.a_moment();
    real.press("pull-do:revert");
    let sent = real.sent("RevertPullRequest");
    assert_eq!(sent["variables"], json!({"pullRequestId": "PR_7"}));
    real.reads("Revert asked for");
    real.end();
}

const APPROVE: &str = "POST /repos/Acme/App/actions/runs/21/approve";

/// A run of the pull request's head waits for approval, until it is approved.
fn waits_says(name: &str, asked: &[(String, Value)]) -> Option<Value> {
    let short = name_of(name, &asked.last()?.1);
    let case = "waiting workflows approved";
    if short.starts_with("GET /repos/Acme/App/actions/runs?") {
        let mut runs = acted(case, "GET /repos/Acme/App/actions/runs?")?;
        if asked.iter().any(|(name, _)| name == APPROVE) {
            runs = json!({"total_count": 0, "workflow_runs": []});
        }
        return Some(runs);
    }
    if short == "PullRequestHeads" || short == APPROVE {
        return acted(case, &short);
    }
    github_says(name, asked)
}

/// The same, but the head can be pushed to.
fn pushed_says(name: &str, asked: &[(String, Value)]) -> Option<Value> {
    let mut answer = waits_says(name, asked)?;
    let short = name_of(name, &asked.last()?.1);
    if HEAD_MOVED.load(Ordering::SeqCst)
        && (short == "PullRequestCore" || short == "PullRequestActionState")
    {
        answer["data"]["repository"]["pullRequest"]["headRefOid"] = json!(OTHER);
    }
    Some(answer)
}

static HEAD_MOVED: AtomicBool = AtomicBool::new(false);

#[test]
fn waiting_workflows_are_approved_on_a_real_server() {
    let mut real = Real::start_with(waits_says);
    real.opens_the_pull_request();
    // As on the web page, what waits is said in the folded row, and let run in the open one.
    real.press("pull-checks");
    real.press("pull-do:approve-workflows");
    real.reads("This lets 1 workflow run of feature/one at 1111111 run");
    assert!(real.github.sent(APPROVE).is_none());
    real.a_moment();
    real.press("pull-do:approve-workflows");
    real.sent(APPROVE);
    until(&mut real.runtime, "nothing left to approve", |runtime| {
        runtime.find("pull-do:approve-workflows").is_none()
    });
    real.end();
}

#[test]
fn workflows_are_not_approved_past_a_head_that_moved() {
    let mut real = Real::start_with(pushed_says);
    real.opens_the_pull_request();
    // As on the web page, what waits is said in the folded row, and let run in the open one.
    real.press("pull-checks");
    real.press("pull-do:approve-workflows");
    real.reads("at 1111111 run");
    HEAD_MOVED.store(true, Ordering::SeqCst);
    real.a_moment();
    real.press("pull-do:approve-workflows");
    real.reads(&format!("The head is now {OTHER}, not {HEAD}."));
    assert!(real.github.sent(APPROVE).is_none());
    real.end();
}
