//! `codex` played by the test, over pipes.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use futures_util::FutureExt as _;
use serde_json::{Value, json};
use talia_codex::{CodexFactory, Host};
use talia_codex_client::{Connection, Control, ExitStatus};
use talia_kernel::testing::CountingUuids;
use talia_kernel::{DriverFactory, Env, ImportedWork};
use talia_model::{ModelSelection, ProviderInteractionMode, ProviderThread, RuntimeMode};
use talia_prims::ManualClock;
use talia_provider::{
    EnsureThread, OpenAdapterSession, OpenSession, ResumeThread, RuntimePolicy, SessionRuntime,
};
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
    fn gone(&self) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(std::future::pending())
    }
    async fn stderr_tail(&self) -> String {
        String::new()
    }
    async fn close(&self) {}
    fn kill(&self) {}
}

/// The app-server's side of the pipes.
pub struct Codex {
    out: WriteHalf<DuplexStream>,
    lines: Lines<BufReader<ReadHalf<DuplexStream>>>,
}

impl Codex {
    pub async fn say(&mut self, message: Value) {
        let line = format!("{message}\n");
        self.out.write_all(line.as_bytes()).await.unwrap();
    }

    /// The next request.
    pub async fn request(&mut self) -> Value {
        loop {
            let line = self.lines.next_line().await.unwrap().unwrap();
            let message: Value = serde_json::from_str(&line).unwrap();
            if !message["id"].is_null() {
                return message;
            }
        }
    }

    /// Answers every request with `result`, until its input is closed.
    pub async fn answers_all(&mut self, result: impl Fn(&str) -> Value) {
        while let Some(line) = self.lines.next_line().await.unwrap() {
            let message: Value = serde_json::from_str(&line).unwrap();
            if let Some(method) = message["method"].as_str()
                && !message["id"].is_null()
            {
                let result = result(method);
                self.say(json!({ "id": message["id"], "result": result }))
                    .await;
            }
        }
    }

    /// The next request, which has to be this one. Returns its id.
    pub async fn asked(&mut self, method: &str) -> Value {
        loop {
            let message = self.request().await;
            if message["method"] == "config/read" && method != "config/read" {
                self.say(json!({ "id": message["id"], "result": { "config": {} } }))
                    .await;
                continue;
            }
            let is_usual = message["method"] == "thread/name/set" && method != "thread/name/set";
            if is_usual || message["method"] == "thread/sample" {
                self.say(json!({ "id": message["id"], "result": {} })).await;
                continue;
            }
            assert_eq!(message["method"], method);
            return message["id"].clone();
        }
    }

    pub async fn answers(&mut self, method: &str, result: Value) {
        let id = self.asked(method).await;
        self.say(json!({ "id": id, "result": result })).await;
    }

    /// Answers a request and gives what was asked for.
    pub async fn takes(&mut self, method: &str, result: Value) -> Value {
        loop {
            let message = self.request().await;
            let is_it = message["method"] == method;
            let result = match is_it {
                true => result.clone(),
                false => {
                    let other = message["method"].as_str().unwrap();
                    let is_usual =
                        matches!(other, "config/read" | "thread/name/set" | "thread/sample");
                    assert!(is_usual, "{other} instead of {method}");
                    json!({ "config": {} })
                }
            };
            self.say(json!({ "id": message["id"], "result": result }))
                .await;
            if is_it {
                return message["params"].clone();
            }
        }
    }

    /// Refuses a request and gives what was asked for.
    pub async fn refuses(&mut self, method: &str) -> Value {
        let message = self.request().await;
        assert_eq!(message["method"], method);
        let error = json!({ "code": -32600, "message": "no active turn to interrupt" });
        self.say(json!({ "id": message["id"], "error": error }))
            .await;
        message["params"].clone()
    }

    /// Refuses a request with these words, whatever usual ones come before it.
    pub async fn refuses_with(&mut self, method: &str, code: i64, message: &str) -> Value {
        loop {
            let asked = self.request().await;
            let id = &asked["id"];
            if asked["method"] == method {
                let error = json!({ "code": code, "message": message });
                self.say(json!({ "id": id, "error": error })).await;
                return asked["params"].clone();
            }
            let other = asked["method"].as_str().unwrap();
            let is_usual = matches!(other, "config/read" | "thread/name/set" | "thread/sample");
            assert!(is_usual, "{other} instead of {method}");
            let nothing = json!({ "id": id, "result": { "config": {} } });
            self.say(nothing).await;
        }
    }

    /// The answer to what Codex asked.
    pub async fn answer(&mut self, id: &str) -> Value {
        let message = self.request().await;
        assert_eq!(message["id"], id, "{message}");
        assert!(message["method"].is_null(), "{message}");
        message["result"].clone()
    }

    /// Answers what was asked so far, and what is asked because of that. Gives
    /// the methods and what they were asked with.
    pub async fn serves(
        &mut self,
        mut answer: impl FnMut(&str, &Value) -> Result<Value, Value>,
    ) -> Vec<(String, Value)> {
        let mut served = Vec::new();
        loop {
            crate::play::settle().await;
            let Some(asked) = self.request().now_or_never() else {
                return served;
            };
            let method = asked["method"].as_str().unwrap().to_owned();
            let params = asked["params"].clone();
            let answer = match method.as_str() {
                "config/read" => json!({ "id": asked["id"], "result": { "config": {} } }),
                "thread/name/set" => json!({ "id": asked["id"], "result": {} }),
                _ => match answer(&method, &params) {
                    Ok(result) => json!({ "id": asked["id"], "result": result }),
                    Err(error) => json!({ "id": asked["id"], "error": error }),
                },
            };
            self.say(answer).await;
            served.push((method, params));
        }
    }

    /// Its process is gone.
    pub fn exits(&mut self) {
        self.out = split(duplex(1).0).1;
    }

    pub async fn closed(&mut self) {
        self.say(json!({ "method": "thread/closed", "params": { "threadId": "native" } }))
            .await;
    }
}

pub fn from<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

pub fn selection() -> ModelSelection {
    from(json!({ "instanceId": "codex", "model": "gpt" }))
}

pub fn policy() -> RuntimePolicy {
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

/// A server with this home, and the `codex` each of its starts gets.
pub fn factory(home: &Path, starts: usize) -> (CodexFactory, Vec<Codex>) {
    factory_beside(home, starts, None)
}

/// The same with another server that goes on with some conversations.
pub fn factory_beside(
    home: &Path,
    starts: usize,
    imported: Option<Arc<dyn ImportedWork>>,
) -> (CodexFactory, Vec<Codex>) {
    factory_with(home, starts, |host| host.imported = imported)
}

/// The same with a server that `change` has made another one.
pub fn factory_with(
    home: &Path,
    starts: usize,
    change: impl FnOnce(&mut Host),
) -> (CodexFactory, Vec<Codex>) {
    let mut waiting = Vec::new();
    let mut codexes = Vec::new();
    for _ in 0..starts {
        let (stdout, out) = duplex(1 << 20);
        let (stdin, theirs) = duplex(1 << 20);
        waiting.push(Connection {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            control: Arc::new(Process),
        });
        codexes.push(Codex {
            out: split(out).1,
            lines: BufReader::new(split(theirs).0).lines(),
        });
    }
    let waiting = Mutex::new(waiting.into_iter());
    let mut host = Host {
        env: Env {
            clock: Arc::new(ManualClock::at(0)),
            uuids: Arc::new(CountingUuids::default()),
        },
        process_env: Default::default(),
        home: home.into(),
        attachments_dir: home.join("attachments"),
        mcp: Default::default(),
        continuations: Default::default(),
        rate_limits: None,
        settings: None,
        reads: None,
        settings_writer: None,
        imported: None,
        managed: None,
        state_dir: home.join("state"),
        spawn: Arc::new(move |_| Ok(waiting.lock().unwrap().next().expect("one start less"))),
        scopes: Default::default(),
        manifest: Arc::new(talia_claude::ClaudeModels::bundled()),
    };
    change(&mut host);
    (CodexFactory::new(host), codexes)
}

pub async fn session(
    factory: &CodexFactory,
    instance: &str,
    config: &Value,
    codex: &mut Codex,
) -> Arc<dyn SessionRuntime> {
    opened(factory, instance, config, codex).await.runtime
}

pub async fn opened(
    factory: &CodexFactory,
    instance: &str,
    config: &Value,
    codex: &mut Codex,
) -> OpenAdapterSession {
    opened_as("Codex/0.177.0 (x)", factory, instance, config, codex).await
}

/// The same with a Codex of another version.
pub async fn opened_as(
    agent: &str,
    factory: &CodexFactory,
    instance: &str,
    config: &Value,
    codex: &mut Codex,
) -> OpenAdapterSession {
    let adapter = factory.adapter(&from(json!(instance)), config).unwrap();
    let input = OpenSession {
        thread_id: from(json!("thread")),
        provider_session_id: from(json!(format!("session of {instance}"))),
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
        codex.answers("initialize", json!({ "userAgent": agent })),
    );
    opened.unwrap()
}

pub fn native() -> Value {
    json!({ "thread": { "id": "native", "createdAt": 1, "updatedAt": 1 } })
}

pub fn ensure() -> EnsureThread {
    EnsureThread {
        thread_id: from(json!("thread")),
        title: None,
        model_selection: selection(),
        runtime_policy: policy(),
        provider_session_id: None,
        existing: None,
        force_new: false,
    }
}

pub fn resume(thread: &ProviderThread) -> ResumeThread {
    ResumeThread {
        provider_thread: thread.clone(),
        thread_id: Some(from(json!("thread"))),
        model_selection: Some(selection()),
        runtime_policy: Some(policy()),
        imported_native_session: false,
        restart_continuation_run: None,
    }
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
    let home = tempfile::tempdir().unwrap();
    let (factory, mut codexes) = factory_with(home.path(), 1, |_| {});
    let config = json!({});
    let opening = session(&factory, "codex", &config, &mut codexes[0]);
    log.during(opening).await.close().await;
    assert!(heard.both_ways("codex.app-server"));
}
