//! A thread leaves its app-server, so that another account can go on with it.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_codex::{CodexFactory, Host};
use talia_codex_client::{Connection, Control, ExitStatus};
use talia_kernel::testing::CountingUuids;
use talia_kernel::{DriverFactory, Env};
use talia_model::{ModelSelection, ProviderInteractionMode, RuntimeMode};
use talia_prims::ManualClock;
use talia_provider::{EnsureThread, OpenSession, ResumeThread, RuntimePolicy, SessionRuntime};
use tokio::io::{
    AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines, ReadHalf, WriteHalf, duplex,
    split,
};

struct Process;

#[async_trait]
impl Control for Process {
    fn pid(&self) -> Option<u32> {
        None
    }
    async fn wait(&self) -> ExitStatus {
        std::future::pending().await
    }
    async fn stderr_tail(&self) -> String {
        String::new()
    }
    async fn close(&self) {}
    fn kill(&self) {}
}

/// The app-server's side of the pipes.
struct Codex {
    out: WriteHalf<DuplexStream>,
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
}

impl Codex {
    async fn say(&mut self, message: Value) {
        let line = format!("{message}\n");
        self.out.write_all(line.as_bytes()).await.unwrap();
    }

    /// The next request, which has to be this one. Returns its id.
    async fn asked(&mut self, method: &str) -> Value {
        loop {
            let line = self.lines.next_line().await.unwrap().unwrap();
            let message: Value = serde_json::from_str(&line).unwrap();
            if message["id"].is_null() {
                continue;
            }
            if message["method"] == "config/read" && method != "config/read" {
                self.say(json!({ "id": message["id"], "result": { "config": {} } }))
                    .await;
                continue;
            }
            assert_eq!(message["method"], method);
            return message["id"].clone();
        }
    }

    async fn answers(&mut self, method: &str, result: Value) {
        let id = self.asked(method).await;
        self.say(json!({ "id": id, "result": result })).await;
    }

    async fn closed(&mut self) {
        self.say(json!({ "method": "thread/closed", "params": { "threadId": "native" } }))
            .await;
    }
}

fn from<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

fn selection() -> ModelSelection {
    from(json!({ "instanceId": "codex", "model": "gpt" }))
}

fn policy() -> RuntimePolicy {
    RuntimePolicy {
        runtime_mode: RuntimeMode::FullAccess,
        interaction_mode: ProviderInteractionMode::Default,
        cwd: Some("/".to_owned()),
        approval_policy: None,
        sandbox_policy: None,
        max_runtime_mode: None,
        workspace: None,
        environment: BTreeMap::new(),
    }
}

async fn session() -> (Arc<dyn SessionRuntime>, Codex) {
    let (stdout, out) = duplex(1 << 20);
    let (stdin, theirs) = duplex(1 << 20);
    let pipes = Mutex::new(Some(Connection {
        stdin: Box::new(stdin),
        stdout: Box::new(stdout),
        control: Arc::new(Process),
    }));
    let factory = CodexFactory::new(Host {
        env: Env {
            clock: Arc::new(ManualClock::at(0)),
            uuids: Arc::new(CountingUuids::default()),
        },
        process_env: Default::default(),
        home: "/nowhere".into(),
        attachments_dir: "/nowhere".into(),
        mcp: Default::default(),
        continuations: Default::default(),
        rate_limits: None,
        spawn: Arc::new(move |_| Ok(pipes.lock().unwrap().take().expect("one app-server"))),
    });
    let adapter = factory.adapter(&from(json!("codex")), &json!({})).unwrap();
    let mut codex = Codex {
        out: split(out).1,
        lines: BufReader::new(split(theirs).0).lines(),
    };
    let input = OpenSession {
        thread_id: from(json!("thread")),
        provider_session_id: from(json!("session")),
        model_selection: selection(),
        runtime_policy: policy(),
        allow_prompt_suggestions: false,
        background_compaction: false,
        resume_from: None,
        initial_native_thread_id: None,
        item_identity_v2: false,
    };
    let (opened, ()) = tokio::join!(
        adapter.open_session(input),
        codex.answers("initialize", json!({ "userAgent": "Codex/0.177.0 (x)" })),
    );
    (opened.unwrap().runtime, codex)
}

#[tokio::test]
async fn a_thread_is_let_go_when_codex_says_so_and_loaded_again_after_that() {
    let (runtime, mut codex) = session().await;
    assert!(runtime.features().unload_thread);
    let thread = json!({ "thread": { "id": "native", "createdAt": 1, "updatedAt": 1 } });
    let ensure = EnsureThread {
        thread_id: from(json!("thread")),
        title: None,
        model_selection: selection(),
        runtime_policy: policy(),
        provider_session_id: None,
        existing: None,
        force_new: false,
    };
    let (native, ()) = tokio::join!(
        runtime.ensure_thread(ensure),
        codex.answers("thread/start", thread.clone()),
    );
    let native = native.unwrap();

    let unloading = {
        let (runtime, native) = (Arc::clone(&runtime), native.clone());
        tokio::spawn(async move { runtime.unload_thread(&native, true).await })
    };
    codex
        .answers("thread/unsubscribe", json!({ "status": "unsubscribed" }))
        .await;

    // Codex refuses the thread until it is gone; then it is asked once more.
    let resuming = {
        let input = ResumeThread {
            provider_thread: native.clone(),
            thread_id: Some(from(json!("thread"))),
            model_selection: Some(selection()),
            runtime_policy: Some(policy()),
            imported_native_session: false,
            restart_continuation_run: None,
        };
        let runtime = Arc::clone(&runtime);
        tokio::spawn(async move { runtime.resume_thread(input).await })
    };
    let id = codex.asked("thread/resume").await;
    let error = json!({ "code": -32600, "message": "thread native is closing; retry" });
    codex.say(json!({ "id": id, "error": error })).await;
    // Whatever could go on by itself has done so.
    for _ in 0..100 {
        tokio::task::yield_now().await;
    }
    assert!(!unloading.is_finished() && !resuming.is_finished());
    codex.closed().await;
    unloading.await.unwrap().unwrap();
    codex.answers("thread/resume", thread).await;
    resuming.await.unwrap().unwrap();

    // Nothing is waited for when there is nothing to unload.
    let (unloaded, ()) = tokio::join!(
        runtime.unload_thread(&native, true),
        codex.answers("thread/unsubscribe", json!({ "status": "notLoaded" })),
    );
    unloaded.unwrap();
}
