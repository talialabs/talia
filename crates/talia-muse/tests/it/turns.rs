//! A turn an earlier run left in Muse. The Muse is a script.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};
use talia_kernel::testing::CountingUuids;
use talia_kernel::{DriverFactory as _, Env};
use talia_model::*;
use talia_muse::{Host, MuseFactory};
use talia_prims::ManualClock;
use talia_provider::{
    AdapterEvent, EnsureThread, OpenAdapterSession, OpenSession, ReportedEvents, RequestResponse,
    ResumeThread, RuntimePolicy, SessionRuntime, StartTurn, TerminalStatus, TurnMessage,
};

/// Takes every turn and ends one when it is interrupted, or at once when its
/// message says `done`. After a message that says `deaf` it refuses to
/// interrupt, as of a turn it never got.
const MUSE: &str = r#"#!/bin/sh
say() { printf '{"jsonrpc":"2.0",%s}\n' "$1"; }
value() { rest=${line#*\""$1"\":\"}; printf '%s' "${rest%%\"*}"; }
ended() {
  say "\"method\":\"turn/completed\",\"params\":{\"sessionId\":\"$session\",\"turnId\":\"$1\",\"terminal\":\"$2\"}"
}
deaf=
while IFS= read -r line; do
  case "$line" in *'"id":'*) ;; *) continue ;; esac
  id=${line#*'"id":'}
  id=${id%%[,\}]*}
  method=$(value method)
  printf '%s\n' "$method" >> "$0.log"
  case "$method" in
    initialize)
      say "\"id\":$id,\"result\":{\"schema\":{\"version\":1,\"fingerprint\":\"f\"}}" ;;
    session/start|session/resume)
      session=$(value sessionId)
      say "\"id\":$id,\"result\":{\"session\":{\"sessionId\":\"$session\"}}" ;;
    turn/start)
      turn=$(value commandId)
      say "\"id\":$id,\"result\":{\"turnId\":\"$turn\"}"
      case "$line" in
        *deaf*) deaf=1 ;;
        *done*) ended "$turn" completed ;;
        *asks*)
          question='{"id":"q","header":"Why","question":"Why?","options":[],"selection":{"mode":"single"}}'
          say "\"method\":\"userInput/requested\",\"params\":{\"sessionId\":\"$session\",\"turnId\":\"$turn\",\"userInputId\":\"u\",\"questions\":[$question]}" ;;
      esac ;;
    turn/interrupt)
      if [ -n "$deaf" ]; then
        say "\"id\":$id,\"error\":{\"code\":-32004,\"message\":\"no turn\",\"data\":{\"kind\":\"notFound\"}}"
      else
        say "\"id\":$id,\"result\":{}"
        ended "$(value turnId)" cancelled
      fi ;;
    userInput/answer)
      printf '%s\n' "$line" > "$0.answer"
      say "\"id\":$id,\"result\":{}"
      say "\"method\":\"userInput/settled\",\"params\":{\"sessionId\":\"$session\",\"userInputId\":\"u\"}" ;;
    *) say "\"id\":$id,\"result\":{}" ;;
  esac
done
"#;

fn read<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

struct Muse {
    dir: tempfile::TempDir,
    log: std::path::PathBuf,
    runtime: std::sync::Arc<dyn SessionRuntime>,
    events: ReportedEvents,
    thread: ProviderThread,
    policy: RuntimePolicy,
}

fn selection() -> ModelSelection {
    read(json!({ "instanceId": "muse", "model": "default" }))
}

fn program(dir: &Path) {
    use std::os::unix::fs::PermissionsExt as _;
    let path = dir.join("muse");
    std::fs::write(&path, MUSE).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Muse {
    /// A session of the program in `root`, with no thread yet.
    async fn session(root: &Path) -> (OpenAdapterSession, RuntimePolicy) {
        let clock = ManualClock::default();
        let factory = MuseFactory::new(Host {
            env: Env {
                clock: std::sync::Arc::new(clock),
                uuids: std::sync::Arc::new(CountingUuids::default()),
            },
            process_env: std::env::vars_os().collect(),
            home: root.to_owned(),
            cwd: root.to_owned(),
            attachments_dir: root.join("attachments"),
            mcp: std::sync::Arc::default(),
            rate_limits: None,
            snapshots: None,
            continuations: std::sync::Arc::default(),
            scopes: Default::default(),
        });
        let config = json!({ "enabled": true, "config": { "binaryPath": root.join("muse") } });
        let adapter = factory.adapter(&read(json!("muse")), &config).unwrap();
        let policy = RuntimePolicy {
            runtime_mode: read(json!("full-access")),
            interaction_mode: ProviderInteractionMode::Default,
            cwd: Some(root.display().to_string()),
            approval_policy: None,
            sandbox_policy: None,
            max_runtime_mode: None,
            workspace: None,
            environment: Default::default(),
        };
        let opened = adapter.open_session(OpenSession {
            thread_id: read(json!("thread-1")),
            provider_session_id: read(json!("session-1")),
            model_selection: selection(),
            runtime_policy: policy.clone(),
            allow_prompt_suggestions: false,
            background_compaction: false,
            resume_from: None,
            initial_native_thread_id: None,
            item_identity_v2: true,
        });
        (opened.await.unwrap(), policy)
    }

    async fn open() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        program(&root);
        let (opened, policy) = Self::session(&root).await;
        let thread = opened.runtime.ensure_thread(EnsureThread {
            thread_id: read(json!("thread-1")),
            title: None,
            model_selection: selection(),
            runtime_policy: policy.clone(),
            provider_session_id: Some(read(json!("session-1"))),
            existing: None,
            force_new: false,
        });
        let thread = thread.await.unwrap();
        Self {
            log: root.join("muse.log"),
            dir,
            runtime: opened.runtime,
            events: opened.events,
            thread,
            policy,
        }
    }

    /// Its thread in a new session, as after the server was restarted.
    async fn opened_again(self) -> Self {
        self.runtime.close().await;
        let root = self.dir.path().canonicalize().unwrap();
        let (opened, policy) = Self::session(&root).await;
        let thread = opened.runtime.resume_thread(ResumeThread {
            provider_thread: self.thread,
            thread_id: Some(read(json!("thread-1"))),
            model_selection: Some(selection()),
            runtime_policy: Some(policy.clone()),
            imported_native_session: false,
            restart_continuation_run: None,
        });
        let thread = thread.await.unwrap();
        Self {
            log: self.log,
            dir: self.dir,
            runtime: opened.runtime,
            events: opened.events,
            thread,
            policy,
        }
    }

    /// The turn of run `run`, which is also its ordinal.
    fn turn(&self, run: i64, text: &str) -> StartTurn {
        let id = |kind: &str| json!(format!("{kind}-{run}"));
        let app_thread: Thread = talia_contracts::stored::as_written(|| {
            read(json!({
                "id": "thread-1", "createdBy": "user", "creationSource": "web",
                "projectId": "project-1", "title": "A test",
                "providerInstanceId": "muse", "modelSelection": selection(),
                "runtimeMode": "full-access", "interactionMode": "default",
                "branch": null, "worktreePath": null,
                "activeProviderThreadId": self.thread.id,
                "lineage": {
                    "parentThreadId": null, "relationshipToParent": null,
                    "rootThreadId": "thread-1",
                },
                "forkedFrom": null, "createdAt": self.thread.created_at,
                "updatedAt": self.thread.created_at, "archivedAt": null,
                "settledOverride": null, "settledAt": null, "lastVisitedAt": null,
                "deletedAt": null,
            }))
        });
        StartTurn {
            thread_id: app_thread.id.clone(),
            app_thread,
            run_id: read(id("run")),
            run_ordinal: run,
            native_thread_has_turns: None,
            provider_turn_ordinal: run,
            restart_continuation_of: None,
            resume: false,
            attempt_id: read(id("attempt")),
            root_node_id: read(id("node")),
            provider_thread: self.thread.clone(),
            message: TurnMessage {
                message_id: read(id("message")),
                text: text.to_owned(),
                attachments: Vec::new(),
                created_by: "user".to_owned(),
                creation_source: "web".to_owned(),
                scheduled_task_id: None,
                sender_thread_id: None,
                carried_steers: Vec::new(),
            },
            inline_context_length: None,
            model_selection: selection(),
            runtime_policy: self.policy.clone(),
            app_context: Vec::new(),
            agent_feedback: None,
        }
    }

    /// The refusal in words.
    async fn start(&self, input: StartTurn) -> Result<(), String> {
        let start = self.runtime.start_turn(input);
        let done = tokio::time::timeout(Duration::from_secs(10), start).await;
        let done = done.expect("the turn starts or is refused");
        done.map_err(|error| format!("{error:?}"))
    }

    /// The run ordinal and the end of the next turn that ends.
    async fn ended(&mut self) -> (i64, TerminalStatus) {
        loop {
            let event = tokio::time::timeout(Duration::from_secs(10), self.events.recv()).await;
            let event = event.expect("a turn ends").unwrap().unwrap();
            if let AdapterEvent::TurnTerminal {
                run_ordinal,
                status,
                ..
            } = event
            {
                return (run_ordinal, status);
            }
        }
    }

    /// The next request that is told with this status.
    async fn request(&mut self, status: &str) -> RuntimeRequest {
        loop {
            let event = tokio::time::timeout(Duration::from_secs(10), self.events.recv()).await;
            let event = event.expect("a request").unwrap().unwrap();
            if let AdapterEvent::RuntimeRequestUpdated { request, .. } = event
                && json!(request)["status"] == status
            {
                return *request;
            }
        }
    }

    fn interrupts(&self) -> usize {
        let log = std::fs::read_to_string(&self.log).unwrap();
        log.lines().filter(|it| *it == "turn/interrupt").count()
    }
}

/// The session stores all of it before the run that starts next is stored. What is still carried
/// from one queue to another then would be stored after that, as "resuming" was.
#[tokio::test]
async fn what_a_thread_opened_again_reported_can_be_read_at_once() {
    let mut muse = Muse::open().await.opened_again().await;
    let mut said = Vec::new();
    while let Ok(event) = muse.events.try_recv() {
        said.push(match event.unwrap() {
            AdapterEvent::SessionUpdated(session) => {
                match json!(session)["startupPhase"].as_str() {
                    Some(phase) => format!("begins to {phase}"),
                    None => "has begun".to_owned(),
                }
            }
            AdapterEvent::ThreadUpdated { thread, .. } => {
                assert_eq!(thread.id, muse.thread.id);
                "the thread".to_owned()
            }
            other => format!("{other:?}"),
        });
    }
    assert_eq!(said, ["begins to resume", "has begun", "the thread"]);
}

/// Nobody stopped the turn before, but its run is over: the next run of the
/// thread ends it and runs, also when Muse says it has no such turn.
#[tokio::test]
async fn a_turn_nobody_ended_does_not_refuse_the_next() {
    for first in ["Hello", "deaf"] {
        let mut muse = Muse::open().await;
        muse.start(muse.turn(1, first)).await.unwrap();
        muse.start(muse.turn(2, "done")).await.unwrap();
        let (run, status) = muse.ended().await;
        assert_eq!(run, 1, "{first}");
        assert!(
            matches!(status, TerminalStatus::Interrupted { .. }),
            "{first}: {status:?}"
        );
        let (run, status) = muse.ended().await;
        assert_eq!(run, 2, "{first}");
        assert!(
            matches!(status, TerminalStatus::Completed { .. }),
            "{first}: {status:?}"
        );
        assert_eq!(muse.interrupts(), 1, "{first}");
    }
}

/// What is not a later run of the thread leaves the running turn alone: the
/// same run again, and a turn Muse is said to go on with by itself.
#[tokio::test]
async fn a_running_turn_is_not_taken_for_an_earlier_runs() {
    let muse = Muse::open().await;
    muse.start(muse.turn(1, "Hello")).await.unwrap();
    let same_run = muse.turn(1, "again");
    let mut continuation = muse.turn(2, "go on");
    "agent".clone_into(&mut continuation.message.created_by);
    "provider".clone_into(&mut continuation.message.creation_source);
    for input in [same_run, continuation] {
        let refused = muse.start(input).await.unwrap_err();
        assert!(refused.contains("previous_turn_active"), "{refused}");
    }
    assert_eq!(muse.interrupts(), 0);
}

/// Muse gets the path, and the request that people see keeps the words.
#[tokio::test]
async fn a_long_answer_reaches_muse_as_a_file() {
    let mut muse = Muse::open().await;
    muse.start(muse.turn(1, "asks")).await.unwrap();
    let pending = muse.request("pending").await;
    let words = "because ".repeat(100);
    let respond = muse.runtime.respond_to_request(RequestResponse {
        request_id: pending.id.clone(),
        answers: Some(json!({ "q": words })),
        decision: None,
        feedback: None,
    });
    respond.await.unwrap();
    let resolved = json!(muse.request("resolved").await);
    assert_eq!(resolved["answers"]["q"], words);

    let sent = std::fs::read_to_string(muse.log.with_extension("answer")).unwrap();
    let sent: Value = serde_json::from_str(&sent).unwrap();
    let told = sent["params"]["answers"][0]["freeText"].as_str().unwrap();
    let id = talia_prims::ids::muse_answer_file("thread-1", pending.id.as_str(), "q").unwrap();
    let path = muse.log.with_file_name(format!("attachments/{id}.txt"));
    assert!(told.contains(path.to_str().unwrap()), "{told}");
    assert_eq!(std::fs::read_to_string(path).unwrap(), words);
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
    let heard = std::sync::Arc::new(Heard::default());
    let log = talia_provider::NativeLog::new(heard.clone());
    let _muse = log.during(Muse::open()).await;
    assert!(heard.both_ways("muse.msp"));
}
