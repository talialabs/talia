//! The effect `thread-title.generate` (`ThreadTitleRegenerationService.ts`): a
//! model is asked for the thread's title, and `thread.title.regeneration.complete`
//! says what came of it. When it fails, the title the thread was created with
//! stays.

pub mod claude;
pub mod context;
pub mod links;
pub mod prompt;
pub mod writer;
mod writers;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::Duration;

use async_trait::async_trait;
use regex::Regex;
use serde_json::{Value, json};
use talia_app::{Need, Registry, ServerOptions, Want};
use talia_contracts::{
    OrchestrationV2Actor, OrchestrationV2AppThreadForkedFrom,
    OrchestrationV2ConversationMessageRole, OrchestrationV2CreationSource,
    OrchestrationV2ThreadHistoryOrigin,
};
use talia_kernel::{
    Cause, DispatchError, DispatchOptions, Dispatcher, DriverList, EffectError, EffectHandler,
    EffectRequest, Env, LinkSubjects, OrchestrationRegistry, PendingEffect, ProjectFolders,
    ReadError, Reads, RecordFilter, SettingsReader, TextGenerator, TextQuestion, TitleKind, cause,
};
use talia_model::*;
use talia_prims::js;
use talia_rules::is_attachment_only_bootstrap_prompt;
use talia_shell::ProjectShells;
use tokio_util::sync::CancellationToken;

pub use claude::ClaudeTitles;
pub use prompt::ForkSource;
use prompt::PromptInput;
pub(crate) use writers::{Health, Writers, invalid};

/// Bounds all attempts at a first title: runners otherwise wait minutes each.
const INITIAL_TIMEOUT: Duration = Duration::from_secs(45);
const JSON_SCHEMA: &str = r#"{"type":"object","properties":{"title":{"type":"string"},"needsRefinement":{"type":"boolean"}},"required":["title","needsRefinement"],"additionalProperties":false}"#;
const RETRIES: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(4)];
const MAX_FAILURE: usize = 300;

/// What a title is asked from.
#[derive(Clone, Debug)]
pub struct TitleRequest {
    /// The provider instance's entry in the settings, `null` for a built-in one.
    pub instance: Value,
    pub selection: ModelSelection,
    pub project: Option<String>,
    pub cwd: String,
    pub message: String,
    pub project_title: Option<String>,
    /// Set when an existing title is written again.
    pub previous_title: Option<String>,
    pub fork_source: Option<ForkSource>,
    /// The attachments as stored.
    pub attachments: Vec<Value>,
    pub instructions: Option<String>,
    /// What the pull requests and issues linked in the message say
    /// ([`links::resolve`]).
    pub linked_context: Option<String>,
}

/// Upstream's `TextGenerationError.detail`.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct TitleError(pub String);

#[async_trait]
pub trait TitleGenerator: Send + Sync {
    /// Whether it writes for instances of this driver.
    fn writes(&self, driver: &str) -> bool {
        driver == "claudeAgent"
    }
    async fn generate(&self, request: TitleRequest) -> Result<String, TitleError>;
}

/// Everybody who can write is asked the same way.
#[async_trait]
impl<T: TextGenerator> TitleGenerator for T {
    fn writes(&self, driver: &str) -> bool {
        TextGenerator::writes(self, driver)
    }

    async fn generate(&self, request: TitleRequest) -> Result<String, TitleError> {
        let prompt = prompt::build(&PromptInput {
            message: &request.message,
            project_title: request.project_title.as_deref(),
            previous_title: request.previous_title.as_deref(),
            fork_source: request.fork_source.as_ref(),
            attachments: &request.attachments,
            instructions: request.instructions.as_deref(),
            linked_context: request.linked_context.as_deref(),
        });
        let question = TextQuestion {
            instance: request.instance,
            selection: request.selection,
            project: request.project,
            cwd: request.cwd,
            prompt,
            attachments: request.attachments,
            schema: JSON_SCHEMA,
            for_title: true,
        };
        let answer = self.ask(&question).await.map_err(TitleError)?;
        let refinement = answer.get("needsRefinement");
        if refinement.is_some_and(|value| !value.is_boolean()) {
            return Err(invalid(&question));
        }
        let title = answer.get("title").and_then(Value::as_str);
        let title = prompt::sanitize(title.ok_or_else(|| invalid(&question))?);
        // Some models echo the key of the schema.
        if js::to_lower_case(&title) == "title" {
            return Err(TitleError(
                "The model returned the placeholder title \"title\".".to_owned(),
            ));
        }
        Ok(title)
    }
}

/// What the service reads and writes.
pub struct TitleServices {
    pub reads: Arc<dyn Reads>,
    pub dispatcher: Arc<dyn Dispatcher>,
    pub settings: Arc<dyn SettingsReader>,
    pub folders: Arc<dyn ProjectFolders>,
    /// For the project's name, which titles leave out.
    pub shells: Option<Arc<dyn ProjectShells>>,
    /// Reads the pull requests and issues a message links.
    pub links: Option<Arc<dyn LinkSubjects>>,
}

pub struct Titles {
    pub services: TitleServices,
    pub generator: Arc<dyn TitleGenerator>,
}

enum Outcome {
    Renamed(String),
    Unchanged,
    Failed(String),
}

#[derive(Debug, thiserror::Error)]
enum Failure {
    #[error(transparent)]
    Generation(#[from] TitleError),
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error("{0}")]
    Other(Cause),
}

impl Failure {
    /// An auth, permission or quota refusal fails the same way every time.
    fn can_retry(&self) -> bool {
        static REFUSAL: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r"(?i)(?-u:\b)(?:40[13]|forbidden|unauthori[sz]ed|quota|usage limit)(?-u:\b)",
            )
            .expect("a pattern")
        });
        !matches!(self, Self::Generation(error) if REFUSAL.is_match(&error.0))
    }

    /// The reason the user sees for a title they asked for.
    fn message(&self) -> String {
        let detail = match self {
            Self::Generation(error) => js::trim_end(&error.0),
            _ => "",
        };
        if detail.is_empty() {
            return "Title generation failed.".to_owned();
        }
        let line = js::trim_start(detail.rsplit('\n').next().unwrap_or_default());
        if js::utf16_len(line) <= MAX_FAILURE {
            return line.to_owned();
        }
        format!("{}…", prompt::head(line, MAX_FAILURE - 1))
    }
}

impl Titles {
    /// Writes the title `request_id` asked for, unless another request has
    /// taken its place.
    pub async fn execute(
        &self,
        thread_id: &ThreadId,
        request_id: &CommandId,
        kind: &TitleKind,
    ) -> Result<(), DispatchError> {
        let initial = matches!(kind, TitleKind::Initial { .. });
        let attempts = async {
            let mut retries = RETRIES.iter().take(if initial { 2 } else { 0 });
            loop {
                match self.outcome(thread_id, request_id, kind).await {
                    Err(error) if error.can_retry() => match retries.next() {
                        Some(delay) => tokio::time::sleep(*delay).await,
                        None => return Err(error),
                    },
                    done => return done,
                }
            }
        };
        let done = if initial {
            tokio::time::timeout(INITIAL_TIMEOUT, attempts)
                .await
                .unwrap_or_else(
                    |_| Err(TitleError("Timed out after 45 seconds.".to_owned()).into()),
                )
        } else {
            attempts.await
        };
        let outcome = match done {
            Ok(Some(outcome)) => outcome,
            Ok(None) => return Ok(()),
            Err(error) => {
                tracing::warn!(%thread_id, %request_id, %error, "Thread title generation failed");
                Outcome::Failed(error.message())
            }
        };
        self.complete(thread_id, request_id, initial, outcome).await
    }

    async fn complete(
        &self,
        thread_id: &ThreadId,
        request_id: &CommandId,
        initial: bool,
        outcome: Outcome,
    ) -> Result<(), DispatchError> {
        let mut command = json!({
            "type": "thread.title.regeneration.complete",
            "commandId": format!("{request_id}:title-complete"),
            "threadId": thread_id,
            "requestId": request_id,
        });
        if let Outcome::Renamed(title) = &outcome {
            command["title"] = json!(title);
        }
        if !initial {
            command["outcome"] = match &outcome {
                Outcome::Renamed(_) => json!({ "status": "renamed" }),
                Outcome::Unchanged => json!({ "status": "unchanged" }),
                Outcome::Failed(message) => json!({ "status": "failed", "message": message }),
            };
        }
        let command: ClientCommand = match serde_json::from_value(command) {
            Ok(command) => command,
            // Only a title the contract does not take: the seed title stays.
            Err(error) => {
                tracing::warn!(%thread_id, %error, "a generated title could not be written");
                return Ok(());
            }
        };
        self.services
            .dispatcher
            .dispatch(command.into(), DispatchOptions::default())
            .await?;
        Ok(())
    }

    /// `None` when the request is no longer the thread's.
    async fn outcome(
        &self,
        thread_id: &ThreadId,
        request_id: &CommandId,
        kind: &TitleKind,
    ) -> Result<Option<Outcome>, Failure> {
        let filter = match kind {
            TitleKind::Initial { message_id } => RecordFilter {
                message_ids: Some(vec![message_id.clone()]),
                ..RecordFilter::default()
            },
            TitleKind::Regenerate => conversation(),
        };
        let records = self
            .services
            .reads
            .thread_records(thread_id, &[RecordField::Messages], filter)
            .await?;
        let thread = &records.thread;
        let requested = thread.title_regeneration.as_ref().and_then(Option::as_ref);
        if requested.is_none_or(|r| r.request_id != *request_id) {
            return Ok(None);
        }
        let project = thread.project_id.clone();
        let folder = self.services.folders.workspace_root(&project).await;
        let Some(folder) = folder.map_err(Failure::Other)? else {
            return Ok(Some(Outcome::Failed(
                "This thread's project no longer exists.".to_owned(),
            )));
        };

        let settled = records.messages.iter().filter(|m| !m.streaming);
        let (message, attachments) = match kind {
            TitleKind::Initial { message_id } => {
                let mut found = settled.filter(|m| m.id == *message_id);
                match found.next() {
                    Some(m) if is_attachment_only_bootstrap_prompt(&m.text) => {
                        (String::new(), stored(&m.attachments))
                    }
                    Some(m) => (m.text.clone(), stored(&m.attachments)),
                    None => (String::new(), Vec::new()),
                }
            }
            TitleKind::Regenerate => {
                let all: Vec<_> = settled.map(title_message).collect();
                let context = context::format(&all);
                (context.message, context.attachments)
            }
        };
        let fork_source = self.fork_source(thread).await?;
        if message.is_empty() && attachments.is_empty() && fork_source.is_none() {
            return Ok(Some(Outcome::Failed(
                "This thread has no messages to title yet.".to_owned(),
            )));
        }

        let settings = serde_json::to_value(&*self.services.settings.current())
            .map_err(|error| Failure::Other(cause(error)))?;
        let typed = self.services.settings.current();
        let writer = {
            let writes = |driver: &str| self.generator.writes(driver);
            writer::choose(&typed, &settings, project.as_str(), None, &writes)?
        };
        let overrides = &settings["projectSettingsOverrides"][project.as_str()];
        let instructions = { overrides.get("threadTitleInstructions") }
            .or_else(|| settings.get("threadTitleInstructions"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        // Storage cleanup removes worktrees but keeps the path.
        let worktree = thread.worktree_path.as_ref().map(|p| p.as_str().to_owned());
        let cwd = match worktree {
            Some(path) if tokio::fs::try_exists(&path).await.unwrap_or(false) => path,
            _ => folder,
        };
        let previous_title =
            matches!(kind, TitleKind::Regenerate).then(|| thread.title.as_str().to_owned());
        let linked_context = match &self.services.links {
            Some(subjects) => links::resolve(subjects.as_ref(), &cwd, &message).await,
            None => None,
        };
        let title = self
            .generator
            .generate(TitleRequest {
                instance: writer.instance,
                selection: writer.selection,
                project: Some(project.as_str().to_owned()),
                cwd,
                message,
                project_title: self.project_title(&project).await,
                previous_title: previous_title.clone(),
                fork_source,
                attachments,
                instructions,
                linked_context,
            })
            .await?;
        let trimmed = js::trim(&title);
        let unchanged = trimmed == "New thread"
            || previous_title.is_some_and(|previous| trimmed == js::trim(&previous));
        Ok(Some(if unchanged {
            Outcome::Unchanged
        } else {
            Outcome::Renamed(title)
        }))
    }

    async fn project_title(&self, project: &ProjectId) -> Option<String> {
        let projects = self.services.shells.as_ref()?.list().await.ok()?;
        let found = projects.into_iter().find(|p| p.id == *project)?;
        Some(found.title.as_str().to_owned())
    }

    /// The conversation a fork was made from: a fork has no messages of its
    /// own, so its subject is in the history it inherited.
    async fn fork_source(&self, thread: &Thread) -> Result<Option<ForkSource>, Failure> {
        let mut title = None;
        let mut history: Vec<Vec<context::Message>> = Vec::new();
        let mut seen = HashSet::from([thread.id.clone()]);
        let mut current = thread.clone();
        while let Some(OrchestrationV2AppThreadForkedFrom::Run(from)) = &current.forked_from {
            let side_chat = current.lineage.side_chat.flatten() == Some(true);
            if side_chat || !seen.insert(from.thread_id.clone()) {
                break;
            }
            let read = self.services.reads.thread_records(
                &from.thread_id,
                &[RecordField::Messages, RecordField::Runs],
                conversation(),
            );
            let source = match read.await {
                Ok(source) => source,
                // A deleted source should not cost the fork its title.
                Err(ReadError::NotFound(_)) => return Ok(None),
                Err(error) => return Err(error.into()),
            };
            // The runs that were not rolled back before the fork.
            let ordinals: HashMap<&RunId, _> = source
                .runs
                .iter()
                .filter(|run| {
                    run.status != RunStatus::RolledBack
                        || run.completed_at.is_none_or(|at| at >= current.created_at)
                })
                .map(|run| (&run.id, run.ordinal))
                .collect();
            let Some(fork_ordinal) = ordinals.get(&from.run_id) else {
                break;
            };
            let imported = source.thread.history_origin.flatten()
                == Some(OrchestrationV2ThreadHistoryOrigin::V1Import);
            let inherited = source.messages.iter().filter(|message| {
                !message.streaming
                    && match &message.run_id {
                        None => imported,
                        Some(run) => ordinals.get(run).is_some_and(|o| o <= fork_ordinal),
                    }
            });
            history.push(inherited.map(title_message).collect());
            title.get_or_insert_with(|| source.thread.title.as_str().to_owned());
            current = source.thread.clone();
        }
        history.reverse();
        let context = context::format(&history.concat());
        Ok(title
            .filter(|_| !context.message.is_empty())
            .map(|title| ForkSource {
                title,
                history: context.message,
            }))
    }
}

fn conversation() -> RecordFilter {
    RecordFilter {
        message_roles: Some(vec!["user", "assistant"]),
        ..RecordFilter::default()
    }
}

fn stored(attachments: &[ChatAttachment]) -> Vec<Value> {
    attachments.iter().map(|a| json!(a)).collect()
}

fn title_message(message: &Message) -> context::Message {
    let role = match message.role {
        OrchestrationV2ConversationMessageRole::User => context::Role::User,
        OrchestrationV2ConversationMessageRole::Assistant => context::Role::Assistant,
        _ => context::Role::System,
    };
    context::Message {
        role,
        text: message.text.clone(),
        attachments: stored(&message.attachments),
        automated: message.created_by == OrchestrationV2Actor::Agent
            && message.creation_source == OrchestrationV2CreationSource::Server,
    }
}

/// The handler as the server runs it, with its services connected at first use.
struct Handler {
    reads: Need<dyn Reads>,
    dispatcher: Need<dyn Dispatcher>,
    env: Need<Env>,
    options: Need<ServerOptions>,
    settings: Want<dyn SettingsReader>,
    folders: Want<dyn ProjectFolders>,
    shells: Want<dyn ProjectShells>,
    links: Want<dyn LinkSubjects>,
    drivers: Need<DriverList>,
    health: Health,
    titles: OnceLock<Titles>,
}

impl Handler {
    fn titles(&self) -> Option<&Titles> {
        if let Some(titles) = self.titles.get() {
            return Some(titles);
        }
        let services = TitleServices {
            reads: Arc::clone(self.reads.get()),
            dispatcher: Arc::clone(self.dispatcher.get()),
            settings: Arc::clone(self.settings.get()?),
            folders: Arc::clone(self.folders.get()?),
            shells: self.shells.get().map(Arc::clone),
            links: self.links.get().map(Arc::clone),
        };
        let (options, env) = (self.options.get(), self.env.get());
        let generator = Writers::of_this_server(options, env, self.drivers.get(), &self.health);
        Some(self.titles.get_or_init(|| Titles {
            services,
            generator: Arc::new(generator),
        }))
    }
}

#[async_trait]
impl EffectHandler for Handler {
    async fn execute(
        &self,
        effect: &PendingEffect,
        _will_retry: bool,
        cancelled: CancellationToken,
    ) -> Result<(), EffectError> {
        let EffectRequest::TitleGenerate { kind } = &effect.request else {
            return Ok(());
        };
        let failed = |message: String, cause: Option<Cause>| EffectError {
            message,
            retry: true,
            cause,
        };
        let Some(titles) = self.titles() else {
            let message = "Settings or projects are not available on this server yet.";
            return Err(failed(message.to_owned(), None));
        };
        tokio::select! {
            () = cancelled.cancelled() => Ok(()),
            done = titles.execute(&effect.thread_id, &effect.command_id, kind) => {
                done.map_err(|error| failed(error.to_string(), Some(cause(error))))
            }
        }
    }
}

pub(crate) fn register(app: &mut Registry) {
    let handler = Handler {
        reads: app.needs(),
        dispatcher: app.needs(),
        env: app.needs(),
        options: app.needs(),
        settings: app.wants(),
        folders: app.wants(),
        shells: app.wants(),
        links: app.wants(),
        drivers: app.needs(),
        health: Health::of(app),
        titles: OnceLock::new(),
    };
    app.effect("thread-title.generate", Arc::new(handler));
}
