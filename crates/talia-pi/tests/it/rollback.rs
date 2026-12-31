//! What a rollback leaves when Pi does not go along: upstream's cases
//! (`rollback.test.ts`) against a scripted `pi` over session files.

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use talia_kernel::{DriverFactory as _, Env};
use talia_model::*;
use talia_pi::{Host, PiFactory};
use talia_prims::uuid::Uuids;
use talia_prims::{ManualClock, SystemRandom};
use talia_provider::{
    AdapterError, AdapterEvent, EnsureThread, OpenSession, ReportedEvents, RollbackTarget,
    RollbackThread, RuntimePolicy, SessionRuntime, ThreadSnapshot,
};
use tempfile::TempDir;

/// Answers as Pi does over the session files beside it. A file `switch` or
/// `fork` says how that command goes: `cancel` for an extension's veto, `hang`
/// for no answer.
const PI: &str = r#"#!/bin/sh
dir=${0%/*}
mine=
prev=
for arg; do
  if [ "$prev" = --fork ]; then mine="$dir/moved-here.jsonl"; cp "$arg" "$mine"; fi
  prev=$arg
done
field() { printf '%s' "$line" | sed -n "s/.*\"$1\":\"\([^\"]*\)\".*/\1/p"; }
answer() { printf '{"type":"response","command":"%s","id":"%s","success":true,"data":%s}\n' "$type" "$id" "$1"; }
refuse() { printf '{"type":"response","command":"%s","id":"%s","success":false,"error":"%s"}\n' "$type" "$id" "$1"; }
said() { printf '{"type":"extension_ui_request","id":"said","method":"setStatus","statusKey":"%s","statusText":"1"}\n' "$1"; }
how() { cat "$dir/$1" 2>/dev/null; }
while IFS= read -r line; do
  type=$(field type)
  id=$(field id)
  live=${mine:-$(cat "$dir/live")}
  case $type in
  get_state) answer "{\"sessionFile\":\"$live\",\"isStreaming\":false,\"isCompacting\":false,\"pendingMessageCount\":0}" ;;
  get_available_models) answer '{"models":[]}' ;;
  get_messages) answer '{"messages":[]}' ;;
  get_entries)
    entries=$(sed 1d "$live" | paste -sd, -)
    leaf=$(sed 1d "$live" | tail -n 1 | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
    if [ -n "$leaf" ]; then leaf="\"$leaf\""; else leaf=null; fi
    answer "{\"entries\":[$entries],\"leafId\":$leaf}" ;;
  switch_session)
    path=$(field sessionPath)
    echo "switch_session ${path##*/}" >>"$dir/asked"
    case $(how switch) in
    cancel) answer '{"cancelled":true}' ;;
    hang) printf '%s' "$path" >"$dir/live"; said hung ;;
    *) printf '%s' "$path" >"$dir/live"; answer '{"cancelled":false}' ;;
    esac ;;
  fork)
    entry=$(field entryId)
    echo "fork ${live##*/} $entry" >>"$dir/asked"
    case $(how fork) in
    cancel) answer '{"cancelled":true}' ;;
    hang) said hung ;;
    *)
      if grep -q "\"id\":\"$entry\"" "$live"; then
        sed "/\"id\":\"$entry\"/,\$d" "$live" >"$dir/forked.jsonl"
        printf '%s' "$dir/forked.jsonl" >"$dir/live"
        answer '{"cancelled":false}'
      else refuse "Invalid entry ID for forking"; fi ;;
    esac ;;
  *) answer '{}' ;;
  esac
done
"#;

fn read<T: serde::de::DeserializeOwned>(value: Value) -> T {
    talia_contracts::stored::as_written(|| serde_json::from_value(value)).unwrap()
}

fn iso(seconds: i64) -> String {
    format!("1970-01-01T00:{:02}:{:02}.000Z", seconds / 60, seconds % 60)
}

fn message(id: &str, parent: Option<&str>, role: &str, seconds: i64) -> String {
    json!({
        "type": "message", "id": id, "parentId": parent, "timestamp": iso(seconds),
        "message": { "role": role, "content": [] },
    })
    .to_string()
}

/// A turn as it is stored: `entry` is its prompt in the tree, `None` for one
/// that was not read from there, and `file` its session, if that was recorded.
struct Stored<'a> {
    entry: Option<&'a str>,
    file: Option<&'a str>,
}

struct Pi {
    dir: TempDir,
    clock: ManualClock,
    runtime: Arc<dyn SessionRuntime>,
    events: ReportedEvents,
    thread: ProviderThread,
    policy: RuntimePolicy,
    /// What the files held before the rollback.
    before: Vec<(PathBuf, String)>,
}

impl Pi {
    /// A session on `current.jsonl`, which holds `current`, beside `old.jsonl`.
    async fn open(current: &[String], old: &[String]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let program = root.join("pi");
        fs::write(&program, PI).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        let header = json!({ "type": "session", "version": 3, "cwd": root }).to_string();
        let mut before = Vec::new();
        for (name, entries) in [("current.jsonl", current), ("old.jsonl", old)] {
            let mut text = format!("{header}\n");
            for entry in entries {
                text.push_str(entry);
                text.push('\n');
            }
            fs::write(root.join(name), &text).unwrap();
            before.push((root.join(name), text));
        }
        let live = root.join("current.jsonl");
        fs::write(root.join("live"), live.to_str().unwrap()).unwrap();

        let clock = ManualClock::default();
        let factory = PiFactory::new(Host {
            env: Env {
                clock: Arc::new(clock.clone()),
                // Pi's processes are told apart, and swept, by these ids:
                // counted ones would be the same in every test.
                uuids: Arc::new(Uuids::new(Arc::new(SystemRandom), Arc::new(clock.clone()))),
            },
            process_env: [("PATH".into(), "/usr/bin:/bin".into())].into(),
            home: root.clone(),
            cwd: root.clone(),
            state_dir: root.join("state"),
            attachments_dir: root.join("attachments"),
            mcp: Arc::default(),
            settings: None,
            continuations: Arc::default(),
            scopes: Default::default(),
        });
        let config = json!({ "enabled": true, "config": { "binaryPath": program } });
        let instance: ProviderInstanceId = read(json!("pi"));
        let adapter = factory.adapter(&instance, &config).unwrap();
        let selection: ModelSelection = read(json!({ "instanceId": "pi", "model": "default" }));
        let policy = RuntimePolicy {
            runtime_mode: read(json!("full-access")),
            interaction_mode: ProviderInteractionMode::Default,
            cwd: Some(root.to_str().unwrap().to_owned()),
            approval_policy: None,
            sandbox_policy: None,
            max_runtime_mode: None,
            workspace: None,
            environment: Default::default(),
        };
        let opened = adapter
            .open_session(OpenSession {
                thread_id: read(json!("thread-1")),
                provider_session_id: read(json!("session-1")),
                model_selection: selection.clone(),
                runtime_policy: policy.clone(),
                allow_prompt_suggestions: false,
                background_compaction: false,
                resume_from: None,
                initial_native_thread_id: None,
                item_identity_v2: true,
            })
            .await
            .unwrap();
        let thread = opened
            .runtime
            .ensure_thread(EnsureThread {
                thread_id: read(json!("thread-1")),
                title: None,
                model_selection: selection,
                runtime_policy: policy.clone(),
                provider_session_id: Some(read(json!("session-1"))),
                existing: None,
                force_new: false,
            })
            .await
            .unwrap();
        Self {
            dir,
            clock,
            runtime: opened.runtime,
            events: opened.events,
            thread,
            policy,
            before,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().canonicalize().unwrap().join(name)
    }

    fn set(&self, command: &str, how: &str) {
        fs::write(self.path(command), how).unwrap();
    }

    /// The session changes Pi was asked for.
    fn asked(&self) -> Vec<String> {
        let asked = fs::read_to_string(self.path("asked")).unwrap_or_default();
        asked.lines().map(str::to_owned).collect()
    }

    /// The rollback to the end of turn `target`, counted from 1.
    fn request(&self, turns: &[Stored<'_>], target: usize) -> RollbackThread {
        let turns: Vec<ProviderTurn> = turns
            .iter()
            .enumerate()
            .map(|(at, turn)| {
                let ordinal = i64::try_from(at).unwrap() + 1;
                let strength = if turn.entry.is_some() { "strong" } else { "weak" };
                let mut record = json!({
                    "id": format!("turn-{ordinal}"),
                    "providerThreadId": self.thread.id,
                    "nodeId": format!("node-{ordinal}"),
                    "runAttemptId": null,
                    "nativeTurnRef": {
                        "driver": "pi",
                        "nativeId": turn.entry.unwrap_or("uncaptured"),
                        "strength": strength,
                    },
                    "ordinal": ordinal,
                    "status": "completed",
                    "startedAt": iso(ordinal * 20 - 10),
                    "completedAt": iso(ordinal * 20),
                });
                if let Some(file) = turn.file {
                    record["nativeThreadRef"] =
                        json!({ "driver": "pi", "nativeId": self.path(file), "strength": "strong" });
                }
                read(record)
            })
            .collect();
        RollbackThread {
            provider_thread: self.thread.clone(),
            target: RollbackTarget::Turn {
                checkpoint: read(json!("checkpoint")),
                run_ordinal: i64::try_from(target).unwrap(),
                turn: Box::new(turns[target - 1].clone()),
                message: None,
            },
            turns,
        }
    }

    /// Runs the rollback, moving the clock past every time limit once Pi says
    /// it will not answer.
    #[expect(clippy::result_large_err, reason = "it is the runtime's own error")]
    async fn roll_back(
        &mut self,
        input: RollbackThread,
        hangs: bool,
    ) -> Result<ThreadSnapshot, AdapterError> {
        let runtime = Arc::clone(&self.runtime);
        let rolling = tokio::spawn(async move { runtime.rollback_thread(input).await });
        if hangs {
            loop {
                let event = self.events.recv().await.unwrap().unwrap();
                if let AdapterEvent::SessionUpdated(session) = event
                    && json!(session).to_string().contains("hung")
                {
                    break;
                }
            }
            self.clock.advance(Duration::from_secs(61)).await;
        }
        self.until_done(rolling).await
    }

    /// Waits for `work`, moving the clock: a Pi is given time to leave.
    async fn until_done<T>(&self, work: tokio::task::JoinHandle<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(30);
        while !work.is_finished() {
            assert!(Instant::now() < deadline, "it does not end");
            self.clock.advance(Duration::from_millis(20)).await;
        }
        work.await.unwrap()
    }

    /// Reads the session's events to their end.
    async fn ends(&mut self) -> Vec<AdapterEvent> {
        let deadline = Instant::now() + Duration::from_secs(30);
        let mut seen = Vec::new();
        loop {
            match self.events.try_recv() {
                Ok(event) => seen.extend(event.ok()),
                Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => return seen,
                Err(tokio::sync::mpsc::error::TryRecvError::Empty) => {
                    assert!(Instant::now() < deadline, "the session goes on");
                    self.clock.advance(Duration::from_millis(20)).await;
                }
            }
        }
    }

    /// No file of a session was changed.
    fn files_as_before(&self) {
        for (file, text) in &self.before {
            assert_eq!(&fs::read_to_string(file).unwrap(), text, "{file:?}");
        }
    }

    /// The thread was told to be on no other session.
    fn thread_stayed(&self, events: &[AdapterEvent]) {
        for event in events {
            if let AdapterEvent::ThreadUpdated { thread, .. } = event {
                assert_eq!(thread.native_thread_ref, self.thread.native_thread_ref);
            }
        }
    }

    /// The session goes on, on the thread's file.
    async fn kept(&mut self) {
        self.runtime
            .read_thread_snapshot(&self.thread)
            .await
            .unwrap();
        let live = fs::read_to_string(self.path("live")).unwrap();
        assert_eq!(live, self.path("current.jsonl").to_str().unwrap());
        let mut seen = Vec::new();
        while let Ok(event) = self.events.try_recv() {
            seen.extend(event.ok());
        }
        self.thread_stayed(&seen);
        self.files_as_before();
    }

    /// The session is over, so the next one opens the thread's file again.
    async fn over(&mut self) {
        let seen = self.ends().await;
        self.thread_stayed(&seen);
        self.files_as_before();
    }
}

fn refused(result: Result<ThreadSnapshot, AdapterError>, with: &str) {
    let error = result.expect_err("the rollback goes through");
    let mut said = error.to_string();
    let mut cause: Option<&dyn std::error::Error> = std::error::Error::source(&error);
    while let Some(next) = cause {
        said = format!("{said}: {next}");
        cause = next.source();
    }
    assert!(said.contains(with), "{said}");
}

/// The session the thread was on before a handoff, and the one after it.
fn handed_over() -> (Vec<String>, Vec<String>) {
    let old = vec![
        message("u1", None, "user", 10),
        message("a1", Some("u1"), "assistant", 15),
        message("u2", Some("a1"), "user", 30),
        message("steer", Some("u2"), "user", 33),
        message("a2", Some("steer"), "assistant", 35),
    ];
    (vec![message("u3", None, "user", 50)], old)
}

const RECORDED: [Stored<'static>; 3] = [
    Stored {
        entry: Some("u1"),
        file: Some("old.jsonl"),
    },
    Stored {
        entry: Some("u2"),
        file: Some("old.jsonl"),
    },
    Stored {
        entry: Some("u3"),
        file: Some("current.jsonl"),
    },
];

/// Records made before a turn named its session file.
const UPGRADED: [Stored<'static>; 3] = [
    Stored {
        entry: Some("u1"),
        file: None,
    },
    Stored {
        entry: Some("u2"),
        file: None,
    },
    Stored {
        entry: None,
        file: Some("current.jsonl"),
    },
];

#[tokio::test]
async fn a_vetoed_switch_leaves_the_thread_where_it_was() {
    let (current, old) = handed_over();
    let mut pi = Pi::open(&current, &old).await;
    pi.set("switch", "cancel");
    let input = pi.request(&RECORDED, 1);
    refused(
        pi.roll_back(input, false).await,
        "cancelled the session switch",
    );
    assert_eq!(pi.asked(), ["switch_session old.jsonl"]);
    pi.kept().await;
}

#[tokio::test]
async fn a_vetoed_fork_ends_the_session_that_had_switched() {
    let (current, old) = handed_over();
    let mut pi = Pi::open(&current, &old).await;
    pi.set("fork", "cancel");
    let input = pi.request(&RECORDED, 1);
    refused(
        pi.roll_back(input, false).await,
        "cancelled the session fork",
    );
    assert_eq!(
        pi.asked(),
        ["switch_session old.jsonl", "fork old.jsonl u2"]
    );
    pi.over().await;
}

#[tokio::test]
async fn a_switch_without_an_answer_ends_the_session() {
    let (current, old) = handed_over();
    let mut pi = Pi::open(&current, &old).await;
    pi.set("switch", "hang");
    let input = pi.request(&RECORDED, 1);
    refused(pi.roll_back(input, true).await, "timed out");
    assert_eq!(pi.asked(), ["switch_session old.jsonl"]);
    pi.over().await;
}

/// Pi may have forked and not said so: a Pi that is kept would be on a session
/// that is not the thread's.
#[tokio::test]
async fn a_fork_without_an_answer_ends_the_session() {
    let (_, old) = handed_over();
    let mut pi = Pi::open(&old, &[]).await;
    pi.set("fork", "hang");
    let turns = [
        Stored {
            entry: Some("u1"),
            file: Some("current.jsonl"),
        },
        Stored {
            entry: Some("u2"),
            file: Some("current.jsonl"),
        },
    ];
    let input = pi.request(&turns, 1);
    refused(pi.roll_back(input, true).await, "timed out");
    assert_eq!(pi.asked(), ["fork current.jsonl u2"]);
    pi.over().await;
}

#[tokio::test]
async fn an_old_record_is_found_in_the_session_beside() {
    let (current, old) = handed_over();
    let mut pi = Pi::open(&current, &old).await;
    let input = pi.request(&UPGRADED, 2);
    pi.roll_back(input, false).await.unwrap();
    assert_eq!(pi.asked(), ["switch_session old.jsonl"]);
    // Upstream keeps the same entries live: u1, a1, u2, steer, a2.
    let live = fs::read_to_string(pi.path("live")).unwrap();
    assert_eq!(live, pi.path("old.jsonl").to_str().unwrap());
    pi.files_as_before();
}

#[tokio::test]
async fn a_vetoed_switch_to_the_session_beside_leaves_the_thread_where_it_was() {
    let (current, old) = handed_over();
    let mut pi = Pi::open(&current, &old).await;
    pi.set("switch", "cancel");
    let input = pi.request(&UPGRADED, 2);
    refused(
        pi.roll_back(input, false).await,
        "cancelled the session switch",
    );
    pi.kept().await;
}

/// A thread that moved to another folder is gone on in a copy of its session,
/// which the `pi` that copies writes (`sessionFileInCwd`).
#[tokio::test]
async fn a_session_of_another_folder_is_copied_before_it_is_switched_to() {
    let (current, old) = handed_over();
    let pi = Pi::open(&current, &old).await;
    let elsewhere = json!({ "type": "session", "version": 3, "cwd": "/elsewhere" });
    fs::write(pi.path("moved.jsonl"), format!("{elsewhere}\n")).unwrap();
    let mut record = json!(pi.thread);
    record["nativeThreadRef"]["nativeId"] = json!(pi.path("moved.jsonl"));
    let input = EnsureThread {
        thread_id: read(json!("thread-1")),
        title: None,
        model_selection: read(json!({ "instanceId": "pi", "model": "default" })),
        runtime_policy: pi.policy.clone(),
        provider_session_id: Some(read(json!("session-1"))),
        existing: Some(read(record)),
        force_new: false,
    };
    let runtime = Arc::clone(&pi.runtime);
    let ensured = tokio::spawn(async move { runtime.ensure_thread(input).await });
    let thread = pi.until_done(ensured).await.unwrap();
    assert_eq!(pi.asked(), ["switch_session moved-here.jsonl"]);
    let reference = json!(thread.native_thread_ref);
    assert_eq!(reference["nativeId"], json!(pi.path("moved-here.jsonl")));
}

/// What the session's log was given: the protocol of each frame, and whether
/// the server sent it.
#[derive(Default)]
struct Heard(std::sync::Mutex<Vec<(String, bool)>>);

impl talia_provider::SessionLog for Heard {
    fn frame(&self, protocol: &str, outgoing: bool, _decoded: bool, _payload: serde_json::Value) {
        self.0.lock().unwrap().push((protocol.to_owned(), outgoing));
    }

    fn hide(&self, _value: &serde_json::Value) {}
}

impl Heard {
    fn both_ways(&self, protocol: &str) -> bool {
        let frames = self.0.lock().unwrap();
        [true, false]
            .iter()
            .all(|outgoing| frames.contains(&(protocol.to_owned(), *outgoing)))
    }
}

#[tokio::test]
async fn what_passes_is_recorded() {
    let heard = Arc::new(Heard::default());
    let log = talia_provider::NativeLog::new(heard.clone());
    let _pi = log.during(Pi::open(&[], &[])).await;
    assert!(heard.both_ways("pi.rpc"));
}
