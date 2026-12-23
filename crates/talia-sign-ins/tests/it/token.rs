//! How `codex` gets the token of an account that the server keeps, against
//! what upstream's command and server say on the same socket and what it starts
//! `codex` with (`token.json`, made by `tests/upstream/regenerate.sh`).

use std::collections::HashSet;
use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use serde_json::{Value, json};
use talia_codex::managed::{Login, Logins};
use talia_codex::settings::{Instance, parse_instance};
use talia_kernel::Env;
use talia_kernel::testing::id;
use talia_prims::{ManualClock, SystemRandom};
use talia_sign_ins::chatgpt::broker::{Access, Broker};
use talia_sign_ins::chatgpt::secrets::name_of;
use talia_sign_ins::chatgpt::{Credentials, Place, token};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UnixListener, UnixStream};

use crate::service::World;

static RECORDED: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../token.json")).unwrap());

fn list(value: &Value) -> &Vec<Value> {
    value.as_array().unwrap()
}

fn texts(value: &Value) -> Vec<String> {
    let texts = list(value).iter();
    texts.map(|it| it.as_str().unwrap().to_owned()).collect()
}

fn credentials() -> Credentials {
    serde_json::from_value(RECORDED["credentials"].clone()).unwrap()
}

/// A folder whose path is short enough for a socket, whatever `TMPDIR` is.
fn short_folder() -> tempfile::TempDir {
    tempfile::tempdir_in("/tmp").unwrap()
}

#[tokio::test]
async fn the_command_asks_and_understands_as_upstreams() {
    let folder = short_folder();
    let (environment, key) = (&RECORDED["environment"], &RECORDED["key"]);
    let clock = ManualClock::default();
    for (index, case) in list(&RECORDED["commands"]).iter().enumerate() {
        let endpoint = folder.path().join(index.to_string());
        let server = UnixListener::bind(&endpoint).unwrap();
        let answers = async {
            let (mut asker, _) = server.accept().await.unwrap();
            let mut asked = vec![0; 4096];
            let length = asker.read(&mut asked).await.unwrap();
            for part in list(&case["answer"]) {
                let part = match part {
                    Value::String(part) => part.clone(),
                    long => {
                        let length = usize::try_from(long[1].as_u64().unwrap()).unwrap();
                        format!("{{\"token\":\"{}\"}}\n", "a".repeat(length))
                    }
                };
                // Whoever has heard enough is gone.
                let _ = asker.write_all(part.as_bytes()).await;
            }
            asked.truncate(length);
            String::from_utf8(asked).unwrap()
        };
        let args = json!([endpoint, "codex-work", environment, key]);
        let args = texts(&args);
        let (asked, token) = tokio::join!(answers, token::ask(&args, &clock));
        assert_eq!(json!(asked), case["asked"]);
        let answer = &case["answer"];
        match &case["stdout"] {
            Value::String(none) if case["code"] == 1 => {
                assert!(none.is_empty() && token.is_none(), "{answer}");
            }
            Value::String(text) => assert_eq!(token.as_ref(), Some(text), "{answer}"),
            long => assert_eq!(json!(token.unwrap().len()), long[1], "{answer}"),
        }
    }
    for case in list(&RECORDED["refused"]) {
        assert_eq!(case["code"], 1);
        let gone = folder.path().join("gone").display().to_string();
        let args = texts(&case["args"]).into_iter();
        let args: Vec<String> = args.map(|arg| arg.replace("$GONE", &gone)).collect();
        assert!(token::ask(&args, &clock).await.is_none());
    }
}

#[tokio::test]
async fn the_command_does_not_wait_for_ever() {
    let folder = short_folder();
    let endpoint = folder.path().join("s");
    let _silent = UnixListener::bind(&endpoint).unwrap();
    let args = json!([endpoint, "codex", "here", RECORDED["key"]]);
    let args = texts(&args);
    let clock = ManualClock::default();
    let asks = tokio::spawn({
        let clock = clock.clone();
        async move { token::ask(&args, &clock).await }
    });
    while clock.sleepers() == 0 {
        tokio::task::yield_now().await;
    }
    clock.advance(token::COMMAND_TIMEOUT).await;
    assert!(asks.await.unwrap().is_none());
}

async fn broker(clock: &ManualClock, access: Access) -> Broker {
    let env = Env {
        clock: Arc::new(clock.clone()),
        uuids: crate::codex::random_ids(),
    };
    let environment = RECORDED["environment"].as_str().unwrap().to_owned();
    let parents = vec![std::env::temp_dir(), "/tmp".into()];
    let opened = Broker::open(parents, environment, env, &SystemRandom, access);
    opened.await.unwrap()
}

/// The token of the recorded login.
fn recorded() -> Access {
    Arc::new(|_, key| {
        Box::pin(async move {
            let credentials = credentials();
            (credentials.key() == key).then_some(credentials.access_token)
        })
    })
}

#[tokio::test]
async fn a_request_gets_upstreams_answer() {
    let broker = broker(&ManualClock::default(), recorded()).await;
    let mut kinds = HashSet::new();
    for case in list(&RECORDED["requests"]) {
        let mut asker = UnixStream::connect(broker.endpoint()).await.unwrap();
        for part in texts(&case["parts"]) {
            let _ = asker.write_all(part.as_bytes()).await;
        }
        if case["ends"] == true {
            asker.shutdown().await.unwrap();
        }
        let mut answer = String::new();
        // A connection that was refused before all was read ends with an error.
        let _ = asker.read_to_string(&mut answer).await;
        assert_eq!(answer, case["answer"].as_str().unwrap(), "{}", case["name"]);
        kinds.insert(answer.is_empty());
    }
    assert_eq!(kinds.len(), 2);
}

#[tokio::test]
async fn only_the_user_can_reach_the_socket_and_it_goes_with_the_server() {
    let broker = broker(&ManualClock::default(), recorded()).await;
    let socket = Path::new(broker.endpoint()).to_owned();
    let folder = socket.parent().unwrap().to_owned();
    let mode = |path: &Path| path.symlink_metadata().unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&folder), mode(&socket)), (0o700, 0o600));
    let mut connected = UnixStream::connect(&socket).await.unwrap();
    broker.close().await;
    // Or it had not been taken yet.
    let read = connected.read(&mut [0]).await;
    assert!(matches!(read, Ok(0) | Err(_)));
    assert!(!folder.exists());
}

/// Not a folder that others can change, nor one that is too deep for a socket.
#[tokio::test]
async fn a_folder_that_will_not_do_is_passed_over() {
    let root = short_folder();
    let make = |name: &str, mode: u32| -> PathBuf {
        let folder = root.path().join(name);
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, Permissions::from_mode(mode)).unwrap();
        folder
    };
    let (open, deep, good) = (
        make("open", 0o777),
        make(&"a".repeat(90), 0o700),
        make("good", 0o700),
    );
    let gone = root.path().join("gone");
    let opened = async |parents: &[&PathBuf]| {
        let env = Env {
            clock: Arc::new(ManualClock::default()),
            uuids: crate::codex::random_ids(),
        };
        let parents = parents.iter().map(|it| (*it).clone()).collect();
        Broker::open(parents, "here".to_owned(), env, &SystemRandom, recorded()).await
    };
    let broker = opened(&[&gone, &open, &deep, &good]).await.unwrap();
    // A Mac's `/tmp` is a link, which the broker resolves.
    let resolved = good.canonicalize().unwrap();
    assert!(Path::new(broker.endpoint()).starts_with(resolved));
    assert!(opened(&[&gone, &open, &deep]).await.is_err());
    let is_empty = |folder: &Path| std::fs::read_dir(folder).unwrap().next().is_none();
    assert!(is_empty(&open) && is_empty(&deep));

    // What has taken its place meanwhile is not the server's to remove.
    let folder = Path::new(broker.endpoint()).parent().unwrap().to_owned();
    std::fs::rename(&folder, root.path().join("moved")).unwrap();
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("s"), "another's").unwrap();
    broker.close().await;
    assert!(folder.join("s").exists());
}

#[tokio::test]
async fn silent_connections_and_too_many_end() {
    let clock = ManualClock::default();
    let broker = broker(&clock, Arc::new(|_, _| Box::pin(std::future::pending()))).await;
    let connect = || UnixStream::connect(broker.endpoint());
    let mut silent = Vec::new();
    for _ in 0..32 {
        silent.push(connect().await.unwrap());
    }
    while clock.sleepers() < 32 {
        tokio::task::yield_now().await;
    }
    assert_eq!(connect().await.unwrap().read(&mut [0]).await.unwrap(), 0);
    clock.advance(Duration::from_secs(5)).await;
    for connection in &mut silent {
        assert_eq!(connection.read(&mut [0]).await.unwrap(), 0);
    }

    // Of those who ask, sixteen can wait.
    let request = RECORDED["requests"][0]["parts"][0].as_str().unwrap();
    let mut waiting = Vec::new();
    for _ in 0..16 {
        let mut asker = connect().await.unwrap();
        asker.write_all(request.as_bytes()).await.unwrap();
        waiting.push(asker);
    }
    while clock.sleepers() < 16 {
        tokio::task::yield_now().await;
    }
    // Their own time has begun, not the one for a request.
    clock.advance(Duration::from_secs(5)).await;
    let mut late = connect().await.unwrap();
    late.write_all(request.as_bytes()).await.unwrap();
    assert_eq!(late.read(&mut [0]).await.unwrap(), 0);
    clock.advance(token::COMMAND_TIMEOUT).await;
    for asker in &mut waiting {
        assert_eq!(asker.read(&mut [0]).await.unwrap(), 0);
    }
    broker.close().await;
}

#[test]
fn codex_is_started_as_upstream_starts_it() {
    for case in list(&RECORDED["launches"]) {
        let config = json!({"config": case["config"]});
        let (mut settings, variables) = parse_instance(&config).unwrap();
        settings.managed = true;
        let host = case["env"].as_object().unwrap().iter();
        let host = host.map(|(name, value)| (name.into(), value.as_str().unwrap().into()));
        // With the settings in place of the paths, a home is told by its name.
        settings.home_path = settings.home_path.replace("$SHARED", "/shared");
        settings.shadow_home_path = settings.shadow_home_path.replace("$ROOT", "/root");
        let environment = RECORDED["environment"].as_str().unwrap();
        let key = credentials().key();
        let instance = case["id"].as_str().unwrap();
        let args = [token::COMMAND, "$ENDPOINT", instance, environment, &key];
        let login = Login {
            command: case["program"].as_str().unwrap().to_owned(),
            args: args.map(str::to_owned).into(),
            key: key.clone(),
            timeout_ms: 80_000,
        };
        let started = Instance::managed(
            &id(instance),
            settings,
            &variables,
            &host.collect(),
            Path::new("/home/someone"),
            Path::new("/state"),
        );
        let started = started.with_login(Path::new("/opt/codex"), &login);
        let command = started.app_server("/".into(), String::new());
        assert_eq!(json!(command.program), case["binary"]);
        assert_eq!(json!(command.args), case["args"]);
        let real = |text: &str| {
            let text = text.replace("$SHARED", "/shared");
            text.replace("$ROOT", "/root").replace("$STATE", "/state")
        };
        let mut env = command.env;
        for (name, value) in case["environment"].as_object().unwrap() {
            let has = env.remove(std::ffi::OsStr::new(name));
            assert_eq!(has.unwrap(), *real(value.as_str().unwrap()), "{name}");
        }
        // What talia sets for every Codex.
        env.remove(std::ffi::OsStr::new("PATH"));
        env.remove(std::ffi::OsStr::new("CODEX_INTERNAL_ORIGINATOR_OVERRIDE"));
        assert!(env.is_empty(), "{env:?}");
    }
}

/// From the saved login to the command that `codex` runs, and until the
/// connection is another one.
#[tokio::test]
async fn codex_gets_the_token_of_the_sign_in_it_was_started_with() {
    let world = World::new(vec![]);
    let codex = id("codex-work");
    let secrets = world.folder.path().join("secrets");
    std::fs::create_dir(&secrets).unwrap();
    let saved = secrets.join(format!("{}.bin", name_of("codex-chatgpt", "codex-work")));
    let mut login = credentials();
    let save = |login: &Credentials| {
        std::fs::write(&saved, talia_json::to_string(login).unwrap()).unwrap();
    };
    let sign_ins = &world.sign_ins;
    let error = sign_ins.codex_login(&codex).await.unwrap_err();
    assert_eq!(error.detail, "Sign in with ChatGPT to use managed Codex.");
    save(&login);
    let started = sign_ins.codex_login(&codex).await.unwrap();
    assert_eq!(started.command, "/opt/talia");
    assert_eq!(started.key, login.key());
    let secret = |args: &[String]| args.iter().any(|arg| arg.contains("kept-"));
    assert!(!secret(&started.args));
    let ask = || token::ask(&started.args[1..], &world.clock);
    assert_eq!(ask().await.unwrap(), "kept-access");
    login.access_token = "kept-renewed".to_owned();
    save(&login);
    assert_eq!(ask().await.unwrap(), "kept-renewed");
    login.subject = "user-2".to_owned();
    save(&login);
    assert!(ask().await.is_none());

    sign_ins.close().await;
    assert!(!Path::new(&started.args[1]).exists());
    let error = sign_ins.codex_login(&codex).await.unwrap_err();
    assert_eq!(error.operation, "runtime");
}

/// What the driver asks: who is signed in, and which models that account has.
#[tokio::test]
async fn the_driver_hears_who_is_signed_in_and_of_their_models() {
    let socket = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let place = Place {
        discovery: "http://127.0.0.1:9/".to_owned(),
        resource: format!("http://{}/v1", socket.local_addr().unwrap()),
        strict: false,
        stand_in: false,
    };
    let world = World::at(vec![], place);
    let codex = id("codex-work");
    let logins: &dyn Logins = &*world.sign_ins;
    assert!(logins.account(&codex).await.is_none());
    let error = logins.login(&codex).await.unwrap_err();
    assert_eq!(error, "Sign in with ChatGPT to use managed Codex.");

    let secrets = world.folder.path().join("secrets");
    std::fs::create_dir(&secrets).unwrap();
    let saved = secrets.join(format!("{}.bin", name_of("codex-chatgpt", "codex-work")));
    std::fs::write(&saved, RECORDED["credentials"].to_string()).unwrap();
    let account = logins.account(&codex).await.unwrap();
    assert_eq!(account.key, credentials().key());
    assert_eq!(account.client_id, "oaiapp_test");
    assert!(account.shares && account.email.is_none());

    let serve = async |answer: &str| {
        let (mut connection, _) = socket.accept().await.unwrap();
        let mut asked = Vec::new();
        while !asked.ends_with(b"\r\n\r\n") {
            asked.push(connection.read_u8().await.unwrap());
        }
        connection.write_all(answer.as_bytes()).await.unwrap();
        String::from_utf8(asked).unwrap()
    };
    let body = r#"{"models":[]}"#;
    for (status, expected) in [("200 OK", Some(json!({"models": []}))), ("401 No", None)] {
        let answer = format!(
            "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let (catalog, asked) = tokio::join!(logins.catalog(&codex, &account.key), serve(&answer));
        assert_eq!(catalog, expected);
        assert!(asked.starts_with("GET /v1/models HTTP/1.1\r\n"), "{asked}");
        assert!(asked.contains("authorization: Bearer kept-access\r\n"));
    }
    // Another sign-in's models are not asked for.
    let other = RECORDED["key"].as_str().unwrap();
    assert!(logins.catalog(&codex, other).await.is_none());
    world.sign_ins.close().await;
}
