//! The restart of the registered background service after an update, against
//! what upstream does in the same cases (`tests/oracle/service2.mjs`). The
//! services are processes of the test's own: a `sleep` as the old one,
//! `tests/fixtures/service2-opencode.sh` as `opencode`, all in a temporary
//! folder, and their API is a server here.

use std::io::Write;
use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::process::ExitStatusExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use axum::Router;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};
use talia_app::Want;
use talia_kernel::{DriverFactory as _, testing::CountingUuids};
use talia_model::ProviderInstanceId;
use talia_opencode::{Host, OpenCodeFactory};
use talia_prims::ManualClock;

/// `Basic opencode:made-up`
const AUTHORIZATION: &str = "Basic b3BlbmNvZGU6bWFkZS11cA==";
const NEW: &str = "2.3.4";

#[derive(Clone)]
struct Api {
    spec: Value,
    folder: PathBuf,
    registration: PathBuf,
    posts: Arc<Mutex<Vec<String>>>,
    asked: Arc<Mutex<bool>>,
}

fn starts(folder: &Path) -> Vec<(u32, String)> {
    let started = std::fs::read_to_string(folder.join("started")).unwrap_or_default();
    let line = |line: &str| {
        let (pid, args) = line.split_once(' ').unwrap();
        (pid.parse().unwrap(), args.to_owned())
    };
    started.lines().map(line).collect()
}

fn read(file: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

async fn answer(State(api): State<Api>, method: Method, uri: Uri, headers: HeaderMap) -> Response {
    let answer = |status: u16, body: Value| {
        let kind = [(header::CONTENT_TYPE, "application/json")];
        let status = StatusCode::from_u16(status).unwrap();
        (status, kind, body.to_string()).into_response()
    };
    let authorized = headers
        .get(header::AUTHORIZATION)
        .is_some_and(|it| it == AUTHORIZATION);
    if method == Method::GET && uri.path() == "/api/info" {
        *api.asked.lock().unwrap_or_else(PoisonError::into_inner) = true;
        if !authorized {
            return answer(401, json!({}));
        }
        let Some(info) = read(&api.registration) else {
            return answer(503, json!({}));
        };
        let mut pid = info["pid"].as_u64().unwrap();
        match &api.spec["info"] {
            Value::Number(status) if *status == 404.into() => {
                return StatusCode::NOT_FOUND.into_response();
            }
            Value::String(how) if how == "first-hangs" => {
                let first = starts(&api.folder).first().map(|(pid, _)| u64::from(*pid));
                if first == Some(pid) {
                    std::future::pending::<()>().await;
                }
            }
            Value::String(how) if how == "other-pid" => pid += 1,
            _ => {}
        }
        let status = api.spec["info"].as_u64().unwrap_or(200);
        let body = json!({ "version": info["version"], "pid": pid });
        return answer(u16::try_from(status).unwrap(), body);
    }
    let unauthorized = if authorized {
        ""
    } else {
        " without the password"
    };
    let asked = format!("{method} {}{unauthorized}", uri.path());
    let mut posts = api.posts.lock().unwrap_or_else(PoisonError::into_inner);
    posts.push(asked);
    if uri.path() == "/api/experimental/persistent-pty/shutdown" {
        return StatusCode::NO_CONTENT.into_response();
    }
    if api.spec["handoff"] == 503 {
        return answer(503, json!({}));
    }
    let ticket = json!({
        "directory": "/work", "instanceID": "i1", "ticket": "t1",
        "expiresAt": 4_102_444_800_000_u64,
    });
    let none = api.spec["handoff"] == "none";
    let handoff = if none { Value::Null } else { ticket };
    answer(200, json!({ "handoff": handoff }))
}

/// The state `ps` shows, empty once it is gone.
fn state(pid: u32) -> String {
    let shown = std::process::Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&shown.stdout).trim().to_owned()
}

fn kill(pid: u32) {
    if let Some(pid) = i32::try_from(pid).ok().and_then(Pid::from_raw) {
        let _ = kill_process(pid, Signal::KILL);
    }
}

async fn written(file: &Path) -> String {
    loop {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        if text.ends_with('\n') {
            return text;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

/// The old service, and what became of it.
struct Old {
    pid: u32,
    /// The signal that ended a child of the test.
    ended: Arc<Mutex<Option<i32>>>,
    /// Its parent, which never reaps it.
    holder: Option<tokio::process::Child>,
}

async fn old_service(how: &Value, folder: &Path) -> Option<Old> {
    let ready = folder.join("ready");
    let ended: Arc<Mutex<Option<i32>>> = Arc::default();
    let mut command = tokio::process::Command::new("sh");
    command.stdin(Stdio::null()).stdout(Stdio::null());
    command.kill_on_drop(true);
    if how == "unreaped" {
        let script = format!("sleep 60 & echo $! >'{}'; exec sleep 60", ready.display());
        let holder = command.args(["-c", &script]).spawn().unwrap();
        let pid = written(&ready).await.trim().parse().unwrap();
        return Some(Old {
            pid,
            ended,
            holder: Some(holder),
        });
    }
    if how == "none" {
        return None;
    }
    let trap = if how == "stubborn" {
        "trap '' TERM; "
    } else {
        ""
    };
    let script = format!("{trap}echo >'{}'; exec sleep 60", ready.display());
    let mut child = command.args(["-c", &script]).spawn().unwrap();
    written(&ready).await;
    let pid = child.id().unwrap();
    let seen = Arc::clone(&ended);
    // It ends by itself after a minute, should the test fail before.
    tokio::spawn(async move {
        let status = child.wait().await.unwrap();
        *seen.lock().unwrap_or_else(PoisonError::into_inner) = status.signal();
    });
    Some(Old {
        pid,
        ended,
        holder: None,
    })
}

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut log = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        log.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Runs `work` while the clock goes ten times as fast as the processes it
/// waits for.
async fn passing<T>(clock: &ManualClock, work: impl Future<Output = T>) -> T {
    tokio::pin!(work);
    loop {
        tokio::select! {
            biased;
            done = &mut work => return done,
            () = tokio::time::sleep(Duration::from_millis(1)) => {}
        }
        clock.advance(Duration::from_millis(10)).await;
    }
}

async fn run(spec: &Value) -> (Value, String) {
    let home = tempfile::tempdir().unwrap();
    let folder = home.path().to_owned();
    let registration = folder.join("state/opencode/service.json");
    std::fs::create_dir_all(registration.parent().unwrap()).unwrap();
    std::fs::create_dir_all(folder.join("config/opencode")).unwrap();
    let configured = json!({ "env": { "FROM_CONFIG": "1", "XDG_STATE_HOME": "/elsewhere" } });
    std::fs::write(
        folder.join("config/opencode/service.json"),
        configured.to_string(),
    )
    .unwrap();
    let program = folder.join("opencode");
    std::fs::write(&program, include_str!("../fixtures/service2-opencode.sh")).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let version = spec["version"].as_str().unwrap_or(NEW);
    std::fs::write(folder.join("version"), version).unwrap();
    if spec["fails"] == true {
        std::fs::write(folder.join("fails"), "").unwrap();
    }

    let api = Api {
        spec: spec.clone(),
        folder: folder.clone(),
        registration: registration.clone(),
        posts: Arc::default(),
        asked: Arc::default(),
    };
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let url = format!("http://127.0.0.1:{port}");
    let app = Router::new().fallback(answer).with_state(api.clone());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let old = old_service(&spec["old"], &folder).await;
    if let Some(old) = &old {
        let release = spec["old_version"].as_str().unwrap_or("2.0.0");
        let info = json!({
            "url": url, "pid": old.pid, "version": release, "password": "made-up",
        });
        std::fs::write(&registration, info.to_string()).unwrap();
    }

    let mut process_env = vec![
        ("HOME", folder.display().to_string()),
        (
            "PATH",
            format!("{}:/usr/bin:/bin", folder.join("bin").display()),
        ),
        ("XDG_STATE_HOME", folder.join("state").display().to_string()),
        (
            "XDG_CONFIG_HOME",
            folder.join("config").display().to_string(),
        ),
        ("ELECTRON_RUN_AS_NODE", "1".to_owned()),
        ("PARITY", folder.display().to_string()),
        ("SERVICE_URL", url.clone()),
    ];
    // Without the folder nothing asks the systemd of the machine.
    if let Some(answer) = spec["systemd_run"].as_str() {
        std::fs::create_dir(folder.join("bin")).unwrap();
        let program = folder.join("bin/systemd-run");
        let script = format!("#!/bin/sh\necho \"$*\" >>\"$PARITY/scopes\"\n{answer}\n");
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        process_env.push(("XDG_RUNTIME_DIR", folder.join("run").display().to_string()));
    }
    if let Some(pid) = spec["unit"].as_str() {
        process_env.push(("INVOCATION_ID", "made-up".to_owned()));
        let own = std::process::id().to_string();
        process_env.push(("SYSTEMD_EXEC_PID", pid.replace("own", &own)));
    }
    let clock = ManualClock::at(0);
    let factory = OpenCodeFactory::new(Host {
        env: talia_kernel::Env {
            clock: Arc::new(clock.clone()),
            uuids: Arc::new(CountingUuids::default()),
        },
        process_env: process_env
            .into_iter()
            .map(|(name, value)| (name.into(), value.into()))
            .collect(),
        home: folder.clone(),
        cwd: folder.clone(),
        state_dir: folder.clone(),
        attachments_dir: folder.clone(),
        mcp: Default::default(),
        continuations: Default::default(),
        scopes: Default::default(),
        background_compaction: Arc::new(|| false),
        snapshots: Want::absent(),
    });
    let configured = spec["configured"]
        .as_str()
        .unwrap_or("http://127.0.0.1:{port}")
        .replace("{port}", &port.to_string());
    let config = json!({"driver": "opencode", "enabled": true, "config": {
        "serverUrl": configured, "binaryPath": program,
    }});
    let id = ProviderInstanceId::try_from("opencode".to_owned()).unwrap();
    let status = factory.status(&id, &config).unwrap().unwrap();

    let log = Log::default();
    let written = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(move || written.clone())
        .finish();
    let logged = tracing::subscriber::set_default(subscriber);
    if spec["closed"] == true {
        factory.shut_down().await;
    }
    passing(&clock, status.after_update()).await;
    drop(logged);
    tokio::time::sleep(Duration::from_millis(100)).await;

    let started = starts(&folder);
    let registered = read(&registration);
    let record = read(&folder.join("state/opencode/service.json.pty-handoff"));
    let env = std::fs::read_to_string(folder.join("env")).unwrap_or_default();
    let env: std::collections::HashMap<&str, &str> = env
        .lines()
        .filter_map(|line| line.split_once('='))
        .collect();
    let env = (!started.is_empty()).then(|| {
        let handoff = env.get("OPENCODE_PTY_HANDOFF");
        let handoff: Option<Value> = handoff.map(|text| serde_json::from_str(text).unwrap());
        let state_home = Path::new(env["XDG_STATE_HOME"]);
        json!({
            "handoff": handoff,
            "from_config": env.get("FROM_CONFIG"),
            "state_home": state_home.strip_prefix(&folder).unwrap(),
            "electron": env.get("ELECTRON_RUN_AS_NODE"),
        })
    });
    let became = old.as_ref().map(|old| {
        if old.holder.is_some() {
            return if state(old.pid).starts_with('Z') {
                "ended, not reaped"
            } else {
                "alive"
            };
        }
        let ended = *old.ended.lock().unwrap_or_else(PoisonError::into_inner);
        match ended {
            Some(15) => "SIGTERM",
            Some(9) => "SIGKILL",
            _ => "alive",
        }
    });
    let posts = api.posts.lock().unwrap_or_else(PoisonError::into_inner);
    let mut seen = json!({
        "asked": *api.asked.lock().unwrap_or_else(PoisonError::into_inner),
        "posts": *posts,
        "old": became,
        "started": started.iter().map(|(pid, args)| {
            json!({ "args": args, "alive": !state(*pid).is_empty() })
        }).collect::<Vec<_>>(),
        "registered": registered.map(|info| {
            match &old {
                Some(old) if info["pid"] == old.pid => json!("the old one"),
                _ => info["version"].clone(),
            }
        }),
        "env": env,
        "record": record.map(|record| record["handoff"].clone()),
    });
    if let Ok(scopes) = std::fs::read_to_string(folder.join("scopes")) {
        let shown = folder.display().to_string();
        let scopes = scopes.lines().map(|line| line.replace(&shown, "FOLDER"));
        seen["scopes"] = scopes.collect();
    }

    for (pid, _) in &started {
        if !state(*pid).is_empty() {
            kill(*pid);
        }
    }
    if let Some(old) = old
        && old
            .ended
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_none()
    {
        kill(old.pid);
    }
    server.abort();
    let log = log.0.lock().unwrap_or_else(PoisonError::into_inner);
    (seen, String::from_utf8_lossy(&log).into_owned())
}

async fn case(name: &str) {
    let cases: Value = serde_json::from_str(include_str!("../fixtures/service2.json")).unwrap();
    let cases = cases.as_array().unwrap();
    let case = cases.iter().find(|case| case["name"] == name).unwrap();
    let (seen, log) = run(&case["spec"]).await;
    let mut expected = case["seen"].clone();
    let error = expected.as_object_mut().unwrap().remove("error").unwrap();
    assert_eq!(seen, expected, "{name}\n{log}");
    let failed = "Failed to replace the OpenCode service after an update.";
    match error.as_str() {
        None => assert!(!log.contains(failed), "{name}\n{log}"),
        Some(error) => {
            assert!(log.contains(failed), "{name}\n{log}");
            // The process id is the one thing that differs.
            for part in error.split("<pid>") {
                assert!(log.contains(part), "{name}: {part}\n{log}");
            }
        }
    }
}

macro_rules! cases {
    ($($test:ident => $name:literal,)*) => {
        $(
            #[tokio::test]
            async fn $test() {
                case($name).await;
            }
        )*
    };
}

cases! {
    an_outdated_service_is_replaced_and_keeps_its_terminals => "replaced",
    a_service_without_terminals_is_replaced => "kept-terminals-none",
    one_that_cannot_hand_over_and_ignores_sigterm_is_killed
        => "terminals-cannot-move-and-sigterm-ignored",
    an_opencode_1_leaves_it_alone => "program-is-1",
    another_configured_server_leaves_it_alone => "configured-elsewhere",
    a_current_service_is_left_alone => "already-current",
    a_registration_another_process_answers_for_is_left_alone => "another-process-answers",
    a_service_that_is_not_ready_is_left_alone => "not-ready",
    a_service_without_the_health_protocol_is_left_alone => "no-health-protocol",
    without_a_registration_nothing_is_started => "nothing-registered",
    a_service_that_does_not_stop_is_not_started_again => "stop-fails",
    a_start_that_fails_is_told => "start-fails",
    a_new_service_that_hangs_is_replaced => "new-service-hangs-once",
}

#[test]
fn every_case_is_run() {
    let cases: Value = serde_json::from_str(include_str!("../fixtures/service2.json")).unwrap();
    assert_eq!(cases.as_array().unwrap().len(), 13);
}

const MAKES: &str = "while [ \"$1\" != -- ]; do shift; done; shift; exec \"$@\"";
const MADE: &str = "--user --scope --quiet --collect --no-ask-password -- echo made";

/// talia's own, as upstream always has scopes: as a service of systemd talia
/// would take the new service along when it ends.
#[tokio::test]
async fn the_new_service_has_a_scope_of_its_own() {
    let (seen, log) = run(&json!({ "systemd_run": MAKES, "unit": "own" })).await;
    assert_eq!(seen["old"], "SIGTERM", "{log}");
    assert_eq!(seen["registered"], NEW, "{log}");
    assert_eq!(
        seen["started"],
        json!([{ "args": "serve --service", "alive": true }])
    );
    let scopes = seen["scopes"].as_array().unwrap();
    assert_eq!(scopes.len(), 2, "{scopes:?}");
    assert_eq!(scopes[0], MADE);
    let start = scopes[1].as_str().unwrap();
    assert!(
        start.contains("--unit=talia-opencode-service-")
            && start.ends_with(" -- FOLDER/opencode serve --service"),
        "{start}"
    );
}

#[tokio::test]
async fn a_service_that_would_end_with_talia_is_not_started() {
    let fails = json!({ "systemd_run": "exit 1", "unit": "own" });
    for spec in [&fails, &json!({ "unit": "own" })] {
        let (seen, log) = run(spec).await;
        assert_eq!(seen["old"], "alive", "{log}");
        assert_eq!(seen["posts"], json!([]));
        assert_eq!(seen["started"], json!([]));
        assert_eq!(seen["registered"], "the old one");
        assert!(log.contains("no scope of its own"), "{log}");
    }
    // What a unit's process started is not the unit's process.
    let (seen, log) = run(&json!({ "systemd_run": "exit 1", "unit": "own0" })).await;
    assert_eq!(seen["registered"], NEW, "{log}");
}

#[tokio::test]
async fn a_server_that_ends_replaces_nothing_any_more() {
    let (seen, log) = run(&json!({ "closed": true })).await;
    assert_eq!(seen["old"], "alive", "{log}");
    assert_eq!(seen["posts"], json!([]));
    assert_eq!(seen["started"], json!([]));
}
