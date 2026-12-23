//! `FeedbackService.submit` and the two ways `FeedbackStore` takes a report:
//! kept at once, or shown to the user in a card first.

use async_trait::async_trait;
use serde_json::{Value, json};
use talia_app::{Need, Want};
use talia_contracts::ServerSettingsFullWireAgentFeedbackMode as Mode;
use talia_kernel::{
    AgentFeedback, Dispatcher, Env, FeedbackDraft, FeedbackRefusal, FeedbackThread,
    ProviderSnapshots, Reads, RecordFilter, SettingsReader,
};
use talia_model::{Command, InternalCommand, RecordField};
use talia_prims::DateTimeUtc;
use talia_store::Store;
use talia_store::rusqlite::params;

use crate::{scrub, subject, trace};

/// Cards per turn, and reports nobody asked for.
const PER_TURN: i64 = 3;
const OUTSIDE_TURNS_PER_HOUR: i64 = 10;
const FIELD: usize = 300;

const OFF: &str =
    "Agent feedback is off. Turn it on in T3 Code under Settings > Maintenance, then try again.";
const NO_CARD: &str = "A report the user asks for is shown to them for approval in their thread, and this call has no active thread turn, so nothing was sent.";
const WAITS: &str = "The user sees this report in a card and chooses there whether to send it and whether to include the conversation. Nothing is sent until they do, and you will not learn their choice. Do not wait for it or send it another way. Call again only if the user asks to change it; that shows a new card.";

pub(crate) struct Submit {
    pub env: Need<Env>,
    pub store: Need<Store>,
    pub reads: Need<dyn Reads>,
    pub dispatcher: Need<dyn Dispatcher>,
    pub settings: Need<dyn SettingsReader>,
    /// Which harness a run used.
    pub providers: Want<dyn ProviderSnapshots>,
    /// A limit is checked and used up as one.
    pub limits: tokio::sync::Mutex<()>,
    pub offered: bool,
}

/// What both ways of a report share.
struct Fields {
    id: String,
    kind: String,
    subject: String,
    expected: String,
    actual: String,
    workaround: String,
}

fn invalid(message: impl Into<String>) -> FeedbackRefusal {
    FeedbackRefusal::Invalid(message.into())
}

fn not_saved(error: impl std::fmt::Display) -> FeedbackRefusal {
    tracing::warn!(%error, "a feedback report could not be saved");
    FeedbackRefusal::Failed("Could not save agent feedback.".to_owned())
}

/// What the machine itself says of its user, which no report may hold.
fn machine() -> [String; 3] {
    let home = std::env::home_dir().unwrap_or_default();
    let home = home.to_string_lossy().into_owned();
    let user = std::env::var("USER").unwrap_or_default();
    let host = std::fs::read_to_string("/proc/sys/kernel/hostname");
    #[cfg(target_os = "macos")]
    let host = host.or_else(|_| talia_mac::host_name());
    let host = host.unwrap_or_default();
    [home, user, host.trim().to_owned()]
}

#[async_trait]
impl AgentFeedback for Submit {
    fn offered(&self) -> bool {
        self.offered
    }

    async fn submit(&self, draft: FeedbackDraft) -> Result<Value, FeedbackRefusal> {
        let text = |key: &str| draft.input[key].as_str().unwrap_or_default();
        let requested = draft.input["userRequested"] == true;
        // The setting is about agents. While they are offered nothing, the web
        // app hides it, so it does not hold up a person's `talia feedback`.
        let mode = match draft.from_cli && !self.offered {
            true => Mode::Auto,
            false => self.settings.get().current().agent_feedback.mode,
        };
        match mode {
            Mode::Off => return Err(invalid(OFF)),
            Mode::OnRequest if !requested => {
                return Err(invalid(if draft.from_cli {
                    "Agent feedback is set to When I ask: ask your agent in a thread to send it, so you can approve what is sent."
                } else {
                    "Agent feedback is set to When I ask: send a report only when the user asks for one."
                }));
            }
            _ => {}
        }
        let subject = subject::resolve(text("subject"), &draft.tool_names);
        if requested && draft.thread.is_none() {
            return Err(invalid(NO_CARD));
        }
        let mut sensitive: Vec<String> = draft
            .thread
            .iter()
            .flat_map(|thread| {
                std::iter::once(thread.id.to_string()).chain(thread.private.iter().cloned())
            })
            .collect();
        sensitive.extend(machine());
        let clean = |key: &str| scrub::scrub(text(key), &sensitive, FIELD).0;
        let fields = Fields {
            id: self.env.get().uuids.v7().to_string(),
            kind: text("kind").to_owned(),
            subject,
            expected: clean("expected"),
            actual: clean("actual"),
            workaround: clean("workaround"),
        };
        match (requested, &draft.thread) {
            (true, Some(thread)) => {
                let turns = draft.input["turns"].as_u64().unwrap_or(1);
                let turns = usize::try_from(turns).unwrap_or(usize::MAX);
                self.show(fields, thread, turns, &sensitive, &draft.tool_names)
                    .await
            }
            _ => self.keep_unasked(fields, &draft).await,
        }
    }
}

impl Submit {
    /// A report nobody has to approve. talia has no telemetry, so it stays
    /// here, as upstream's does with telemetry off.
    async fn keep_unasked(
        &self,
        fields: Fields,
        draft: &FeedbackDraft,
    ) -> Result<Value, FeedbackRefusal> {
        let thread = draft.thread.as_ref();
        let thread_id = thread.map(|thread| thread.id.to_string());
        let run = thread.and_then(|thread| thread.active_run_id.as_ref());
        let run = run.map(ToString::to_string);
        let now = DateTimeUtc::now(self.env.get().clock.as_ref());
        let since = now
            .checked_add_millis(-3_600_000)
            .unwrap_or(now)
            .format_iso();
        let now = now.format_iso();
        let source = if draft.from_cli { "cli" } else { "mcp" };
        let mut answer = json!({
            "kind": fields.kind,
            "subject": fields.subject,
            "expected": fields.expected,
            "actual": fields.actual,
            "workaround": fields.workaround,
            "userRequested": false,
            "source": source,
            "id": fields.id,
            "threadId": thread_id,
            "createdAt": now,
            "sent": false,
            "trace": null,
        });
        // Upstream leaves the note out for its command, which may send.
        if !draft.from_cli || !self.offered {
            answer["note"] = "Saved locally. Nothing was sent.".into();
        }
        let _one_at_a_time = self.limits.lock().await;
        let written = self.store.get().write(move |tx| {
            let (count, limit): (i64, i64) = match &run {
                Some(run) => (
                    tx.query_row(
                        "SELECT COUNT(*) FROM agent_feedback
                         WHERE run_id = ?1 AND user_requested = 0",
                        [run],
                        |row| row.get(0),
                    )?,
                    PER_TURN,
                ),
                None => (
                    tx.query_row(
                        "SELECT COUNT(*) FROM agent_feedback
                         WHERE run_id IS NULL AND created_at > ?1",
                        [&since],
                        |row| row.get(0),
                    )?,
                    OUTSIDE_TURNS_PER_HOUR,
                ),
            };
            if count >= limit {
                return Ok(Some(run.is_some()));
            }
            tx.execute(
                "INSERT INTO agent_feedback (id, thread_id, run_id, created_at, kind, subject,
                   expected, actual, workaround, user_requested, trace, source, error_code, sent)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, 0, NULL, ?10, NULL, 0)",
                params![
                    fields.id,
                    thread_id,
                    run,
                    now,
                    fields.kind,
                    fields.subject,
                    fields.expected,
                    fields.actual,
                    fields.workaround,
                    source
                ],
            )?;
            Ok::<_, talia_store::Error>(None)
        });
        match written.await.map_err(not_saved)? {
            None => Ok(answer),
            Some(true) => Err(invalid(
                "This turn already sent 3 agent feedback reports; nothing was sent.",
            )),
            Some(false) if !self.offered => Err(invalid(
                "This machine already kept 10 feedback reports outside a turn in the last hour; this one was not kept.",
            )),
            Some(false) => Err(invalid(
                "This machine already sent 10 agent feedback reports outside a turn in the last hour; nothing was sent.",
            )),
        }
    }

    /// Shows the report in the running turn. Nothing is kept until the user
    /// answers the card, and both traces are made now, so that the card shows
    /// what each choice keeps.
    async fn show(
        &self,
        fields: Fields,
        thread: &FeedbackThread,
        turns: usize,
        sensitive: &[String],
        tools: &[String],
    ) -> Result<Value, FeedbackRefusal> {
        let run_id = thread
            .active_run_id
            .as_ref()
            .ok_or_else(|| invalid(NO_CARD))?;
        let filter = RecordFilter {
            turn_item_types: Some(trace::ITEM_TYPES.to_vec()),
            ..RecordFilter::default()
        };
        let wanted = [RecordField::Runs, RecordField::TurnItems];
        let reads = self.reads.get();
        let records = reads.thread_records(&thread.id, &wanted, filter).await;
        let records = records.map_err(not_saved)?;
        let run = records.runs.iter().find(|run| &run.id == run_id);
        let root = run.and_then(|run| run.root_node_id.as_ref());
        let root = root.ok_or_else(|| invalid(NO_CARD))?;
        let values = |items: Result<Value, serde_json::Error>| match items {
            Ok(Value::Array(items)) => Ok(items),
            Ok(_) => Ok(Vec::new()),
            Err(error) => Err(not_saved(error)),
        };
        let runs = values(serde_json::to_value(&records.runs))?;
        let items = values(serde_json::to_value(&records.turn_items))?;
        let providers = self.providers.get();
        let providers = providers.map(|providers| providers.current());
        let providers = providers.unwrap_or_default();
        let names_built_ins = |instance: &str| {
            providers.iter().any(|provider| {
                provider.instance_id.as_str() == instance
                    && matches!(provider.driver.as_str(), "claudeAgent" | "codex")
            })
        };
        let build = |with_text| {
            trace::build(&trace::Input {
                runs: &runs,
                items: &items,
                turns,
                with_text,
                sensitive,
                tools,
                names_built_ins: &names_built_ins,
                submitting_run: run_id.as_str(),
            })
        };
        let (outline, conversation) = (build(false), build(true));
        let mut command = json!({
            "type": "feedback_request.record",
            "commandId": format!("feedback-request:{}:pending", fields.id),
            "threadId": thread.id,
            "runId": run_id,
            "nodeId": root,
            "turnItemId": format!("turn-item:feedback-request:{}", fields.id),
            "preview": {
                "kind": fields.kind,
                "subject": fields.subject,
                "expected": fields.expected,
                "actual": fields.actual,
                "workaround": fields.workaround,
                "trace": outline,
            },
            "feedbackStatus": "pending",
        });
        if conversation["textTurns"].as_u64().unwrap_or(0) > 0 {
            command["conversationTrace"] = conversation;
        }
        let command: InternalCommand = serde_json::from_value(command).map_err(not_saved)?;
        let _one_at_a_time = self.limits.lock().await;
        // Read under the lock, as another card may have come meanwhile.
        let filter = RecordFilter {
            turn_item_types: Some(vec!["feedback_request"]),
            ..RecordFilter::default()
        };
        let wanted = [RecordField::TurnItems];
        let now = reads.thread_records(&thread.id, &wanted, filter).await;
        let cards = values(serde_json::to_value(&now.map_err(not_saved)?.turn_items))?;
        let of_run = cards.iter().filter(|item| item["runId"] == run_id.as_str());
        if i64::try_from(of_run.count()).unwrap_or(i64::MAX) >= PER_TURN {
            return Err(invalid(
                "This turn already showed the user 3 agent feedback reports to approve; nothing was shown.",
            ));
        }
        let dispatcher = self.dispatcher.get();
        let done = dispatcher.dispatch(Command::from(command), Default::default());
        done.await.map_err(not_saved)?;
        Ok(json!({ "status": "awaiting_approval", "note": WAITS }))
    }
}
