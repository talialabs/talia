//! Turns with the installed `claude` through the driver, as the server runs
//! them. It talks to the real API with this machine's login and costs a little.
//!
//! ```sh
//! cargo run -p talia-claude --example live -- <empty folder> [prompt]
//! cargo run -p talia-claude --example live -- <empty folder> --stop
//! cargo run -p talia-claude --example live -- <empty folder> --steer
//! cargo run -p talia-claude --example live -- <empty folder> --ask
//! cargo run -p talia-claude --example live -- <empty folder> --back
//! cargo run -p talia-claude --example live -- <empty folder> --skill
//! cargo run -p talia-claude --example live -- <empty folder> --output
//! cargo run -p talia-claude --example live -- <empty folder> --wake
//! cargo run -p talia-claude --example live -- <empty folder> --compact
//! cargo run -p talia-claude --example live -- <empty folder> --auto-compact
//! ```
//!
//! The first form runs one turn. `--stop` interrupts a turn during a command,
//! asks about it in the next one, leaves a third one behind as a server that
//! restarts does, and lets a new session resume it. `--steer` sends a message
//! and a new title into a turn whose command runs. `--ask` lets Claude
//! ask before two commands, allows the first and denies the second. `--back` takes
//! the second of two turns back and asks what was said, then takes all back.
//! `--skill` names a skill of the folder in a message. `--output` runs a command
//! that prints slowly, and wants to see it before the command is over.
//! `--wake` leaves a command running after the turn, and gives Claude the turn it
//! asks for when the command ends. `--compact` compacts a conversation that is too
//! short for it, then one that is not, and asks what was said; `--auto-compact`
//! fills a small context window until Claude compacts by itself. With
//! `TALIA_LIVE_RAW` set, the lines of the CLI are printed too.
//!
//! `CLAUDE_CONFIG_DIR` has to name the Claude configuration with the login. Of
//! that configuration only the login is used: see `guard.rs`, which also checks
//! it before the first prompt. The transcripts are deleted at the end.
//!
//! The model is `claude-haiku-5-5`, or `TALIA_LIVE_MODEL`.

mod guard;

use std::sync::Arc;

use guard::Bare;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use talia_claude::settings::Places;
use talia_claude::{ClaudeFactory, Host};
use talia_kernel::DriverFactory;
use talia_model::{ModelSelection, ProviderThread, ProviderTurn, ProviderTurnId, RuntimeRequestId};
use talia_prims::{SystemClock, SystemRandom, Uuids};
use talia_provider::*;

type Failure = Box<dyn std::error::Error + Send + Sync>;

fn read<T: DeserializeOwned>(value: Value) -> Result<T, Failure> {
    Ok(serde_json::from_value(value)?)
}

/// The parts that stay the same for all sessions and turns.
struct Live {
    adapter: Arc<dyn ProviderAdapter>,
    selection: ModelSelection,
    policy: RuntimePolicy,
    turns: i64,
    /// Turns that Claude asks for.
    requests: tokio::sync::mpsc::UnboundedReceiver<ContinuationRequest>,
}

struct Open {
    runtime: Arc<dyn SessionRuntime>,
    events: ReportedEvents,
    thread: ProviderThread,
    asked: Option<RuntimeRequestId>,
    /// What the last turn is now.
    turn: Option<ProviderTurn>,
    said: String,
    /// What commands printed while they ran.
    printed: Vec<String>,
    /// The last item of a compaction.
    compaction: Value,
}

/// When to stop reading the events of a turn.
#[derive(Clone, Copy, PartialEq)]
enum Until {
    End,
    /// A command runs.
    Command,
    /// Claude asks a person.
    Question,
}

impl Live {
    fn new(bare: &Bare, model: &str, settings: &Value) -> Result<Self, Failure> {
        let env = bare.env();
        let home = env.get("HOME".as_ref() as &std::ffi::OsStr);
        let home = home.ok_or("no HOME")?.into();
        let clock = Arc::new(SystemClock::new());
        let ids = talia_kernel::Env {
            clock: clock.clone(),
            uuids: Arc::new(Uuids::new(Arc::new(SystemRandom), clock)),
        };
        let places = Places {
            home,
            managed: "/etc/claude-code".into(),
        };
        let attachments = bare.work.join("attachments");
        let continuations = Arc::new(Continuations::default());
        let requests = continuations.requests().ok_or("no requests")?;
        let host = Host {
            process_env: bare.env(),
            spawners: {
                let bare = bare.clone();
                Arc::new(move |marker| Arc::new(bare.marked(marker)))
            },
            ..Host::new(
                ids,
                Arc::new(SystemRandom),
                places,
                attachments,
                Arc::default(),
                continuations,
            )
        };
        Ok(Self {
            adapter: ClaudeFactory::new(host).adapter(&read(json!("claudeAgent"))?, settings)?,
            selection: read(json!({"instanceId": "claudeAgent", "model": model}))?,
            policy: RuntimePolicy {
                runtime_mode: read(json!("full-access"))?,
                interaction_mode: read(json!("default"))?,
                cwd: Some(bare.work.display().to_string()),
                approval_policy: None,
                sandbox_policy: None,
                max_runtime_mode: None,
                workspace: None,
                environment: Default::default(),
            },
            turns: 0,
            requests,
        })
    }

    async fn open(&self, known: Option<ProviderThread>) -> Result<Open, Failure> {
        let session = self.adapter.open_session(OpenSession {
            thread_id: read(json!("live-thread"))?,
            provider_session_id: read(json!("live-session"))?,
            model_selection: self.selection.clone(),
            runtime_policy: self.policy.clone(),
            allow_prompt_suggestions: false,
            background_compaction: false,
            resume_from: None,
            initial_native_thread_id: None,
            item_identity_v2: false,
        });
        let OpenAdapterSession { runtime, events } = session.await?;
        let thread = match known {
            None => runtime.ensure_thread(EnsureThread {
                thread_id: read(json!("live-thread"))?,
                title: Some("Live check".to_owned()),
                model_selection: self.selection.clone(),
                runtime_policy: self.policy.clone(),
                provider_session_id: None,
                existing: None,
                force_new: false,
            }),
            Some(thread) => runtime.resume_thread(ResumeThread {
                provider_thread: thread,
                thread_id: Some(read(json!("live-thread"))?),
                model_selection: Some(self.selection.clone()),
                runtime_policy: Some(self.policy.clone()),
                imported_native_session: false,
                restart_continuation_run: None,
            }),
        }
        .await?;
        Ok(Open {
            runtime,
            events,
            thread,
            asked: None,
            turn: None,
            said: String::new(),
            printed: Vec::new(),
            compaction: Value::Null,
        })
    }

    async fn start(&mut self, open: &Open, prompt: &str, resume: bool) -> Result<(), Failure> {
        self.start_by(open, prompt, resume, ("user", "web")).await
    }

    /// `by` is who created the message, and where it comes from.
    async fn start_by(
        &mut self,
        open: &Open,
        prompt: &str,
        resume: bool,
        by: (&str, &str),
    ) -> Result<(), Failure> {
        self.turns += 1;
        let number = self.turns;
        let shown: String = prompt.chars().take(300).collect();
        println!("--- turn {number}: {shown:?}");
        let thread = &open.thread;
        let turn = StartTurn {
            app_thread: read(json!({
                "id": "live-thread", "createdBy": "user", "creationSource": "web",
                "projectId": "live-project", "title": "Live check",
                "providerInstanceId": "claudeAgent", "modelSelection": self.selection,
                "runtimeMode": self.policy.runtime_mode, "interactionMode": "default",
                "branch": null, "worktreePath": null, "activeProviderThreadId": thread.id,
                "lineage": {
                    "parentThreadId": null, "relationshipToParent": null,
                    "rootThreadId": "live-thread",
                },
                "forkedFrom": null, "createdAt": thread.created_at,
                "updatedAt": thread.created_at, "archivedAt": null, "settledOverride": null,
                "settledAt": null, "lastVisitedAt": null, "deletedAt": null,
            }))?,
            thread_id: read(json!("live-thread"))?,
            run_id: read(json!(format!("live-run-{number}")))?,
            run_ordinal: number,
            native_thread_has_turns: None,
            provider_turn_ordinal: number,
            restart_continuation_of: None,
            resume,
            attempt_id: read(json!(format!("live-attempt-{number}")))?,
            root_node_id: read(json!(format!("live-node-{number}")))?,
            provider_thread: thread.clone(),
            message: TurnMessage {
                message_id: read(json!(format!("live-message-{number}")))?,
                text: prompt.to_owned(),
                attachments: Vec::new(),
                created_by: by.0.into(),
                creation_source: by.1.into(),
                scheduled_task_id: None,
                sender_thread_id: None,
                carried_steers: Vec::new(),
            },
            inline_context_length: None,
            model_selection: self.selection.clone(),
            runtime_policy: self.policy.clone(),
            app_context: Vec::new(),
            agent_feedback: None,
        };
        match prompt {
            // As the server does it.
            "/compact" => open.runtime.compact_thread(turn).await?,
            _ => open.runtime.start_turn(turn).await?,
        }
        Ok(())
    }
}

impl Open {
    async fn answer(&self, request: RuntimeRequestId, decision: &str) -> Result<(), Failure> {
        println!("answer: {decision}");
        let answer = RequestResponse {
            request_id: request,
            decision: Some(read(json!(decision))?),
            feedback: None,
            answers: None,
        };
        Ok(self.runtime.respond_to_request(answer).await?)
    }

    /// The id of the question it stopped at.
    async fn question(&mut self) -> Result<RuntimeRequestId, Failure> {
        self.follow(Until::Question).await?;
        let asked = self.asked.take();
        Ok(asked.ok_or("the turn ended without a question")?)
    }

    /// Prints the events, and returns the id of the turn.
    async fn follow(&mut self, until: Until) -> Result<Option<ProviderTurnId>, Failure> {
        let mut id = None;
        while let Some(event) = self.events.recv().await {
            match event? {
                AdapterEvent::MessageUpdated(message) => {
                    println!("message: {:?}", message.text);
                    self.said = message.text.as_str().to_owned();
                }
                AdapterEvent::CommandOutput { chunk, .. } => {
                    println!("printed: {chunk:?}");
                    self.printed.push(chunk);
                }
                AdapterEvent::ThreadUpdated { thread, .. } => self.thread = *thread,
                AdapterEvent::TurnItemUpdated { item, .. } => {
                    let item = serde_json::to_value(item)?;
                    println!("item: {} {}", item["type"], item["status"]);
                    let command = item["type"] == "command_execution";
                    if item["type"] == "compaction" {
                        println!("compaction: {item}");
                        self.compaction = item.clone();
                    }
                    if until == Until::Command && command && item["status"] == "running" {
                        break;
                    }
                }
                AdapterEvent::TurnTerminal { status, .. } => {
                    println!("end: {status:?}");
                    break;
                }
                AdapterEvent::TurnUpdated { turn, .. } => {
                    id = Some(turn.id.clone());
                    self.turn = Some((*turn).clone());
                    let turn = serde_json::to_value(turn)?;
                    println!("turn: {} {}", turn["status"], turn["turnTokenUsage"]);
                }
                AdapterEvent::SteerUpdated {
                    status,
                    at_prompt_start,
                    ..
                } => println!("steer: {status:?}, at the start of an answer: {at_prompt_start}"),
                AdapterEvent::RuntimeRequestUpdated { request, .. } => {
                    let shown = serde_json::to_value(&request)?;
                    println!("request: {} {}", shown["kind"], shown["status"]);
                    if until == Until::Question && shown["status"] == "pending" {
                        self.asked = Some(request.id.clone());
                        break;
                    }
                }
                AdapterEvent::SessionUpdated(session) => {
                    println!("session: {:?}", session.startup_phase);
                }
                _ => {}
            }
        }
        Ok(id)
    }
}

#[tokio::main]
async fn main() -> Result<(), Failure> {
    let mut args = std::env::args().skip(1);
    let bare = Bare::new(args.next().ok_or("name an empty folder")?.as_ref())?;
    let what = args.next();
    let what = what
        .as_deref()
        .unwrap_or("Say hello in one short sentence.");
    let model = std::env::var("TALIA_LIVE_MODEL");
    let model = model.unwrap_or_else(|_| "claude-haiku-5-5".to_owned());
    let result = run(&bare, &model, what).await;
    bare.clean()?;
    result
}

async fn run(bare: &Bare, model: &str, what: &str) -> Result<(), Failure> {
    bare.check(model).await?;
    // The smallest window Claude accepts: it compacts 33,000 tokens before it.
    let small = json!({"config": {"autoCompactWindow": "100000"}});
    let settings = match what {
        "--auto-compact" => small,
        _ => json!({}),
    };
    let mut live = Live::new(bare, model, &settings)?;
    match what {
        "--stop" => stop(&mut live).await,
        "--steer" => steer(&mut live).await,
        "--back" => back(&mut live).await,
        "--output" => output(&mut live).await,
        "--wake" => wake(&mut live).await,
        "--compact" => compact(&mut live).await,
        "--auto-compact" => auto_compact(&mut live).await,
        "--skill" => skill(&mut live, bare).await,
        "--ask" => {
            live.policy.runtime_mode = read(json!("approval-required"))?;
            ask(&mut live, bare).await
        }
        prompt => {
            let mut open = live.open(None).await?;
            live.start(&open, prompt, false).await?;
            open.follow(Until::End).await?;
            open.runtime.close().await;
            Ok(())
        }
    }
}

async fn steer(live: &mut Live) -> Result<(), Failure> {
    let mut open = live.open(None).await?;
    let sleep =
        "Run `sleep 30 && echo pear` in the foreground with your shell tool, then say done.";
    live.start(&open, sleep, false).await?;
    let turn = open.follow(Until::Command).await?;
    let title = "Another name".to_owned();
    open.runtime.apply_thread_title(&open.thread, title).await?;
    let began = std::time::Instant::now();
    let message = "Never mind the command: answer now with the word plum only.";
    println!("--- steer: {message:?}");
    let steer = SteerTurn {
        thread_id: read(json!("live-thread"))?,
        run_id: read(json!("live-run-1"))?,
        provider_thread: open.thread.clone(),
        provider_turn_id: turn.ok_or("no turn")?,
        message: TurnMessage {
            message_id: read(json!("live-steer"))?,
            text: message.to_owned(),
            attachments: Vec::new(),
            created_by: "user".into(),
            creation_source: "web".into(),
            scheduled_task_id: None,
            sender_thread_id: None,
            carried_steers: Vec::new(),
        },
        model_selection: None,
        app_context: Vec::new(),
        requeued_if_unread: false,
    };
    open.runtime.steer_turn(steer).await?;
    open.follow(Until::End).await?;
    println!("the turn ended {:?} after the steer", began.elapsed());
    let metadata = open.thread.native_metadata.as_ref();
    println!("title: {:?}", metadata.and_then(|it| it.title.clone()));
    open.runtime.close().await;
    Ok(())
}

async fn ask(live: &mut Live, bare: &Bare) -> Result<(), Failure> {
    let mut open = live.open(None).await?;
    for (name, decision) in [("allowed", "accept"), ("denied", "decline")] {
        let prompt = format!("Run `touch {name}.txt` with your shell tool once, then say done.");
        live.start(&open, &prompt, false).await?;
        let request = open.question().await?;
        open.answer(request, decision).await?;
        open.follow(Until::End).await?;
        let made = bare.work.join(format!("{name}.txt")).exists();
        println!("{name}.txt exists: {made}");
        if made != (decision == "accept") {
            return Err(format!("the command was not {name}").into());
        }
    }
    open.runtime.close().await;
    Ok(())
}

async fn output(live: &mut Live) -> Result<(), Failure> {
    let mut open = live.open(None).await?;
    let slow = "Run `for i in 0 1 2 3 4 5 6 7 8 9; do echo line $i; sleep 1; done` in the foreground with \
        your shell tool, then say done.";
    live.start(&open, slow, false).await?;
    open.follow(Until::End).await?;
    open.runtime.close().await;
    let whole: String = (0..10).map(|line| format!("line {line}\n")).collect();
    // The CLI only says that a command runs when that takes some seconds.
    if open.printed.len() < 3 || open.printed.concat() != whole {
        return Err(format!("printed {:?}", open.printed).into());
    }
    Ok(())
}

async fn wake(live: &mut Live) -> Result<(), Failure> {
    let mut open = live.open(None).await?;
    let background = "Run `sleep 15 && echo quince` with your shell tool in the background \
        (run_in_background), and end your turn at once. When it is over, read its output and say \
        the word it printed.";
    live.start(&open, background, false).await?;
    open.follow(Until::End).await?;
    let first = std::mem::take(&mut open.said);
    println!("the turn is over and the command runs");
    if !open.runtime.has_background_work(Some(&open.thread)).await {
        return Err("no command runs after the turn".into());
    }
    let limit = std::time::Duration::from_secs(60);
    let request = tokio::time::timeout(limit, live.requests.recv()).await;
    let request = request?.ok_or("no request")?;
    let detail = request.detail.unwrap_or_default();
    println!(
        "request: {detail:?} {}",
        serde_json::to_value(&request.notification)?
    );
    live.start_by(&open, &detail, false, ("agent", "provider"))
        .await?;
    open.follow(Until::End).await?;
    let working = open.runtime.has_background_work(None).await;
    println!("work goes on: {working}");
    open.runtime.close().await;
    if working || !open.said.to_lowercase().contains("quince") {
        return Err(format!("Claude said {first:?} and then {:?}", open.said).into());
    }
    Ok(())
}

const WHICH: &str = "Which fruit did I choose? Answer with that word only, or with none.";

async fn compact(live: &mut Live) -> Result<(), Failure> {
    let mut open = live.open(None).await?;
    live.start(&open, "/compact", false).await?;
    open.follow(Until::End).await?;
    println!("nothing to compact: {}", open.compaction);
    live.start(&open, "I choose the quince. Say ok.", false)
        .await?;
    open.follow(Until::End).await?;
    live.start(&open, "/compact", false).await?;
    open.follow(Until::End).await?;
    if open.compaction["status"] != "completed" {
        return Err(format!("the compaction: {}", open.compaction).into());
    }
    live.start(&open, WHICH, false).await?;
    open.follow(Until::End).await?;
    open.runtime.close().await;
    if !open.said.to_lowercase().contains("quince") {
        return Err(format!("Claude said {:?}", open.said).into());
    }
    Ok(())
}

async fn auto_compact(live: &mut Live) -> Result<(), Failure> {
    let mut open = live.open(None).await?;
    let filler = |from: usize| -> String {
        let lines = (from..from + 900).map(|n| format!("Line {n} of a list without meaning.\n"));
        lines.collect()
    };
    for part in 0..10 {
        let prompt = format!(
            "I choose the quince. Say ok, and nothing about this list:\n{}",
            filler(part * 900)
        );
        live.start(&open, &prompt, false).await?;
        open.follow(Until::End).await?;
        if open.compaction["status"] == "completed" {
            break;
        }
    }
    if open.compaction["status"] != "completed" {
        return Err(format!("the compaction: {}", open.compaction).into());
    }
    live.start(&open, WHICH, false).await?;
    open.follow(Until::End).await?;
    open.runtime.close().await;
    if !open.said.to_lowercase().contains("quince") {
        return Err(format!("Claude said {:?}", open.said).into());
    }
    Ok(())
}

async fn skill(live: &mut Live, bare: &Bare) -> Result<(), Failure> {
    let folder = bare.work.join(".claude/skills/fruit");
    std::fs::create_dir_all(&folder)?;
    let text = "---\ndescription: Names a fruit\ndisable-model-invocation: true\n---\n\
        Use no tools. Answer with the word quince and then this word: $ARGUMENTS\n";
    std::fs::write(folder.join("SKILL.md"), text)?;
    let mut open = live.open(None).await?;
    live.start(&open, "Please use $fruit pie", false).await?;
    open.follow(Until::End).await?;
    open.runtime.close().await;
    let said = open.said.to_lowercase();
    if !said.contains("quince") || !said.contains("pie") {
        return Err(format!("Claude said {said:?}").into());
    }
    Ok(())
}

async fn back(live: &mut Live) -> Result<(), Failure> {
    let which = "Which fruit did I choose? Answer with that word only, or with none.";
    let mut open = live.open(None).await?;
    live.start(&open, "I choose the plum. Say ok.", false)
        .await?;
    open.follow(Until::End).await?;
    let first = open.turn.clone().ok_or("no turn")?;
    live.start(
        &open,
        "I changed my mind: I choose the pear. Say ok.",
        false,
    )
    .await?;
    open.follow(Until::End).await?;
    let second = open.turn.clone().ok_or("no turn")?;

    let checkpoint = read(json!("live-checkpoint"))?;
    let turns = vec![first.clone(), second];
    let to_first = RollbackTarget::Turn {
        checkpoint,
        run_ordinal: 1,
        turn: Box::new(first),
        message: None,
    };
    let checkpoint = read(json!("live-checkpoint"))?;
    let to_start = RollbackTarget::ThreadStart { checkpoint };
    for (target, expected) in [(to_first, "plum"), (to_start, "none")] {
        println!("--- back to where the answer is {expected}");
        let input = RollbackThread {
            provider_thread: open.thread.clone(),
            target,
            turns: turns.clone(),
        };
        open.thread = open.runtime.rollback_thread(input).await?.provider_thread;
        if expected == "none" {
            // As the server counts the turns of a new conversation.
            live.turns = 0;
        }
        live.start(&open, which, false).await?;
        open.follow(Until::End).await?;
        if !open.said.to_lowercase().contains(expected) {
            return Err(format!("Claude said {:?}", open.said).into());
        }
    }
    open.runtime.close().await;
    Ok(())
}

async fn stop(live: &mut Live) -> Result<(), Failure> {
    let mut open = live.open(None).await?;
    let sleep =
        "Run `sleep 45 && echo pear` in the foreground with your shell tool, then say done.";
    live.start(&open, sleep, false).await?;
    let turn = open.follow(Until::Command).await?;
    // It shows while Claude still writes it.
    tokio::time::sleep(std::time::Duration::from_secs(3)).await;
    let began = std::time::Instant::now();
    open.runtime
        .interrupt_turn(InterruptTurn {
            provider_thread: open.thread.clone(),
            provider_turn_id: turn.ok_or("no turn")?,
            request_runtime_restart: false,
        })
        .await?;
    println!("interrupted in {:?}", began.elapsed());
    open.follow(Until::End).await?;

    let which = "Which word would that command have printed? Answer with that word only.";
    live.start(&open, which, false).await?;
    open.follow(Until::End).await?;

    let again = "Now run `sleep 4 && echo plum` in the foreground, then say which word it printed.";
    live.start(&open, again, false).await?;
    open.follow(Until::Command).await?;
    open.runtime.close().await;
    println!("the session is closed, as when the server stops");

    let mut open = live.open(Some(open.thread)).await?;
    live.start(&open, "", true).await?;
    open.follow(Until::End).await?;
    open.runtime.close().await;
    Ok(())
}
