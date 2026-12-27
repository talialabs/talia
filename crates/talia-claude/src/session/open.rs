//! Starting a turn, and the CLI it runs on (`startTurn` and `openQuery`).

use std::any::Any;
use std::collections::HashSet;
use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Map, Value};
use talia_agent_scope::{AgentScopes, Launch};
use talia_claude_cli::command::is_script;
use talia_claude_cli::{Env, Error, HookMatcher, Messages, Options, PermissionMode, Query};
use talia_claude_events::{OpenedProcess, ProcessId, Turn, TurnError, can_suggest_prompt};
use talia_contracts::OrchestrationV2AppThreadLineageRelationshipToParent as Relation;
use talia_kernel::{Cause, cause};
use talia_model::ThreadId;
use talia_prims::js;
use talia_provider::failure::UserFacing;
use talia_provider::{AdapterError, MCP_SERVER, RuntimePolicy, StartTurn, find_cause};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::permissions::Handler;
use super::{Live, Shared, TEN_SECONDS, compaction, history, required_native_id};
use crate::adapter::{Adapter, driver, protocol};
use crate::catalog::{Catalog, Selection};
use crate::chrome;
use crate::exit::Exit;
use crate::launch::{self, LaunchError};
use crate::lookup::{adopt_task_list, task_list_id};
use crate::mcp::Mcp;
use crate::native::Recorded;
use crate::old_names::{self, Carried, Told};
use crate::policy::{PolicyKey, QueryPolicy, permission_mode, query_policy};
use crate::prompt::{Budget, Draft, PromptError, compose, resume_message, with_effort};
use crate::query_options;
use crate::settings::{Availability, ClaudeSettings, Instance, sdk_settings, set, var};
use crate::skills::{self, Skills};
use crate::tail;

#[derive(Clone, Debug, thiserror::Error)]
#[error(
    "Claude is still running background agents or commands, and this model or setting change would end them. Wait for them to finish, or press Stop, then send the message again."
)]
struct BackgroundWorkBlocksReplacement;

/// A native thread whose CLI was closed for a new one that has not come: with
/// it goes what the old one still ran, also when the turn is stopped meanwhile.
struct Lost<'a> {
    session: &'a Arc<Shared>,
    native: Option<&'a str>,
}

impl Drop for Lost<'_> {
    fn drop(&mut self) {
        if let Some(native) = self.native {
            let abandon =
                |state: &mut super::State, now| state.events.abandon_background(native, now);
            self.session.update(abandon);
        }
    }
}

/// How long a turn waits to hear whether Claude in Chrome is there.
const CHROME_WAIT: Duration = Duration::from_millis(250);
/// The CLI waits up to 30 s for each server.
const REGISTRATION: Duration = Duration::from_secs(90);
/// On a busy machine a CLI takes a minute to start.
const BOOT: Duration = Duration::from_secs(5 * 60);

/// `ClaudeMcpRegistrationTimeoutError`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
enum RegistrationTimeout {
    #[error(
        "Claude timed out while starting up. Retry the turn; if it keeps failing, check Claude and the server logs."
    )]
    Initialize,
    #[error(
        "Another MCP server in Claude's configuration is called `talia`, which is the name of talia's own, and talia's did not start. If you added it, give it another name. If not, send the message again; if it keeps failing, check the server logs."
    )]
    NameTaken,
    #[error(
        "Claude timed out while registering its MCP tools. Retry the turn; if it keeps failing, check Claude and the server logs."
    )]
    Register,
}

/// Of an error with a reason that was written for the user, only that: whoever
/// shows the failed turn shows this text and no other's
/// (`knownProviderFailureMessage`).
fn for_the_user(error: Cause) -> Cause {
    let at = &*error;
    let exit = find_cause::<Exit>(at).filter(|exit| !matches!(exit, Exit::Other(_)));
    let known = exit
        .map(ToString::to_string)
        .or_else(|| Some(find_cause::<LaunchError>(at)?.to_string()))
        .or_else(|| Some(find_cause::<RegistrationTimeout>(at)?.to_string()))
        .or_else(|| Some(find_cause::<BackgroundWorkBlocksReplacement>(at)?.to_string()));
    known.map_or(error, |text| cause(UserFacing(text)))
}

/// Takes back what the session shows while a CLI starts, when the start fails
/// or nobody waits for it any more.
struct Starting<'a>(Option<&'a Arc<Shared>>);

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        if let Some(shared) = self.0 {
            shared.update(|state, now| match state.events.active_turn() {
                None => state.events.startup_phase(None, now),
                Some(_) => Default::default(),
            });
        }
    }
}

/// What a turn needs from the disk before a CLI is started for it.
#[derive(Default)]
struct Reads {
    /// Whether the CLI connects to Claude in Chrome.
    chrome: bool,
    launch_settings: Option<Map<String, Value>>,
    append_file: Option<String>,
    tool_search_override: bool,
    subagent_cache_ttl: Option<String>,
    carried: Carried,
    told: Told,
    knows_old_names: bool,
}

/// The CLI a turn was given.
struct Ready {
    process: ProcessId,
    query: Query,
    native: String,
    policy: QueryPolicy,
    cwd: Option<String>,
    launch_settings: Option<Map<String, Value>>,
}

pub(super) struct Launched {
    pub(super) query: Query,
    pub(super) messages: Messages,
    /// It ended before it was ready.
    ended: bool,
    /// The user's MCP servers it was started without.
    left_out: Vec<String>,
}

/// `isClaudeProviderContinuationTurn`: Claude woke by itself, and the turn
/// carries what it says.
fn is_continuation(input: &StartTurn) -> bool {
    input.message.created_by == "agent" && input.message.creation_source == "provider"
}

/// `canSuggestPrompt`: only after what a person wrote in the app.
fn is_subagent(input: &StartTurn) -> bool {
    input.app_thread.lineage.relationship_to_parent == Some(Relation::Subagent)
}

/// File work, off the async workers.
pub(super) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, Cause> {
    tokio::task::spawn_blocking(work).await.map_err(cause)
}

impl Shared {
    pub(super) async fn start_turn(self: &Arc<Self>, input: StartTurn) -> Result<(), AdapterError> {
        let _turns = self.turns.lock().await;
        let mut starting = Starting(Some(self));
        let mut prepared = false;
        let result = self.start(&input, &mut prepared).await;
        if result.is_ok() {
            starting.0 = None;
        }
        drop(starting);
        if result.is_err() && prepared {
            self.update(|state, now| state.events.start_failed(&input.provider_thread, now));
        }
        result.map_err(|error| AdapterError::TurnStart {
            driver: driver(),
            thread: input.thread_id,
            provider_thread: input.provider_thread.id,
            run: input.run_id,
            refused_before_prompt: false,
            cause: Some(for_the_user(error)),
        })
    }

    /// Stops a turn of an earlier run that is still open here. The runs of a
    /// thread follow each other, so nobody waits for that turn any more: a Stop
    /// can end a run before the server has read that its turn began. Upstream
    /// refuses the new turn then; here the thread goes on.
    async fn end_orphan(self: &Arc<Self>, input: &StartTurn) {
        if is_continuation(input) {
            return;
        }
        let process = {
            let mut state = self.lock();
            let orphan = state.events.active_turn().filter(|(_, turn)| {
                turn.input.thread_id == input.thread_id && turn.input.attempt_id != input.attempt_id
            });
            let Some(id) = orphan.map(|(id, _)| id.clone()) else {
                return;
            };
            tracing::warn!(turn = %id, "Claude still had the turn of an earlier run; it is stopped");
            // It is active, so this cannot fail.
            let _ = state.events.interrupt(&id);
            state.live.as_ref().map(|live| live.process)
        };
        if let Some(process) = process
            && !matches!(self.stop(process).await, Ok(true))
        {
            self.close_live().await;
        }
    }

    /// `prepared` is set once a failure shows the thread.
    async fn start(self: &Arc<Self>, input: &StartTurn, prepared: &mut bool) -> Result<(), Cause> {
        let known = required_native_id(&input.provider_thread).map_err(cause)?;
        let cwd = input.runtime_policy.cwd.clone();
        self.end_orphan(input).await;
        let native = {
            let state = self.lock();
            if let Some((active, _)) = state.events.active_turn() {
                return Err(cause(turn_error(TurnError::PreviousTurnActive(
                    active.clone(),
                ))));
            }
            state.events.native_thread_id(known).to_owned()
        };
        let list = self.adapter.host.task_list(&input.thread_id);
        self.files.set_turn(&list, cwd.as_deref());
        let continuation = is_continuation(input);
        let prompt_uuid = (!continuation).then(|| self.adapter.host.env.uuids.v4());
        let catalog = self.turn_models(&native, cwd.as_deref()).await;
        let selection = catalog.compile(&input.model_selection);
        let policy = self.policy_of(&input.runtime_policy).await?;
        let sends_text = prompt_uuid.is_some() && !input.resume;
        let mut skills = None;
        if sends_text
            && (!input.message.attachments.is_empty() || skills::has_mention(&input.message.text))
        {
            skills = Some(self.skills_in(cwd.clone()).await?);
        }
        *prepared = true;
        let prompt = if sends_text {
            let named = skills.clone();
            Some(self.compose(input, &native, &selection, named).await?)
        } else {
            None
        };

        // A plain prompt does not wait for the skills.
        let missing = prompt_uuid.is_some() && skills.is_none();
        let (ready, read) =
            tokio::join!(self.process_for(input, &native, policy, selection), async {
                match missing {
                    true => self.skills_in(cwd.clone()).await.map(Some),
                    false => Ok(None),
                }
            });
        let (ready, skills) = (ready?, read?.or(skills));
        // The turn has a selection of its own.
        self.with_live(ready.process, |live| live.pending_selection = None);
        let title = input.app_thread.title.as_str();
        // A session of before a restart left it on the thread.
        let recorded = input.provider_thread.native_metadata.as_ref();
        let recorded = recorded.and_then(|metadata| metadata.title.as_ref()?.as_ref());
        let known = self.lock().events.applied_title(&ready.native).is_some();
        if known || recorded.is_none_or(|recorded| recorded.as_str() != title) {
            self.apply_title(&ready.query, &ready.native, title).await;
        }
        let window = {
            let instance = Arc::clone(&self.adapter.instance);
            let api_model = catalog.compile(&input.model_selection).api_model_id;
            let (cwd, launch) = (ready.cwd.clone(), ready.launch_settings.clone());
            blocking(move || {
                instance.auto_compact_window(cwd.as_deref(), launch.as_ref(), &api_model)
            })
            .await?
        };

        let wanted = permission_mode(&input.runtime_policy);
        let bypass = PermissionMode::BypassPermissions;
        let may_copy = self.claim_compaction(ready.process, &ready.query).await;
        let turn = Turn {
            input: input.clone(),
            prompt_uuid: prompt_uuid.clone(),
            auto_compact_window: window,
            bypass_downgraded: wanted == bypass && ready.policy.permission_mode != bypass,
            wants_auto_mode: wanted == PermissionMode::Auto,
        };
        self.try_update(|state, now| {
            let live = state
                .live
                .as_mut()
                .filter(|live| live.process == ready.process && !live.stopping);
            let Some(live) = live else {
                return Err(match &state.last_exit {
                    Some((process, exit)) if *process == ready.process => AdapterError::Protocol {
                        driver: driver(),
                        detail: TurnError::ProcessEnded.to_string(),
                        reason: None,
                        payload: None,
                        cause: Some(Arc::new(exit.clone())),
                    },
                    _ => turn_error(TurnError::ProcessEnded),
                });
            };
            live.thread = input.thread_id.clone();
            let step = state.events.start_turn(turn, now).map_err(turn_error)?;
            Self::copy_turn(state, &input.attempt_id, may_copy);
            state.turn_models = state
                .events
                .active_turn()
                .map(|(turn, _)| (turn.clone(), Arc::clone(&catalog)));
            if let (Some(skills), Some((turn, _))) = (skills, state.events.active_turn()) {
                let thread = input.provider_thread.id.clone();
                self.adapter.turn_has_skills(thread, turn.clone(), skills);
            }
            Ok((step, ()))
        })
        .map_err(cause)?;

        self.tell_old_names().await;
        // Claude speaks already, or said all while no turn took it.
        if continuation || self.lock().events.active_turn().is_none() {
            return Ok(());
        }
        let (message, spent) = match prompt {
            Some(prompt) => (
                Some(prompt.message),
                Some((prompt.budget, prompt.delivered)),
            ),
            None => (prompt_uuid.as_ref().map(|_| resume_message()), None),
        };
        let mut sent = false;
        if let (Some(message), Some(uuid)) = (message, prompt_uuid) {
            // A CLI that ended meanwhile ends the turn with its reason.
            sent = ready.query.send(message.uuid(uuid)).is_ok();
        }
        self.update(|state, now| {
            let mut used = state.events.attachments_used(&ready.native);
            if let Some((budget, delivered)) = spent.filter(|_| sent) {
                used = (budget.bytes, budget.pages);
                if let Some(digests) = delivered {
                    state.events.app_context_offered(digests);
                }
            }
            // Every turn publishes this, also one that used nothing.
            state
                .events
                .set_attachments_used(&ready.native, used.0, used.1, now)
        });
        Ok(())
    }

    /// `queryPolicyForTurn`. Only full access depends on the settings files,
    /// which are read once per folder.
    async fn policy_of(&self, runtime: &RuntimePolicy) -> Result<QueryPolicy, Cause> {
        if permission_mode(runtime) != PermissionMode::BypassPermissions {
            return Ok(query_policy(runtime, &Availability::default()));
        }
        let cached = {
            let state = self.lock();
            let known = state.availability.as_ref();
            known
                .filter(|(cwd, _)| *cwd == runtime.cwd)
                .map(|(_, availability)| availability.clone())
        };
        let availability = match cached {
            Some(availability) => availability,
            None => {
                let instance = Arc::clone(&self.adapter.instance);
                let cwd = runtime.cwd.clone();
                match blocking(move || instance.availability(cwd.as_deref())).await? {
                    Some(read) => {
                        self.lock().availability = Some((runtime.cwd.clone(), read.clone()));
                        read
                    }
                    None => Availability {
                        bypass_disabled: true,
                        ..Availability::default()
                    },
                }
            }
        };
        Ok(query_policy(runtime, &availability))
    }

    /// The skills a message can name in this folder.
    pub(super) async fn skills_in(&self, cwd: Option<String>) -> Result<Arc<Skills>, Cause> {
        let instance = Arc::clone(&self.adapter.instance);
        blocking(move || Arc::new(skills::invocable(instance.skills(cwd.as_deref())))).await
    }

    async fn compose(
        &self,
        input: &StartTurn,
        native: &str,
        selection: &Selection,
        skills: Option<Arc<Skills>>,
    ) -> Result<crate::prompt::Prompt, Cause> {
        let metadata = input.provider_thread.native_metadata.as_ref();
        let (budget, seen) = {
            let state = self.lock();
            let used = state.events.attachments_used(native);
            let seen = state.events.app_context_delivered(native).cloned();
            (used, seen)
        };
        // What an earlier session recorded counts until this one has a figure.
        let recorded = metadata.and_then(|it| it.claude_attachment_budget.clone().flatten());
        let budget = match (budget, recorded) {
            ((0, 0), Some(used)) => (used.bytes_used, used.pages_used),
            (used, _) => used,
        };
        let seen = seen
            .or_else(|| metadata?.claude_delivered_app_context.clone().flatten())
            .unwrap_or_default();
        let text = with_effort(&input.message.text, selection.prompt_effort.as_deref());
        let attachments = input.message.attachments.clone();
        let notes = input.app_context.clone();
        // The history of a handoff, before the message, names skills of its own.
        let from = input.inline_context_length.map_or(0, |history| {
            let history = i64::try_from(history).unwrap_or(i64::MAX);
            let own = js::slice(&input.message.text, history, None);
            text.len().saturating_sub(js::trim_end(&own).len())
        });
        let directory = self.adapter.host.attachments_dir.clone();
        blocking(move || {
            compose(Draft {
                text: &text,
                attachments: &attachments,
                attachments_dir: &directory,
                app_context: &notes,
                seen: &seen,
                budget: Budget {
                    bytes: budget.0,
                    pages: budget.1,
                },
                skills: skills.as_deref().map(|skills| (skills, from)),
            })
        })
        .await?
        .map_err(prompt_error)
    }

    /// The models a new turn is compiled with: the manifest read anew, with the
    /// ids of the CLI's own list where they hold for `cwd`. A turn right after
    /// the server starts waits for the first check of the instance.
    async fn turn_models(&self, native: &str, cwd: Option<&str>) -> Arc<Catalog> {
        self.offered.reload(self.adapter.loaded_catalog());
        let id = self.adapter.id.as_str();
        self.adapter.host.models.first_probe(id).await;
        // The CLI this turn may go to keeps the launch settings it was read with.
        let kept = {
            let state = self.lock();
            let live = state.live.as_ref();
            live.filter(|live| live.native == native && !live.stopping)
                .map(|live| live.launch_settings.clone())
        };
        let launch = kept.unwrap_or_else(|| {
            let instance = &self.adapter.instance;
            let (args, home) = (&instance.settings.launch_args, &instance.places.home);
            // Arguments that do not read fail the turn where the CLI is started.
            launch::settings(args, cwd, home).ok().flatten()
        });
        self.models_for(cwd, launch.as_ref())
    }

    /// `openQuery`: the running CLI where it can take the turn, a new one
    /// otherwise.
    async fn process_for(
        self: &Arc<Self>,
        input: &StartTurn,
        native: &str,
        policy: QueryPolicy,
        selection: Selection,
    ) -> Result<Ready, Cause> {
        let only_reads = input.runtime_policy.only_reads();
        let mcp = self.adapter.host.mcp.read(&input.thread_id);
        let mcp = mcp.filter(|_| !only_reads);
        let mcp = mcp.map(|session| Mcp::new(&session, &input.runtime_policy));
        let key = PolicyKey::new(&policy, &input.runtime_policy, mcp.as_ref());
        let head = &input.provider_thread.native_conversation_head_ref;
        let head = head
            .as_ref()
            .and_then(|head| head.native_id.as_ref())
            .map(|id| id.as_str().to_owned());
        let suggestions = can_suggest_prompt(input) && self.adapter.host.suggests_prompts();

        // The CLI of this native thread, if it is not on its way out.
        let mine = |live: &&Live| live.native == native && !live.stopping;
        if is_continuation(input) {
            let live = {
                let state = self.lock();
                let live = state.live.as_ref().filter(mine);
                live.map(|live| {
                    let fits = live.opened_mode == policy.permission_mode.as_str();
                    (live.ready(), live.selection.clone(), fits)
                })
            };
            // Claude speaks already, whatever the thread's model is now. What
            // the CLI can change is for the next time.
            if let Some((ready, current, mode_fits)) = live {
                if current.query_identity != selection.query_identity
                    && current.can_become(&selection)
                    && (current.api_model_id == selection.api_model_id || mode_fits)
                {
                    self.apply_before_wake(ready.process, &ready.query, &current, &selection)
                        .await;
                }
                return Ok(ready);
            }
        }
        let reusable = {
            let state = self.lock();
            let events = &state.events;
            state.live.as_ref().filter(mine).is_some_and(|live| {
                let (works, owes) = (events.live_process_works(), events.owes_wake(native));
                // Changed folders alone must not end background work, nor lose
                // its outcome; a later CLI picks them up.
                let same_policy = live.key == key
                    || ((works || owes) && live.key.differs_only_in_workspace(&key));
                let same_launch = live.prompt_suggestions == suggestions
                    || owes
                    || events.live_process_keeps_work()
                    || events.thread_has_background_work(native, false);
                !input.resume && head.is_none() && same_policy && same_launch
            })
        };
        // An update put another program where the running one was: another model
        // than it started with goes to the new one, which knows its own.
        let started_from = {
            let state = self.lock();
            let works = state.events.live_process_works();
            state
                .live
                .as_ref()
                .filter(|live| {
                    mine(live)
                        && live.key == key
                        && live.started_model != selection.api_model_id
                        && !input.resume
                        && !works
                })
                .and_then(|live| live.program.clone())
        };
        let updated = match started_from {
            Some(started_from) => self.program().await.is_some_and(|now| now != started_from),
            None => false,
        };
        if reusable
            && !updated
            && !self.replaces_for_unseen(native, input).await
            && let Some(ready) = self.reuse(native, &policy, &selection).await?
        {
            return Ok(ready);
        }

        let blocked = {
            let state = self.lock();
            state.live.as_ref().is_some_and(|live| {
                (live.native == native || live.thread == input.thread_id)
                    && !live.stopping
                    && state.events.live_process_works()
            })
        };
        if blocked {
            return Err(cause(BackgroundWorkBlocksReplacement));
        }
        // Read before the old CLI is closed, so that a bad path leaves it.
        let cwd = input.runtime_policy.cwd.clone();
        let reads = {
            let instance = Arc::clone(&self.adapter.instance);
            let (cwd, subagent) = (cwd.clone(), is_subagent(input));
            let memory = mcp.is_some().then(|| self.told_names());
            blocking(move || match only_reads {
                true => Ok(Reads::default()),
                false => read(&instance, cwd.as_deref(), subagent, memory.as_deref()),
            })
            .await?
            .map_err(cause)?
        };
        let chrome = match &mcp {
            Some(mcp) if mcp.has_browser() => self.claude_in_chrome(cwd.clone()).await,
            _ => false,
        };
        let reads = Reads {
            chrome,
            knows_old_names: mcp.is_some() && self.called_old_names(native, cwd.as_deref()).await,
            ..reads
        };
        let resumes = || {
            head.is_some()
                || self.lock().opened.contains(native)
                || input
                    .native_thread_has_turns
                    .unwrap_or(input.provider_turn_ordinal > 1)
        };
        if input.resume && resumes() {
            // Upstream does not wait for the old CLI of a resumed turn, so its
            // end does not show as a launch.
            self.update(|state, now| state.events.startup_phase(Some("resume"), now));
        }
        let replaced = self.replace_old(native).await;
        // Asked again: what the old CLI still said can have named the session.
        let resume = resumes();

        let title = input.app_thread.title.as_str().to_owned();
        let mut options = self.options(
            input,
            native,
            &policy,
            &selection,
            &reads,
            mcp.as_ref(),
            head,
            resume,
            suggestions,
        );
        if resume {
            let instance = Arc::clone(&self.adapter.instance);
            let (cwd, native) = (cwd.clone(), native.to_owned());
            let list = self.adapter.host.task_list(&input.thread_id);
            let thread = input.thread_id.as_str().to_owned();
            blocking(move || {
                adopt_task_list(&instance, cwd.as_deref(), &list, &[&thread, &native]);
            })
            .await?;
        }
        if resume && self.adapter.host.is_shared(native) {
            // Two servers must not write one transcript. The CLI reports the
            // new id, and from then on it is the thread's own.
            options.fork_session = true;
            options.session_id = Some(self.adapter.host.env.uuids.v4());
        }
        let phase = if resume { "resume" } else { "launch" };
        self.update(|state, now| state.events.startup_phase(Some(phase), now));
        // The CLI of a copy is opened like this one, without what only a turn
        // that continues a cut-off one gets: with that it could go on by itself.
        let copied = options.clone();
        let options = self.for_resume_turn(input, native, options).await;
        let mode = options.permission_mode.unwrap_or(policy.permission_mode);

        self.lock().to_tell = reads.told.clone();
        let mut lost = Lost {
            session: self,
            native: replaced.then_some(native),
        };
        // As upstream: an update of the program waits for the start of a CLI, not
        // for its turn, and the start waits while it is replaced.
        let entered = self.enter().await?;
        let program = self.program().await;
        let servers = mcp.as_ref().map_or(&[][..], |mcp| &mcp.servers);
        let thread = Some(&input.thread_id);
        let launched = self
            .launch(thread, options, servers, Some(phase), &mut None)
            .await;
        drop(entered);
        let Launched {
            query,
            messages,
            ended,
            left_out,
        } = launched?;
        lost.native = None;
        drop(lost);
        for server in &left_out {
            let Adapter { id, host, .. } = &*self.adapter;
            (host.mcp).failed_to_start(&input.thread_id, id, server, None);
        }
        let closed = CancellationToken::new();
        let opened = OpenedProcess {
            native_thread_id: native.to_owned(),
            resumed: resume,
            permission_mode: mode.as_str().to_owned(),
        };
        let opened = self.try_update(|state, now| {
            let (process, step) = state.events.process_opened(opened, now);
            let live = state.live.insert(Live {
                process,
                query: query.clone(),
                native: native.to_owned(),
                thread: input.thread_id.clone(),
                policy,
                key,
                program,
                started_model: selection.api_model_id.clone(),
                selection,
                pending_selection: None,
                launch_settings: reads.launch_settings,
                output_root: tail::root(
                    &self.adapter.instance.env,
                    cwd.as_deref(),
                    cfg!(target_os = "macos"),
                ),
                cwd,
                prompt_suggestions: suggestions,
                serves_apps: false,
                mode: mode.as_str().to_owned(),
                opened_mode: mode.as_str().to_owned(),
                initialized: false,
                stopping: false,
                emitted: HashSet::new(),
                results: watch::Sender::new(0),
                closed: closed.clone(),
                copies: compaction::Source::new(copied, servers.to_vec()),
            });
            Ok::<_, Infallible>((step, live.ready()))
        });
        let ready = opened.unwrap_or_else(|never| match never {});
        if self.ended.is_cancelled() {
            // Closed while this started: nobody else will end it.
            query.close();
        }
        let pump = Arc::clone(self).pump(ready.process, query.clone(), messages, closed.clone());
        tokio::spawn(pump);
        if ended {
            // The turn then fails with its reason, and never seems to run.
            self.gone(&query, &closed).await;
        }
        if !resume {
            // The new session was started with the title.
            self.lock().events.title_applied(native, Some(&title));
        }
        Ok(ready)
    }

    /// `resolveClaudeInChrome`. A privacy prompt of macOS can stall the look
    /// into a browser's folder: the turn does not wait long for it.
    async fn claude_in_chrome(&self, cwd: Option<String>) -> bool {
        let instance = Arc::clone(&self.adapter.instance);
        let look = blocking(move || chrome::wanted(&instance, cwd.as_deref()));
        let late = self.adapter.host.env.clock.sleep(CHROME_WAIT);
        tokio::select! {
            found = look => found.unwrap_or(false),
            () = late => false,
        }
    }

    /// Waits while the instance's program is replaced, then keeps it from being
    /// replaced until the guard drops (`ProviderInstallationGate.execute`).
    async fn enter(&self) -> Result<Option<Box<dyn Any + Send + Sync>>, Cause> {
        let Some(sessions) = &self.adapter.host.sessions else {
            return Ok(None);
        };
        tokio::select! {
            biased;
            entered = sessions.enter_instance(&self.adapter.id) => Ok(Some(entered)),
            () = self.ended.cancelled() => Err(cause(protocol("The session closed"))),
        }
    }

    /// The file the instance's `claude` leads to; an update points the link
    /// at another (`claudeProgramReader`).
    async fn program(&self) -> Option<PathBuf> {
        let instance = Arc::clone(&self.adapter.instance);
        let found = blocking(move || {
            let binary = &instance.settings.binary_path;
            let found = talia_claude_cli::executable::find_on_path(binary, &instance.env)?;
            std::fs::canonicalize(found).ok()
        });
        found.await.ok().flatten()
    }

    /// Makes the running CLI fit the turn. `None` when it does not get there
    /// and has to be replaced.
    async fn reuse(
        &self,
        native: &str,
        policy: &QueryPolicy,
        selection: &Selection,
    ) -> Result<Option<Ready>, Cause> {
        let (process, query, current, mode, opened_mode) = {
            let state = self.lock();
            let Some(live) = state.live.as_ref().filter(|live| live.native == native) else {
                return Ok(None);
            };
            (
                live.process,
                live.query.clone(),
                live.selection.clone(),
                live.mode.clone(),
                live.opened_mode.clone(),
            )
        };
        if current.query_identity != selection.query_identity {
            let same_model = current.api_model_id == selection.api_model_id;
            let mode_fits = opened_mode == policy.permission_mode.as_str();
            if !current.can_become(selection) || !(same_model || mode_fits) {
                return Ok(None);
            }
            // Claude Code refuses some changes, such as to a model the
            // organization does not allow. A new CLI settles it.
            let changed = self.apply_selection(process, &query, &current, selection);
            if let Err(error) = changed.await {
                tracing::warn!(%error, "Claude refused the new model selection");
                return Ok(None);
            }
        }
        // A plan that was not approved leaves Claude in plan mode. Other modes
        // may be a restriction, which has to stay.
        if mode == "plan" && opened_mode != "plan" {
            let restored = match mode_named(&opened_mode) {
                Some(mode) => query.set_permission_mode(mode).await,
                None => Err(talia_claude_cli::Error::Control(format!(
                    "Unknown permission mode {opened_mode}"
                ))),
            };
            let now = match restored {
                Ok(()) => opened_mode,
                Err(_) if opened_mode == PermissionMode::BypassPermissions.as_str() => {
                    let fallback = PermissionMode::Default;
                    query.set_permission_mode(fallback).await.map_err(cause)?;
                    fallback.as_str().to_owned()
                }
                Err(error) => return Err(cause(error)),
            };
            self.with_live(process, |live| live.mode = now);
        }
        let state = self.lock();
        let live = state.live.as_ref();
        Ok(live
            .filter(|live| live.process == process && !live.stopping)
            .map(Live::ready))
    }

    /// Whether the live process of this native thread missed what a terminal
    /// appended to its session, and can be replaced to read it: one that still
    /// works is kept (`liveProcessMissedTranscriptMessages`).
    async fn replaces_for_unseen(&self, native: &str, input: &StartTurn) -> bool {
        let (emitted, keeps_work) = {
            let state = self.lock();
            let Some(live) = state.live.as_ref().filter(|live| live.native == native) else {
                return false;
            };
            // Decided before the transcript is read: with no wakeup pending
            // then, none can fire meanwhile.
            let events = &state.events;
            let keeps = events.live_process_keeps_work()
                || events.thread_has_background_work(native, false);
            (live.emitted.clone(), keeps)
        };
        if emitted.is_empty() {
            return false;
        }
        let cwd = input.runtime_policy.cwd.clone().unwrap_or_default();
        let Some(file) = self.transcripts.locate(native, Path::new(&cwd)).await else {
            return false;
        };
        let missed = blocking(move || history::missed_messages(&file, &emitted)).await;
        let missed = missed.unwrap_or(false);
        if missed && keeps_work {
            tracing::warn!(thread = %input.thread_id, "Claude's process has missed messages of its session; it is kept for its background work");
        }
        missed && !keeps_work
    }

    /// Closes the CLI that is there. One of the same native thread still writes
    /// the transcript that the next one reads, so it is waited for. Whether it was
    /// one.
    async fn replace_old(&self, native: &str) -> bool {
        let same_thread = {
            let state = self.lock();
            state
                .live
                .as_ref()
                .is_some_and(|live| live.native == native)
        };
        let old = self.lock().mark_stopping();
        let Some((_, query, closed)) = old else {
            return false;
        };
        query.close();
        if same_thread {
            self.gone(&query, &closed).await;
        }
        same_thread
    }

    /// Starts a CLI and registers the MCP servers with it, before it gets a
    /// prompt. One that does not come that far in time is replaced: once with
    /// everything, and once more without the user's servers if registering was
    /// what took too long (`ClaudeAgentSdkQueryRunner.open`). `phase` is what
    /// the thread shows again once they are registered, `None` for a CLI nobody
    /// looks at. `started` is the CLI under way, for a caller that may be
    /// dropped meanwhile. `thread` is the thread whose agent this CLI is, `None`
    /// for one beside it: a thread has one scope, and a second CLI under its
    /// name would take the agent's place there.
    pub(super) async fn launch(
        self: &Arc<Self>,
        thread: Option<&ThreadId>,
        options: Options,
        mut servers: &[(String, Value)],
        phase: Option<&str>,
        started: &mut Option<Query>,
    ) -> Result<Launched, Cause> {
        let host = &self.adapter.host;
        let mut attempt = options.clone();
        let mut tries = 0;
        let mut left_out = Vec::new();
        loop {
            let unit = scoped(&host.scopes, thread, &mut attempt).await;
            let spawner = (host.spawners)(host.env.uuids.v4());
            let recorded = Recorded {
                spawner: &*spawner,
                log: &self.native,
            };
            let (query, messages) =
                Query::start(attempt, &recorded, Arc::clone(&host.ids)).map_err(cause)?;
            *started = Some(query.clone());
            if let Some(unit) = unit {
                host.scopes.stop_after(unit, query.gone());
            }
            let launched = |query, ended, left_out| Launched {
                query,
                messages,
                ended,
                left_out,
            };
            if servers.is_empty() {
                return Ok(launched(query, false, left_out));
            }
            let registered = tokio::select! {
                // The session closed; whoever gets this CLI ends it.
                () = self.ended.cancelled() => Ok(false),
                registered = self.register(&query, servers, phase) => registered,
            };
            let late = match registered {
                Ok(ended) => return Ok(launched(query, ended, left_out)),
                Err(late) => late,
            };
            tracing::warn!(error = %late, "starting Claude again");
            query.close();
            talia_prims::clock::timeout(&*host.env.clock, TEN_SECONDS, query.wait_exit()).await;
            if late == RegistrationTimeout::NameTaken {
                return Err(cause(late));
            }
            tries += 1;
            match tries {
                1 => {}
                // Which server held it up is unknown. The server's own is last.
                2 if late == RegistrationTimeout::Register && servers.len() > 1 => {
                    let (users, own) = servers.split_at(servers.len() - 1);
                    left_out = users.iter().map(|(name, _)| name.clone()).collect();
                    servers = own;
                }
                _ => return Err(cause(late)),
            }
            attempt = options.clone();
            if attempt.session_id.is_some() {
                // The first one may have left a transcript under the old id.
                attempt.session_id = Some(host.env.uuids.v4());
            }
        }
    }

    /// Whether the CLI ended meanwhile.
    async fn register(
        self: &Arc<Self>,
        query: &Query,
        servers: &[(String, Value)],
        phase: Option<&str>,
    ) -> Result<bool, RegistrationTimeout> {
        let clock = &*self.adapter.host.env.clock;
        let show = |shown: Option<&str>| {
            if let Some(shown) = shown {
                self.update(|state, now| state.events.startup_phase(Some(shown), now));
            }
        };
        // A CLI that ends here shows why once its lines are read.
        let booted = talia_prims::clock::timeout(clock, BOOT, query.initialization_result());
        booted.await.ok_or(RegistrationTimeout::Initialize)?.ok();
        show(phase.map(|_| "mcp"));
        let request = query.set_mcp_servers(servers.to_vec(), Vec::new());
        let answer = talia_prims::clock::timeout(clock, REGISTRATION, request).await;
        show(phase);
        // Errors can repeat the headers, so only names are logged.
        let answer = answer.ok_or(RegistrationTimeout::Register)?;
        let ended = matches!(&answer, Err(Error::Closed | Error::Exited { .. }));
        let failed: Vec<String> = match answer {
            Ok(answer) => answer.errors.keys().cloned().collect(),
            Err(_) => servers.iter().map(|(name, _)| name.clone()).collect(),
        };
        if !failed.is_empty() && !ended {
            tracing::warn!(servers = ?failed, "Claude cannot use these MCP servers");
            if failed.iter().any(|name| name == MCP_SERVER) && self.name_is_taken(query).await {
                return Err(RegistrationTimeout::NameTaken);
            }
        }
        Ok(ended)
    }

    /// Whether somebody else's server answers to the name of talia's, which did
    /// not start: what is allowed talia's tools would be allowed that one's.
    /// Yes where Claude does not say.
    async fn name_is_taken(&self, query: &Query) -> bool {
        let clock = &*self.adapter.host.env.clock;
        let asked = talia_prims::clock::timeout(clock, TEN_SECONDS, query.mcp_server_status());
        let Some(Ok(servers)) = asked.await else {
            return true;
        };
        servers.iter().any(|server| {
            let ours = server["scope"] == "dynamic" && server["status"] == "failed";
            server["name"] == MCP_SERVER && !ours
        })
    }

    /// Whether the agent of this session called talia's tools by their old
    /// names, and so has to be told.
    async fn called_old_names(&self, native: &str, cwd: Option<&str>) -> bool {
        let cwd = Path::new(cwd.unwrap_or_default());
        let Some(file) = self.transcripts.locate(native, cwd).await else {
            return false;
        };
        let called = blocking(move || old_names::were_called(&file)).await;
        called.is_ok_and(|called| called.unwrap_or(false))
    }

    /// Where it is kept what the person was told of old tool names.
    fn told_names(&self) -> PathBuf {
        let attachments = &self.adapter.host.attachments_dir;
        attachments.with_file_name("old-tool-names-told.json")
    }

    /// Tells the person of the running turn what they wrote of old names.
    async fn tell_old_names(self: &Arc<Self>) {
        let mut told = Told::default();
        self.update(|state, now| {
            if state.events.active_turn().is_none() {
                return Default::default();
            }
            told = std::mem::take(&mut state.to_tell);
            told.warnings
                .retain(|warning| state.warned.insert(warning.clone()));
            let texts = told.warnings.iter().cloned().chain(told.text());
            let text = texts.collect::<Vec<_>>().join("\n\n");
            match text.is_empty() {
                true => Default::default(),
                false => state.events.tell("old-tool-names", &text, now),
            }
        });
        if !told.found.is_empty() {
            let memory = self.told_names();
            blocking(move || told.remember(&memory)).await.ok();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn options(
        self: &Arc<Self>,
        input: &StartTurn,
        native: &str,
        policy: &QueryPolicy,
        selection: &Selection,
        reads: &Reads,
        mcp: Option<&Mcp>,
        head: Option<String>,
        resume: bool,
        suggestions: bool,
    ) -> Options {
        let instance = &self.adapter.instance;
        let mut env = instance.env.clone();
        for (name, value) in &input.runtime_policy.environment {
            set(&mut env, name, value.reveal());
        }
        // `claudeQueryEnvironment`.
        if let Some(ttl) = &reads.subagent_cache_ttl {
            set_default(&mut env, "CLAUDE_CODE_PROMPT_CACHE_TTL", ttl);
        }
        if resume {
            set_default(&mut env, "MCP_CONNECTION_NONBLOCKING", "0");
        }
        // The thread, for tools that ask which one started them.
        let thread = input.thread_id.as_str();
        set(&mut env, "T3CODE_THREAD_ID", thread);
        let list = match task_list_id(instance) {
            Some(list) => list.to_owned(),
            None => self.adapter.host.task_list(&input.thread_id),
        };
        set(&mut env, "CLAUDE_CODE_TASK_LIST_ID", list);
        if reads.chrome {
            set(&mut env, "CLAUDE_CODE_ENABLE_CFC", "1");
        }

        let settings: &ClaudeSettings = &instance.settings;
        let mut options = query_options::build(query_options::Input {
            settings,
            selection,
            policy,
            runtime: &input.runtime_policy,
            native_thread_id: native,
            title: input.app_thread.title.as_str(),
            resume,
            resume_session_at: head,
            attachments_dir: &self.adapter.host.attachments_dir.display().to_string(),
            launch_settings: reads.launch_settings.as_ref().map(sdk_settings),
            append_file: reads.append_file.clone(),
            mcp,
            carried: &reads.carried,
            knows_old_names: reads.knows_old_names,
            agent_feedback: input.agent_feedback.as_deref(),
            tool_search_override: reads.tool_search_override,
            prompt_suggestions: suggestions,
            env,
        });
        let handler = Arc::new(Handler(Arc::downgrade(self)));
        options.can_use_tool = Some(Arc::clone(&handler) as _);
        options.on_user_dialog = Some(Arc::clone(&handler) as _);
        options.on_elicitation = Some(Arc::clone(&handler) as _);
        if let Some(hook) = mcp.and_then(Mcp::subagent_hook) {
            let matchers = vec![HookMatcher::new(hook)];
            options.hooks.push(("SubagentStart".into(), matchers));
        }
        let matchers = vec![HookMatcher::new(handler)];
        options.hooks.push(("Stop".into(), matchers));
        options
    }

    /// What only a turn that continues a cut-off one gets.
    async fn for_resume_turn(
        &self,
        input: &StartTurn,
        native: &str,
        mut options: Options,
    ) -> Options {
        if !input.resume {
            return options;
        }
        let mut failed = false;
        if options.resume.is_some() {
            let dir = options.cwd.as_deref();
            let messages = self.transcripts.session_messages(native, dir).await;
            let history = history::until(&messages, options.resume_session_at.as_deref());
            failed = history::ends_on_failed_request(history);
            if let Some(at) = history::resume_at(history) {
                options.resume_session_at = Some(at.to_owned());
            }
        }
        // After a failed request the CLI would send it again by itself, and
        // then take the prompt as a second turn.
        if !failed {
            let env = options.env.get_or_insert_default();
            set(env, "CLAUDE_CODE_RESUME_INTERRUPTED_TURN", "1");
            set(env, "CLAUDE_CODE_RESUME_REASON", "user_resume");
        }
        options
    }
}

impl Live {
    fn ready(&self) -> Ready {
        Ready {
            process: self.process,
            query: self.query.clone(),
            native: self.native.clone(),
            policy: self.policy.clone(),
            cwd: self.cwd.clone(),
            launch_settings: self.launch_settings.clone(),
        }
    }
}

/// `memory` is the file that says what the person was told of old tool names,
/// `None` for a CLI without talia's tools.
fn read(
    instance: &Instance,
    cwd: Option<&str>,
    subagent: bool,
    memory: Option<&Path>,
) -> Result<Reads, LaunchError> {
    let (args, home) = (&instance.settings.launch_args, &instance.places.home);
    let launch_settings = launch::settings(args, cwd, home)?;
    let (carried, told) = memory.map_or_else(Default::default, |memory| {
        let (carried, mut told) = old_names::read(instance, cwd, launch_settings.as_ref());
        told.only_new(memory);
        // Nobody looks at the thread of a subagent for this.
        if subagent {
            told.found.clear();
        }
        (carried, told)
    });
    Ok(Reads {
        chrome: false,
        append_file: launch::append_file(args, cwd, home)?,
        tool_search_override: instance.tool_search_override(cwd, launch_settings.as_ref()),
        subagent_cache_ttl: subagent.then(|| instance.subagent_cache_ttl(cwd)).flatten(),
        launch_settings,
        carried,
        told,
        knows_old_names: false,
    })
}

/// Has the CLI start in a scope of its own, if there are scopes. A script goes
/// through `node`, which has no place for it (`ClaudeAgentSdkQueryRunner.open`).
async fn scoped(
    scopes: &AgentScopes,
    thread: Option<&ThreadId>,
    options: &mut Options,
) -> Option<String> {
    if is_script(&options.executable) {
        return None;
    }
    let everything;
    let env = match &options.env {
        Some(env) => env,
        None => {
            everything = talia_claude_cli::process_env();
            &everything
        }
    };
    let launched = scopes.wrap(Launch {
        command: &options.executable,
        args: &[],
        name: "claude",
        thread: thread.map(ThreadId::as_str),
        env,
        survives_restart: false,
        shared: false,
    });
    let launched = launched.await;
    // Also without a scope: it then raises the score that a protected server has.
    options.executable = launched.command;
    options.executable_args.splice(0..0, launched.args);
    launched.unit
}

fn set_default(env: &mut Env, name: &str, value: &str) {
    if var(env, name).is_none() {
        set(env, name, value);
    }
}

fn mode_named(mode: &str) -> Option<PermissionMode> {
    serde_json::from_value(mode.into()).ok()
}

pub(super) fn prompt_error(error: PromptError) -> Cause {
    let reason = match error {
        PromptError::Unreadable { .. } => Some("attachment_unreadable"),
        PromptError::ImageType(_) | PromptError::Id(_) => None,
    };
    cause(AdapterError::Protocol {
        driver: driver(),
        detail: error.to_string(),
        reason,
        payload: None,
        cause: None,
    })
}

pub(super) fn turn_error(error: TurnError) -> AdapterError {
    let reason = match error {
        TurnError::PreviousTurnActive(_) => Some("previous_turn_active"),
        _ => None,
    };
    AdapterError::Protocol {
        driver: driver(),
        detail: error.to_string(),
        reason,
        payload: None,
        cause: None,
    }
}
