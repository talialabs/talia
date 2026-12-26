//! `talia app` beside what upstream's `t3 app` did against the same fake
//! desktop app (`tests/oracle/app.mjs`). Every socket is below a temporary
//! folder that stands for `TMPDIR`.

use std::os::unix::fs::PermissionsExt as _;
use std::os::unix::net::UnixListener as Stale;
use std::sync::{Arc, Mutex};

use serde_json::Value;
use talia_prims::{ManualClock, SystemRandom, Uuids};
use tokio::io::{AsyncBufReadExt as _, BufReader};
use tokio::net::UnixListener;
use tokio::task::JoinHandle;

use super::*;
use crate::change::LocalError;
use crate::commands;
use crate::spec::Read;

fn recorded() -> Value {
    serde_json::from_str(include_str!("../../tests/fixtures/app.json")).unwrap()
}

/// `$x60000$` for that many `x`.
fn long(text: &str) -> String {
    let runs = regex::Regex::new(r"\$x(\d+)\$").unwrap();
    runs.replace_all(text, |found: &regex::Captures<'_>| {
        "x".repeat(found[1].parse().unwrap())
    })
    .into_owned()
}

/// A fake desktop app: what it writes back to a request, and whether it keeps
/// the connection open afterwards.
fn listen(
    address: &Address,
    said: String,
    keep: bool,
    seen: Arc<Mutex<Vec<String>>>,
) -> JoinHandle<()> {
    let listener = UnixListener::bind(&address.socket).unwrap();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let (read, mut write) = stream.into_split();
            let mut line = String::new();
            BufReader::new(read).read_line(&mut line).await.unwrap();
            let request: Value = serde_json::from_str(&line).unwrap();
            let id = request["requestId"].as_str().unwrap();
            seen.lock().unwrap().push(line.replace(id, "$ID"));
            // The command hangs up on a reply it will not read to the end.
            let _ = write.write_all(said.replace("$ID", id).as_bytes()).await;
            if keep {
                std::future::pending::<()>().await;
            }
        }
    })
}

/// A home, a `TMPDIR`, a project and a data folder, short enough in `/tmp` for
/// the sockets to stay below it.
struct Machine {
    _folder: tempfile::TempDir,
    root: PathBuf,
}

impl Machine {
    fn new() -> Self {
        let folder = tempfile::Builder::new()
            .prefix("ta")
            .tempdir_in("/tmp")
            .unwrap();
        let root = folder.path().canonicalize().unwrap();
        for name in ["home", "tmp", "project"] {
            std::fs::create_dir(root.join(name)).unwrap();
        }
        Self {
            _folder: folder,
            root,
        }
    }

    fn base(&self, named: bool) -> PathBuf {
        if named {
            self.root.join("base")
        } else {
            self.root.join("home/.talia")
        }
    }

    fn address(&self, platform: Platform, named: bool, state: &str) -> Address {
        let state = self.base(named).join(state);
        let found = address(
            "talia",
            state.to_str().unwrap(),
            platform,
            &self.root.join("tmp"),
            rustix::process::getuid().as_raw(),
        );
        // Never the folder in the real /tmp.
        assert!(found.socket.starts_with(&self.root), "{found:?}");
        found
    }

    fn make_folder(address: &Address, mode: u32) {
        std::fs::create_dir(&address.directory).unwrap();
        std::fs::set_permissions(&address.directory, std::fs::Permissions::from_mode(mode))
            .unwrap();
    }

    fn around(&self) -> Around {
        let clock: Arc<ManualClock> = Arc::new(ManualClock::at(0));
        let default = self.base(false);
        Around {
            cwd: self.root.join("project"),
            home: Some(self.root.join("home")),
            env: talia_kernel::Env {
                clock: clock.clone(),
                uuids: Arc::new(Uuids::new(Arc::new(SystemRandom), clock)),
            },
            random: Arc::new(SystemRandom),
            data_dir: Box::new(move |named| {
                Ok(named.map_or_else(|| default.clone(), PathBuf::from))
            }),
            address: Box::new(|_, _, _| String::new()),
            names: Box::new(|text, _| text.to_owned()),
            thread: None,
            local: Box::new(|_| Box::pin(async { Err(LocalError::Failed(String::new())) })),
            data: Box::new(|_| Box::pin(async { Err(LocalError::Failed(String::new())) })),
        }
    }

    /// Runs `talia app <args>`: the exit code, stdout and stderr.
    async fn app(
        &self,
        platform: Platform,
        args: &[String],
        named: bool,
        more: &[(String, String)],
    ) -> (u8, String, String) {
        let mut variables = Variables::from([("TMPDIR".into(), self.root.join("tmp").into())]);
        variables.extend(more.iter().map(|(name, value)| (name.into(), value.into())));
        let mut words = vec!["app".to_owned()];
        words.extend_from_slice(args);
        if named {
            words.extend([
                "--base-dir".to_owned(),
                self.base(true).display().to_string(),
            ]);
        }
        let Read::Run(line) = crate::spec::read("talia", &commands::ROOT, &words) else {
            panic!("{words:?}");
        };
        match open(&line, &self.around(), &variables, Ok(platform)).await {
            Ok(said) => (0, self.normalize(&format!("{said}\n")), String::new()),
            Err(Failure { message, code }) => {
                (code, String::new(), self.normalize(&format!("{message}\n")))
            }
        }
    }

    fn normalize(&self, text: &str) -> String {
        text.replace(self.root.to_str().unwrap(), "<TOP>")
    }
}

/// talia's words for upstream's, and no names of sockets, which differ.
fn ours(text: &str) -> String {
    let text = text.replace("T3 Code", "talia").replace("`t3 ", "`talia ");
    // Node ends what it prints of an error with a brace.
    let text = text.strip_suffix("}\n").unwrap_or(&text);
    unnamed(text)
}

fn unnamed(text: &str) -> String {
    let sockets = regex::Regex::new(r"(t3code|talia)-\d+(/[0-9a-f]{24}\.sock)?").unwrap();
    sockets.replace_all(text, "<socket>").into_owned()
}

/// Runs one recorded case and compares.
async fn replay(run: &Value) {
    let name = run["name"].as_str().unwrap();
    let machine = Machine::new();
    let named = run["named"].as_bool() != Some(false);
    let address = |state: &str| machine.address(Platform::Linux, named, state);
    let installed = address("userdata");
    let listeners: Vec<&str> = run["listen"]
        .as_array()
        .unwrap()
        .iter()
        .map(|state| state.as_str().unwrap())
        .collect();
    let folder = run["directory"].as_str();
    if !listeners.is_empty() || folder.is_some() {
        if folder == Some("link") {
            let elsewhere = machine.root.join("elsewhere");
            std::fs::create_dir(&elsewhere).unwrap();
            std::os::unix::fs::symlink(&elsewhere, &installed.directory).unwrap();
        } else {
            let mode = if folder == Some("open") { 0o750 } else { 0o700 };
            Machine::make_folder(&installed, mode);
        }
    }
    match folder {
        Some("file") => std::fs::write(&installed.socket, "").unwrap(),
        // A listener that has gone leaves its socket.
        Some("stale") => drop(Stale::bind(&installed.socket).unwrap()),
        _ => {}
    }
    let said = run["reply"][0].as_str().map_or_else(
        || {
            "{\"version\":1,\"requestId\":\"$ID\",\"ok\":true,\"projectId\":\"p\",\"threadId\":\"t\"}\n"
                .to_owned()
        },
        long,
    );
    let keep = run["reply"][1] == "open";
    let mut received = Vec::new();
    let mut apps = Vec::new();
    for state in &listeners {
        let seen = Arc::new(Mutex::new(Vec::new()));
        apps.push(listen(&address(state), said.clone(), keep, seen.clone()));
        received.push((*state, seen));
    }
    let args: Vec<String> = run["args"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|word| word.as_str().unwrap().to_owned())
        .collect();
    let more: Vec<(String, String)> = run["env"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, value)| (key.clone(), value.as_str().unwrap().to_owned()))
        .collect();
    let (code, stdout, stderr) = machine.app(Platform::Linux, &args, named, &more).await;
    apps.iter().for_each(JoinHandle::abort);
    assert_eq!(
        u64::from(code),
        run["code"].as_u64().unwrap(),
        "{name}: {stderr}"
    );
    assert_eq!(stdout, ours(run["stdout"].as_str().unwrap()), "{name}");
    assert_eq!(
        unnamed(&stderr),
        ours(run["stderr"].as_str().unwrap()),
        "{name}"
    );
    let received: Vec<(String, String)> = received
        .iter()
        .flat_map(|(state, seen)| {
            let seen = seen.lock().unwrap();
            let sent: Vec<_> = seen
                .iter()
                .map(|line| ((*state).to_owned(), machine.normalize(line)))
                .collect();
            sent
        })
        .collect();
    let expected: Vec<(String, String)> = run["received"]
        .as_array()
        .unwrap()
        .iter()
        .map(|sent| {
            (
                sent["name"].as_str().unwrap().to_owned(),
                sent["request"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(received, expected, "{name}");
}

#[tokio::test]
async fn it_says_and_sends_what_upstream_does() {
    let runs = recorded()["runs"].clone();
    let runs = runs.as_array().unwrap();
    assert_eq!(runs.len(), 52);
    let elsewhere = |name: &Value| cfg!(target_os = "macos") && name == "not a socket";
    for run in runs
        .iter()
        .filter(|run| run["name"] != "silent" && !elsewhere(&run["name"]))
    {
        replay(run).await;
    }
}

// The clock is paused, so the 17 seconds are not waited for.
#[tokio::test(start_paused = true)]
async fn an_app_that_says_nothing_is_given_up_on() {
    let runs = recorded()["runs"].clone();
    let runs = runs.as_array().unwrap();
    let silent = runs.iter().find(|run| run["name"] == "silent").unwrap();
    let started = tokio::time::Instant::now();
    replay(silent).await;
    assert_eq!(started.elapsed().as_secs(), 17);
}

#[tokio::test(start_paused = true)]
async fn on_macos_a_socket_that_is_coming_back_is_waited_for() {
    let machine = Machine::new();
    let installed = machine.address(Platform::Darwin, false, "userdata");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let (late, heard) = (
        machine.address(Platform::Darwin, false, "userdata"),
        seen.clone(),
    );
    let app = tokio::spawn(async move {
        // Neither the folder nor the socket is there at first.
        tokio::time::sleep(Duration::from_millis(500)).await;
        Machine::make_folder(&late, 0o700);
        let said = "{\"version\":1,\"requestId\":\"$ID\",\"ok\":true,\"projectId\":\"p\",\"threadId\":\"t\"}\n";
        listen(&late, said.to_owned(), false, heard).await.unwrap();
    });
    let (code, _, stderr) = machine.app(Platform::Darwin, &[], false, &[]).await;
    assert_eq!(code, 0, "{stderr}");
    assert!(seen.lock().unwrap()[0].contains("\"platform\":\"darwin\""));
    assert!(installed.socket.exists());
    app.abort();
}

#[tokio::test(start_paused = true)]
async fn on_macos_the_development_app_is_asked_only_after_the_waiting() {
    let machine = Machine::new();
    let development = machine.address(Platform::Darwin, false, "dev");
    Machine::make_folder(&development, 0o700);
    let seen = Arc::new(Mutex::new(Vec::new()));
    // A reply that closes at once: the request is not sent again.
    let app = listen(&development, String::new(), false, seen.clone());
    let started = tokio::time::Instant::now();
    let (code, _, stderr) = machine.app(Platform::Darwin, &[], false, &[]).await;
    assert_eq!(code, 1);
    assert!(
        stderr.ends_with("The desktop app closed the connection.\n"),
        "{stderr}"
    );
    assert_eq!(started.elapsed().as_millis(), 1200);
    assert_eq!(seen.lock().unwrap().len(), 1);
    app.abort();
}

// The folder's check cannot see another user's process behind the path, so the
// connection is asked. Ours stands in for it: we say we are someone else.
#[tokio::test]
async fn another_users_process_is_told_nothing() {
    let machine = Machine::new();
    let installed = machine.address(Platform::Linux, false, "userdata");
    Machine::make_folder(&installed, 0o700);
    let listener = UnixListener::bind(&installed.socket).unwrap();
    let heard = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut heard = Vec::new();
        stream.read_to_end(&mut heard).await.unwrap();
        heard
    });
    let another = rustix::process::getuid().as_raw() + 1;
    let asked = exchange(&installed.socket, another, "a line\n", "id").await;
    let Err(Unanswered::Failed(why)) = asked else {
        panic!("it was answered");
    };
    assert_eq!(why, NOT_PRIVATE);
    assert_eq!(heard.await.unwrap(), b"");
}

#[test]
fn the_socket_is_where_upstreams_function_puts_it_under_talias_name() {
    let cases = recorded()["addresses"].clone();
    let cases = cases.as_array().unwrap();
    assert_eq!(cases.len(), 126);
    for case in cases {
        let platform = match case["platform"].as_str().unwrap() {
            "linux" => Platform::Linux,
            "darwin" => Platform::Darwin,
            other => panic!("{other}"),
        };
        // With upstream's name, so that the longest paths fall where its do.
        let found = address(
            "t3code",
            case["stateDir"].as_str().unwrap(),
            platform,
            Path::new(case["tempDir"].as_str().unwrap()),
            u32::try_from(case["userId"].as_u64().unwrap()).unwrap(),
        );
        assert_eq!(found.socket.to_str(), case["address"].as_str(), "{case}");
        assert_eq!(
            found.directory.to_str(),
            case["directory"].as_str(),
            "{case}"
        );
    }
    let ours = address(
        NAME,
        "/home/u/.talia/userdata",
        Platform::Linux,
        Path::new("/tmp"),
        7,
    );
    assert_eq!(ours.directory, Path::new("/tmp/talia-7"));
}

#[test]
fn the_temporary_folder_is_nodes() {
    let variables = |pairs: &[(&str, &str)]| -> Variables {
        pairs
            .iter()
            .map(|(name, value)| ((*name).into(), (*value).into()))
            .collect()
    };
    assert_eq!(temp_dir(&variables(&[])), Path::new("/tmp"));
    assert_eq!(
        temp_dir(&variables(&[("TMPDIR", ""), ("TEMP", "/c"), ("TMP", "/b")])),
        Path::new("/b")
    );
}
