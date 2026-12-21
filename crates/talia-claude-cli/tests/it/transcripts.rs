//! Reading and forking transcripts, against what the Agent SDK made of the
//! same files (`tests/oracle/transcripts.mjs`).

use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;
use talia_claude_cli::{Env, ForkOptions, Ids, TranscriptState, Transcripts, process_env};
use talia_prims::ManualClock;

const FIXTURE: &str = include_str!("../fixtures/transcripts.json");

/// Session and message ids the fixture's source files use.
const SOURCE_IDS: &str = "00000000-0000-4000-8000-";
/// Timestamps the fixture's source files use.
const SOURCE_TIME: &str = "2026-01-01T00:";

/// The recorded files, laid out again in a folder of this test's own.
struct World {
    fixture: Value,
    /// Held for its removal.
    _temp: tempfile::TempDir,
    work: String,
    /// The folder names, by their tokens.
    folders: Vec<(String, String)>,
}

fn string(value: &Value) -> &str {
    value.as_str().expect("a string")
}

fn list(value: &Value) -> &[Value] {
    value.as_array().expect("a list")
}

/// A directory's project folder name, as `tests/oracle` computes it.
fn folder_name(directory: &str, suffix: Option<&str>) -> String {
    let name: String = directory
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    if let Some(suffix) = suffix {
        return format!("{}-{suffix}", &name[..200]);
    }
    if name.len() <= 200 {
        return name;
    }
    let mut hash = directory
        .encode_utf16()
        .fold(0i32, |hash, unit| {
            hash.wrapping_mul(31).wrapping_add(i32::from(unit))
        })
        .unsigned_abs();
    let mut digits = String::new();
    while hash > 0 {
        digits.insert(0, char::from_digit(hash % 36, 36).expect("a digit"));
        hash /= 36;
    }
    format!("{}-{digits}", &name[..200])
}

fn git(directory: &Path, home: &str, args: &[&str]) {
    let status = Command::new("git")
        .args(args)
        .current_dir(directory)
        .env("HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .expect("git runs")
        .status;
    assert!(status.success(), "git {args:?}");
}

impl World {
    fn new() -> Self {
        let fixture: Value = serde_json::from_str(FIXTURE).expect("the fixture");
        let temp = tempfile::tempdir().expect("a folder");
        let root = fs::canonicalize(temp.path()).expect("the folder");
        let work = root.to_str().expect("UTF-8").to_owned();
        let folders = list(&fixture["folders"])
            .iter()
            .map(|folder| {
                let directory = format!("{work}/{}", string(&folder["directory"]));
                let name = folder_name(&directory, folder["suffix"].as_str());
                (string(&folder["token"]).to_owned(), name)
            })
            .collect();
        let world = Self {
            fixture,
            _temp: temp,
            work,
            folders,
        };
        world.lay_out();
        world
    }

    fn fill(&self, text: &str) -> String {
        let mut text = text
            .replace("{WORK.}", &self.work.replace('/', "."))
            .replace("{WORK}", &self.work);
        for (token, name) in &self.folders {
            text = text.replace(token, name);
        }
        text
    }

    fn path(&self, relative: &str) -> PathBuf {
        Path::new(&self.work).join(self.fill(relative))
    }

    fn lay_out(&self) {
        for case in list(&self.fixture["cases"]) {
            if let Some(dir) = case["dir"].as_str() {
                fs::create_dir_all(self.fill(dir)).expect("a case's folder");
            }
        }
        for folder in list(&self.fixture["folders"]) {
            let directory = self.path(string(&folder["directory"]));
            fs::create_dir_all(directory).expect("a project");
        }
        self.lay_out_worktree();
        for file in list(&self.fixture["files"]) {
            let mut content = String::new();
            for part in list(&file["content"]) {
                match part.as_str() {
                    Some(text) => content.push_str(&self.fill(text)),
                    None => {
                        let times = part["times"].as_u64().expect("a count");
                        let times = usize::try_from(times).expect("a small count");
                        content.push_str(&string(&part["repeat"]).repeat(times));
                    }
                }
            }
            let path = self.path(string(&file["path"]));
            fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
            fs::write(path, content).expect("a file");
        }
        for link in list(&self.fixture["links"]) {
            let target = self.path(string(&link["target"]));
            fs::create_dir_all(&target).expect("a target");
            symlink(target, self.path(string(&link["path"]))).expect("a link");
        }
    }

    /// A repository with a second checkout, for the case that finds its
    /// session through `git worktree list`.
    fn lay_out_worktree(&self) {
        let main = self.path("projects-cwd/repo");
        let linked = self.path("projects-cwd/repo-linked");
        let _ = fs::remove_dir_all(&linked);
        fs::create_dir_all(&main).expect("a repository");
        git(&main, &self.work, &["init", "-q"]);
        git(
            &main,
            &self.work,
            &["commit", "-q", "--allow-empty", "-m", "one"],
        );
        let linked = linked.to_str().expect("UTF-8");
        git(
            &main,
            &self.work,
            &["worktree", "add", "-q", "--detach", linked],
        );
    }

    fn env(&self, case: &Value) -> Env {
        let mut env: Env = process_env()
            .into_iter()
            .filter(|(name, _)| name == "PATH")
            .collect();
        let mut set = |name: &str, value: String| {
            env.insert(name.into(), value.into());
        };
        set("HOME", format!("{}/home", self.work));
        set("CLAUDE_CONFIG_DIR", format!("{}/config", self.work));
        if let Some(case) = case["env"].as_object() {
            for (name, value) in case {
                set(name, self.fill(string(value)));
            }
        }
        env
    }

    fn cases(&self, kind: &'static str) -> impl Iterator<Item = &Value> {
        list(&self.fixture["cases"])
            .iter()
            .filter(move |case| case["kind"] == kind)
    }

    fn dir(&self, case: &Value) -> Option<PathBuf> {
        case["dir"]
            .as_str()
            .map(|dir| PathBuf::from(self.fill(dir)))
    }

    /// A recorded value with this run's paths.
    fn expected(&self, value: &Value) -> Value {
        let text = serde_json::to_string(value).expect("JSON");
        serde_json::from_str(&self.fill(&text)).expect("JSON")
    }
}

#[tokio::test]
async fn session_messages_are_the_sdks() {
    let world = World::new();
    let mut failed = Vec::new();
    for case in world.cases("session") {
        let store = Transcripts::new(world.env(case));
        let got = store
            .session_messages(string(&case["sessionId"]), world.dir(case).as_deref())
            .await;
        let expected = world.expected(&case["messages"]);
        if Value::Array(got.clone()) != expected {
            let name = string(&case["name"]);
            failed.push(format!(
                "{name}:\n  sdk  {}\n  ours {}",
                short(&expected),
                short(&Value::Array(got))
            ));
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}

fn short(value: &Value) -> String {
    let mut text = value.to_string();
    let mut run = 0;
    let mut last = ' ';
    text.retain(|c| {
        run = if c == last { run + 1 } else { 0 };
        last = c;
        run < 20
    });
    text.chars().take(3000).collect()
}

#[tokio::test]
async fn subagent_messages_are_the_sdks() {
    let world = World::new();
    for case in world.cases("subagent") {
        let store = Transcripts::new(world.env(case));
        let limit = case["limit"]
            .as_u64()
            .map(|limit| usize::try_from(limit).expect("a small limit"));
        let got = store
            .subagent_messages(
                string(&case["sessionId"]),
                string(&case["agentId"]),
                world.dir(case).as_deref(),
                limit,
            )
            .await;
        assert_eq!(
            Value::Array(got),
            world.expected(&case["messages"]),
            "{}",
            case["name"]
        );
    }
}

/// Ids that cannot be taken for the source files' own.
#[derive(Default)]
struct ForkIds(AtomicU64);

impl Ids for ForkIds {
    fn request_id(&self) -> String {
        unreachable!("a fork sends nothing")
    }

    fn uuid(&self) -> String {
        let next = self.0.fetch_add(1, Ordering::Relaxed);
        format!("ffffffff-0000-4000-8000-{next:012}")
    }
}

fn is_uuid_at(text: &[u8]) -> bool {
    text.len() >= 36
        && text[..36].iter().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => *byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        })
}

/// Fresh ids become their order of appearance and the fork's time a word, so
/// that two forks of one file read the same.
#[derive(Default)]
struct Normal {
    ids: HashMap<String, usize>,
}

impl Normal {
    fn text(&mut self, text: &str) -> String {
        let bytes = text.as_bytes();
        let mut out = String::new();
        let mut from = 0;
        let mut at = 0;
        while at < bytes.len() {
            if is_uuid_at(&bytes[at..]) {
                let id = &text[at..at + 36];
                if !id.starts_with(SOURCE_IDS) {
                    let next = self.ids.len();
                    let number = *self.ids.entry(id.to_owned()).or_insert(next);
                    out.push_str(&text[from..at]);
                    out.push_str(&format!("{{id{number}}}"));
                    from = at + 36;
                }
                at += 36;
                continue;
            }
            // `2026-12-21T10:00:00.000Z`
            if bytes.len() >= at + 24
                && &bytes[at..at + 2] == b"20"
                && bytes[at + 10] == b'T'
                && bytes[at + 23] == b'Z'
                && bytes[at + 19] == b'.'
                && !bytes[at..].starts_with(SOURCE_TIME.as_bytes())
            {
                out.push_str(&text[from..at]);
                out.push_str("{now}");
                at += 24;
                from = at;
                continue;
            }
            at += 1;
        }
        out.push_str(&text[from..]);
        out
    }
}

#[tokio::test]
async fn forks_are_the_sdks() {
    let world = World::new();
    for case in world.cases("fork") {
        let name = string(&case["name"]);
        let store = Transcripts::new(world.env(case));
        let dir = world.dir(case);
        let options = ForkOptions {
            dir: dir.clone(),
            up_to_message_id: case["options"]["upToMessageId"].as_str().map(str::to_owned),
            title: case["options"]["title"].as_str().map(|t| world.fill(t)),
        };
        let forked = store
            .fork_session(
                string(&case["sessionId"]),
                options,
                Arc::new(ForkIds::default()),
                Arc::new(ManualClock::at(1_900_000_000_000)),
            )
            .await;
        let forked = match (forked, case["error"].as_str()) {
            (Ok(forked), None) => forked,
            (Err(error), Some(expected)) => {
                assert_eq!(error.to_string(), world.fill(expected), "{name}");
                continue;
            }
            (got, expected) => panic!("{name}: {got:?}, the SDK: {expected:?}"),
        };
        let file = world
            .path(string(&case["folder"]))
            .join(format!("{forked}.jsonl"));
        let written = fs::read_to_string(&file).expect(name);
        let expected = world.fill(string(&case["written"]));
        assert_eq!(
            Normal::default().text(&written),
            Normal::default().text(&expected),
            "{name}"
        );
        let mode = fs::metadata(&file).expect(name).permissions().mode() & 0o777;
        assert_eq!(Some(u64::from(mode)), case["mode"].as_u64(), "{name}");

        let messages = store.session_messages(&forked, dir.as_deref()).await;
        let expected = world.expected(&case["messages"]).to_string();
        assert_eq!(
            Normal::default().text(&Value::Array(messages).to_string()),
            Normal::default().text(&expected),
            "{name}: the copy read back"
        );
        // Later cases see the files as they were.
        fs::remove_file(file).expect(name);
    }
}

#[tokio::test]
async fn state_says_whether_claude_may_resume() {
    let temp = tempfile::tempdir().expect("a folder");
    let project = temp.path().join("config/projects/-p");
    fs::create_dir_all(&project).expect("a project");
    let write = |id: &str, content: &str| {
        fs::write(project.join(format!("{id}.jsonl")), content).expect("a file");
    };
    write("talked", "{\"type\":\"summary\"}\n{\"type\":\"user\"}\n");
    write("answered", "not JSON\n{\"type\":\"assistant\"}");
    write("silent", "{\"type\":\"system\"}\n");
    write("empty", "");
    fs::create_dir(project.join("folder.jsonl")).expect("a folder");

    // A relative directory is read against the session's, after trimming.
    let env = Env::from([("CLAUDE_CONFIG_DIR".into(), " config ".into())]);
    let store = Transcripts::new(env);
    for (id, expected) in [
        ("talked", TranscriptState::Conversation),
        ("answered", TranscriptState::Conversation),
        ("silent", TranscriptState::Empty),
        ("empty", TranscriptState::Empty),
        ("folder", TranscriptState::Unreadable),
        ("absent", TranscriptState::Missing),
    ] {
        let got = store.state(id, temp.path()).await.expect(id);
        assert_eq!(got, expected, "{id}");
    }

    let env = Env::from([("HOME".into(), temp.path().join("nobody").into())]);
    let got = Transcripts::new(env).state("talked", temp.path()).await;
    assert_eq!(got.expect("no projects"), TranscriptState::Missing);
}
