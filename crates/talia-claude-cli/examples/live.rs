//! Drives the installed `claude` through upstream's plain path: the options
//! upstream sets, a few tiny turns, an interrupt and two resumes. It talks to
//! the real API and costs a little money.
//!
//! ```sh
//! cargo run -p talia-claude-cli --example live -- <empty folder> [wire log]
//! ```
//!
//! The model is `claude-haiku-5-5`, or `TALIA_LIVE_MODEL`. The wire log gets
//! every line in both directions. It names the account, so keep it private.

use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;

use anyhow::{Context as _, bail, ensure};
use async_trait::async_trait;
use serde_json::{Value, json};
use talia_claude_cli::handlers::{
    CanUseTool, DecisionClassification, ElicitationAction, ElicitationHandler, ElicitationRequest,
    ElicitationResult, HandlerError, HookCallback, HookInput, PermissionResult,
    ToolPermissionRequest, UserDialogHandler, UserDialogRequest, UserDialogResult,
};
use talia_claude_cli::message::{Body, Content, ContentBlock, SystemKind};
use talia_claude_cli::transport::{Connection, Spawner};
use talia_claude_cli::{
    Command, Env, Error, HookMatcher, Ids, Message, Messages, Options, PermissionMode,
    ProcessSpawner, Query, RandomIds, Settings, StderrHandler, SystemPrompt, Thinking, Tools,
    TranscriptState, Transcripts, UserMessage, process_env,
};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_util::sync::CancellationToken;

/// What upstream removes from its own environment (`ClaudeHome.ts`), so that
/// the CLI does not take itself for part of a session that started the server.
/// The last four are not in upstream's list; a Claude Code parent sets them too.
const HOST_VARIABLES: [&str; 16] = [
    "CLAUDECODE",
    "CLAUDE_CODE_SESSION_ID",
    "CLAUDE_CODE_HOST_SESSION_ID",
    "CLAUDE_CODE_CHILD_SESSION",
    "CLAUDE_CODE_SESSION_ATTENDED",
    "CLAUDE_CODE_MESSAGING_SOCKET",
    "CLAUDE_CODE_MESSAGING_TOKEN",
    "CLAUDE_CODE_EXECPATH",
    "CLAUDE_CODE_DESKTOP_APP_VERSION",
    "CLAUDE_EFFORT",
    "CLAUDE_PID",
    "CLAUDE_AGENT_SDK_VERSION",
    "CLAUDE_CODE_TASK_LIST_ID",
    "CLAUDE_CODE_CHILD_NOTES_DIR",
    "CLAUDE_CODE_STARTER_READS_FOLDER_SETTINGS",
    "CLAUDE_CODE_PERSONS_COREDUMP_FILTER",
];

const TURN_LIMIT: Duration = Duration::from_secs(180);

type Log = Arc<Mutex<Option<std::fs::File>>>;

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A [`ProcessSpawner`] that also writes both directions to a file.
struct Tee {
    spawner: ProcessSpawner,
    log: Log,
}

struct Copy<T> {
    inner: T,
    log: Log,
    direction: &'static str,
    line: Vec<u8>,
}

impl<T> Copy<T> {
    fn record(&mut self, bytes: &[u8]) {
        for byte in bytes {
            if *byte != b'\n' {
                self.line.push(*byte);
                continue;
            }
            if let Some(file) = lock(&self.log).as_mut() {
                let text = String::from_utf8_lossy(&self.line);
                // The log is a convenience; a failed write loses only it.
                let _ = writeln!(file, "{}\t{text}", self.direction);
            }
            self.line.clear();
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for Copy<T> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        context: &mut TaskContext<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let before = buffer.filled().len();
        let poll = Pin::new(&mut self.inner).poll_read(context, buffer);
        let read = buffer.filled()[before..].to_vec();
        self.record(&read);
        poll
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for Copy<T> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        context: &mut TaskContext<'_>,
        bytes: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let poll = Pin::new(&mut self.inner).poll_write(context, bytes);
        if let Poll::Ready(Ok(written)) = poll {
            self.record(&bytes[..written]);
        }
        poll
    }

    fn poll_flush(
        mut self: Pin<&mut Self>,
        context: &mut TaskContext<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(context)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        context: &mut TaskContext<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(context)
    }
}

impl Spawner for Tee {
    fn spawn(
        &self,
        command: &Command,
        stderr: Option<Arc<dyn StderrHandler>>,
    ) -> Result<Connection, Error> {
        if let Some(file) = lock(&self.log).as_mut() {
            let _ = writeln!(file, "argv\t{}", json!([command.program, command.args]));
        }
        let connection = self.spawner.spawn(command, stderr)?;
        let copy = |direction| (Arc::clone(&self.log), direction, Vec::new());
        let (log, direction, line) = copy("in");
        let stdin = Box::new(Copy {
            inner: connection.stdin,
            log,
            direction,
            line,
        });
        let (log, direction, line) = copy("out");
        let stdout = Box::new(Copy {
            inner: connection.stdout,
            log,
            direction,
            line,
        });
        Ok(Connection {
            stdin,
            stdout,
            control: connection.control,
        })
    }
}

/// Allows the three commands of the script and nothing else.
struct Gate {
    asked: Mutex<Vec<String>>,
}

#[async_trait]
impl CanUseTool for Gate {
    async fn can_use_tool(
        &self,
        request: ToolPermissionRequest,
        _cancel: CancellationToken,
    ) -> Result<Option<PermissionResult>, HandlerError> {
        let command = request.input["command"].as_str().unwrap_or("").trim();
        let allow = match request.tool_name.as_str() {
            "Bash" => command == "touch allowed.txt" || command == "./slow.sh",
            "Agent" => true,
            _ => false,
        };
        println!(
            "  can_use_tool {} {command:?} -> {}",
            request.tool_name,
            if allow { "allow" } else { "deny" }
        );
        lock(&self.asked).push(request.tool_name.clone());
        Ok(Some(if allow {
            PermissionResult::Allow {
                updated_input: Some(request.input),
                updated_permissions: None,
                classification: Some(DecisionClassification::UserTemporary),
            }
        } else {
            PermissionResult::Deny {
                message: "The user declined this command. Do not try another way.".to_owned(),
                interrupt: false,
                classification: Some(DecisionClassification::UserReject),
            }
        }))
    }
}

struct Stop;

#[async_trait]
impl HookCallback for Stop {
    async fn call(
        &self,
        input: HookInput,
        _tool_use_id: Option<String>,
        _cancel: CancellationToken,
    ) -> Result<Option<Value>, HandlerError> {
        println!("  hook {}", input.event());
        Ok(Some(json!({})))
    }
}

struct Refuse;

#[async_trait]
impl ElicitationHandler for Refuse {
    async fn elicit(
        &self,
        _request: ElicitationRequest,
        _request_id: String,
        _cancel: CancellationToken,
    ) -> Result<Option<ElicitationResult>, HandlerError> {
        Ok(Some(ElicitationResult {
            action: ElicitationAction::Decline,
            content: None,
        }))
    }
}

#[async_trait]
impl UserDialogHandler for Refuse {
    async fn show(
        &self,
        request: UserDialogRequest,
        _request_id: String,
        _cancel: CancellationToken,
    ) -> Result<Option<UserDialogResult>, HandlerError> {
        println!("  dialog {}", request.dialog_kind);
        Ok(Some(UserDialogResult::Cancelled))
    }
}

struct Live {
    cwd: PathBuf,
    attachments: PathBuf,
    model: String,
    spawner: Tee,
    ids: Arc<RandomIds>,
    gate: Arc<Gate>,
    thread: String,
    /// Lines the typed views did not understand.
    unknown: BTreeSet<String>,
    seen: BTreeSet<String>,
}

#[derive(Clone, Copy)]
enum Open<'a> {
    New(&'a str),
    Resume(&'a str),
}

impl Live {
    fn environment(&self, resume: bool) -> Env {
        let mut env = process_env();
        for name in HOST_VARIABLES {
            env.remove(std::ffi::OsStr::new(name));
        }
        env.insert("CLAUDE_CODE_ENTRYPOINT".into(), "t3-code".into());
        env.insert("T3CODE_THREAD_ID".into(), self.thread.clone().into());
        env.insert(
            "CLAUDE_CODE_TASK_LIST_ID".into(),
            self.thread.clone().into(),
        );
        if resume {
            env.insert("MCP_CONNECTION_NONBLOCKING".into(), "0".into());
        }
        env
    }

    /// `makeClaudeQueryOptions` for an approval-required thread.
    fn options(&self, open: Open<'_>) -> Options {
        let mut options = Options::new("claude");
        options.model = Some(self.model.clone());
        options.title = Some("talia live test".to_owned());
        options.tools = Some(Tools::Preset);
        options.permission_mode = Some(PermissionMode::Default);
        options.include_partial_messages = true;
        options.prompt_suggestions = Some(true);
        match open {
            Open::New(id) => options.session_id = Some(id.to_owned()),
            Open::Resume(id) => options.resume = Some(id.to_owned()),
        }
        options.can_use_tool = Some(self.gate.clone());
        options.thinking = Some(Thinking::Adaptive {
            display: Some("summarized".to_owned()),
        });
        options.settings = Some(Settings::Inline(json!({"showThinkingSummaries": true})));
        options.on_user_dialog = Some(Arc::new(Refuse));
        options.on_elicitation = Some(Arc::new(Refuse));
        options.supported_dialog_kinds = Some(vec!["resume_return".to_owned()]);
        options.env = Some(self.environment(matches!(open, Open::Resume(_))));
        options.system_prompt = SystemPrompt::Preset {
            append: Some("You are running in a test harness. Be as brief as you can.".to_owned()),
            exclude_dynamic_sections: None,
        };
        options.hooks = vec![("Stop".to_owned(), vec![HookMatcher::new(Arc::new(Stop))])];
        options.extra_args = vec![("thinking-display".to_owned(), Some("summarized".to_owned()))];
        options.additional_directories = vec![
            self.cwd.display().to_string(),
            self.attachments.display().to_string(),
        ];
        options.cwd = Some(self.cwd.clone());
        options.on_stderr = Some(Arc::new(|chunk: &str| eprintln!("  stderr: {chunk}")));
        options
    }

    fn start(&self, options: Options) -> anyhow::Result<(Query, Messages)> {
        Ok(Query::start(options, &self.spawner, self.ids.clone())?)
    }

    /// Notes the line's kind and prints what is worth reading.
    fn look(&mut self, message: &Message) {
        let mut kind = message.kind().to_owned();
        if let Some(subtype) = message.subtype() {
            kind = format!("{kind}/{subtype}");
        }
        self.seen.insert(kind.clone());
        match &message.body {
            Body::Unknown => {
                self.unknown.insert(kind);
            }
            Body::System(system) => {
                if system.kind == SystemKind::Other {
                    self.unknown.insert(kind);
                } else if let SystemKind::Init(init) = &system.kind {
                    println!(
                        "  init model={:?} mode={:?} version={:?} tools={} mcp={}",
                        init.model,
                        init.permission_mode,
                        init.claude_code_version,
                        init.tools.len(),
                        init.mcp_servers.len()
                    );
                }
            }
            Body::Assistant(assistant) => {
                self.print_blocks("assistant", &assistant.message.content)
            }
            Body::User(user) => self.print_blocks("user", &user.message.content),
            Body::Result(result) => println!(
                "  result {} error={} stop={:?} terminal={:?} turns={:?} cost={:?} text={:?} errors={:?}",
                result.subtype,
                result.is_error,
                result.stop_reason,
                result.terminal_reason,
                result.num_turns,
                result.total_cost_usd,
                result.result,
                result.errors,
            ),
            _ => {}
        }
    }

    fn print_blocks(&mut self, role: &str, content: &Content) {
        let Content::Blocks(blocks) = content else {
            println!("  {role}: (text)");
            return;
        };
        for block in blocks {
            match block {
                ContentBlock::Text { text } => println!("  {role} text: {text:?}"),
                ContentBlock::ToolUse { name, input, .. } => {
                    println!("  {role} tool_use {name} {input}");
                }
                ContentBlock::ToolResult { is_error, .. } => {
                    println!("  {role} tool_result error={is_error}");
                }
                ContentBlock::Other(value) => {
                    self.unknown.insert(format!("block {}", value["type"]));
                }
                ContentBlock::Thinking { .. } | ContentBlock::RedactedThinking => {}
            }
        }
    }

    fn prompt(&self, query: &Query, text: &str) -> anyhow::Result<()> {
        println!("> {text}");
        query.send(UserMessage::text(text).uuid(self.ids.uuid()))?;
        Ok(())
    }

    /// Reads up to the next `result` and returns its text.
    async fn turn(&mut self, messages: &mut Messages) -> anyhow::Result<String> {
        tokio::time::timeout(TURN_LIMIT, async {
            while let Some(message) = messages.next().await {
                let message = message?;
                self.look(&message);
                if let Body::Result(result) = &message.body {
                    return Ok(result.result.clone().unwrap_or_default());
                }
            }
            bail!("the stream ended without a result")
        })
        .await
        .context("the turn took too long")?
    }

    /// Reads what is left of a session and waits for the process.
    async fn finish(&mut self, query: &Query, mut messages: Messages) -> anyhow::Result<()> {
        tokio::time::timeout(TURN_LIMIT, async {
            while let Some(message) = messages.next().await {
                match message {
                    Ok(message) => self.look(&message),
                    Err(error) => println!("  stream error: {error}"),
                }
            }
            println!("  exit: {:?}", query.wait_exit().await);
        })
        .await
        .context("the CLI did not exit")
    }

    /// The session id's process, driven until `slow.sh` is running.
    async fn start_slow(&mut self, query: &Query, messages: &mut Messages) -> anyhow::Result<()> {
        let started = self.cwd.join("started.txt");
        let _ = std::fs::remove_file(&started);
        self.prompt(
            query,
            "Run this with the Bash tool, in the foreground: ./slow.sh",
        )?;
        tokio::time::timeout(TURN_LIMIT, async {
            let mut tick = tokio::time::interval(Duration::from_millis(100));
            while !started.exists() {
                tokio::select! {
                    message = messages.next() => {
                        let message = message.context("the stream ended")??;
                        self.look(&message);
                        ensure!(message.kind() != "result", "the turn ended before the tool ran");
                    }
                    _ = tick.tick() => {}
                }
            }
            Ok(())
        })
        .await
        .context("slow.sh did not start")?
    }
}

fn write_slow(cwd: &Path) -> anyhow::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let path = cwd.join("slow.sh");
    std::fs::write(
        &path,
        "#!/bin/sh\ntouch started.txt\nsleep 40\ntouch finished.txt\n",
    )?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
    Ok(())
}

async fn controls(query: &Query, model: &str) -> anyhow::Result<()> {
    let report = |name: &str, outcome: Result<String, Error>| match outcome {
        Ok(text) => println!("  {name}: {text}"),
        Err(error) => println!("  {name}: ERROR {error}"),
    };
    let keys = |value: &Value| {
        value
            .as_object()
            .map(|map| map.keys().cloned().collect::<Vec<_>>().join(","))
            .unwrap_or_else(|| value.to_string())
    };
    report(
        "set_permission_mode",
        query
            .set_permission_mode(PermissionMode::Default)
            .await
            .map(|()| "ok".to_owned()),
    );
    report(
        "set_model",
        query.set_model(Some(model)).await.map(|()| "ok".to_owned()),
    );
    report(
        "apply_flag_settings",
        query
            .apply_flag_settings(
                json!({"effortLevel": null, "fastMode": false, "ultracode": false}),
            )
            .await
            .map(|()| "ok".to_owned()),
    );
    report(
        "rename_session",
        query
            .rename_session("talia live test")
            .await
            .map(|()| "ok".to_owned()),
    );
    report(
        "set_mcp_servers",
        query
            .set_mcp_servers(Vec::new(), Vec::new())
            .await
            .map(|set| format!("{set:?}")),
    );
    report(
        "mcp_status",
        query
            .mcp_server_status()
            .await
            .map(|servers| format!("{} servers", servers.len())),
    );
    report(
        "get_context_usage",
        query.get_context_usage(None).await.map(|v| keys(&v)),
    );
    report(
        "list_permission_rules",
        query.list_permission_rules().await.map(|v| keys(&v)),
    );
    report("get_settings", query.get_settings().await.map(|v| keys(&v)));
    report("get_usage", query.get_usage(true).await.map(|v| keys(&v)));
    Ok(())
}

async fn run(live: &mut Live) -> anyhow::Result<()> {
    let session = live.ids.uuid();
    println!("== new session");
    let (query, mut messages) = live.start(live.options(Open::New(&session)))?;
    let initialized = query.initialization_result().await?;
    println!(
        "  initialize: {} commands, {} agents, {} models, account {}",
        initialized.commands().len(),
        initialized.agents().len(),
        initialized.models().len(),
        if initialized.account().is_some() {
            "present"
        } else {
            "absent"
        }
    );
    controls(&query, &live.model).await?;

    live.prompt(&query, "Reply with exactly the word: pong")?;
    let first = live.turn(&mut messages).await?;

    live.prompt(
        &query,
        "Run exactly this with the Bash tool: touch allowed.txt",
    )?;
    live.turn(&mut messages).await?;
    ensure!(
        live.cwd.join("allowed.txt").exists(),
        "the allowed command did not run"
    );

    live.prompt(
        &query,
        "Run exactly this with the Bash tool: touch denied.txt",
    )?;
    live.turn(&mut messages).await?;
    ensure!(
        !live.cwd.join("denied.txt").exists(),
        "the denied command ran"
    );
    query.end_input();
    live.finish(&query, messages).await?;

    // Interrupt and wait for the turn's closing lines.
    println!("== resume, interrupt, read on");
    write_slow(&live.cwd)?;
    let (query, mut messages) = live.start(live.options(Open::Resume(&session)))?;
    live.start_slow(&query, &mut messages).await?;
    let receipt = tokio::time::timeout(Duration::from_secs(10), query.interrupt(false))
        .await
        .context("interrupt timed out")??;
    println!("  interrupt: {receipt:?}");
    live.turn(&mut messages).await?;
    query.close();
    live.finish(&query, messages).await?;

    // As upstream does it: interrupt, then close at once.
    println!("== resume, interrupt, close");
    let (query, mut messages) = live.start(live.options(Open::Resume(&session)))?;
    live.start_slow(&query, &mut messages).await?;
    tokio::time::timeout(Duration::from_secs(10), query.interrupt(false))
        .await
        .context("interrupt timed out")??;
    query.close();
    live.finish(&query, messages).await?;
    ensure!(
        !live.cwd.join("finished.txt").exists(),
        "the interrupted command ran on"
    );

    println!("== resume, ask about the first turn");
    let (query, mut messages) = live.start(live.options(Open::Resume(&session)))?;
    live.prompt(
        &query,
        "What exact word did you reply with to my very first message? Reply with that word only.",
    )?;
    let answer = live.turn(&mut messages).await?;
    ensure!(
        answer.to_lowercase().contains(&first.trim().to_lowercase()),
        "the resumed session does not remember: {answer:?}"
    );

    live.prompt(
        &query,
        "Use the Agent tool once, subagent_type general-purpose, in the foreground, with the \
         prompt 'Reply with the word ok. Use no tools.' Then reply with its answer only.",
    )?;
    live.turn(&mut messages).await?;
    query.end_input();
    live.finish(&query, messages).await?;

    println!("== the transcript");
    let transcripts = Transcripts::new(live.environment(false));
    let kept = transcripts
        .session_messages(&session, Some(&live.cwd))
        .await;
    let state = transcripts.state(&session, &live.cwd).await?;
    println!("  {} messages, {state:?}", kept.len());
    ensure!(
        !kept.is_empty() && state == TranscriptState::Conversation,
        "the transcript was not found"
    );

    println!("== resume of a session that does not exist");
    let (query, messages) = live.start(live.options(Open::Resume(&live.ids.uuid())))?;
    query.end_input();
    live.finish(&query, messages).await?;

    println!("== the capability probe");
    let mut probe = Options::new("claude");
    probe.env = Some(live.environment(false));
    probe.cwd = Some(live.cwd.clone());
    probe.persist_session = Some(false);
    probe.settings = Some(Settings::Inline(json!({"disableAllHooks": true})));
    probe.strict_mcp_config = true;
    let (query, messages) = live.start(probe)?;
    query.initialization_result().await?;
    println!("  initialize: ok");
    query.close();
    live.finish(&query, messages).await?;

    println!("session {session}");
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let folder = PathBuf::from(args.next().context("give an empty folder to run in")?);
    let cwd = folder.join("project");
    let attachments = folder.join("attachments");
    std::fs::create_dir_all(&cwd)?;
    std::fs::create_dir_all(&attachments)?;
    let log = match args.next() {
        Some(path) => Some(std::fs::File::create(path)?),
        None => None,
    };
    let marker = RandomIds::default().uuid();
    let mut live = Live {
        cwd: cwd.canonicalize()?,
        attachments: attachments.canonicalize()?,
        model: std::env::var("TALIA_LIVE_MODEL").unwrap_or_else(|_| "claude-haiku-5-5".to_owned()),
        spawner: Tee {
            spawner: ProcessSpawner {
                on_spawn: None,
                marker: Some(marker),
            },
            log: Arc::new(Mutex::new(log)),
        },
        ids: Arc::new(RandomIds::default()),
        gate: Arc::new(Gate {
            asked: Mutex::new(Vec::new()),
        }),
        thread: "thread-talia-live".to_owned(),
        unknown: BTreeSet::new(),
        seen: BTreeSet::new(),
    };
    let outcome = run(&mut live).await;
    println!("seen: {:?}", live.seen);
    println!("not typed: {:?}", live.unknown);
    println!("permission asked for: {:?}", lock(&live.gate.asked));
    outcome
}
