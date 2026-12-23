//! Rolling a thread back, and forking one (`adapter.ts`).
//!
//! Pi forks a session file before a prompt of the user's, so a checkpoint is
//! restored by forking before the first prompt that goes. Which file holds it
//! and which entry it is are checked against the session tree.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use talia_provider::{ForkThread, RollbackTarget, RollbackThread, ThreadSnapshot};
use tokio::sync::oneshot;

use super::*;
use crate::history::{self, Boundary, Listing, Retained, turn_entry, turn_file};
use crate::launch::{self, Launch};
use crate::rpc::{Command, RpcError};

const UNVERIFIED: &str = "Pi rollback could not verify the retained session head";
const BAD_ENTRY: &str = "Invalid entry ID for forking";

/// A session file that holds a checkpoint recorded without its file.
struct Checkpoint {
    file: String,
    listing: Listing,
    retained: Retained,
}

/// Why a Pi of its own could not fork.
enum Failed {
    Rpc(RpcError),
    Adapter(AdapterError),
}

/// A rollback under way. One that ends part way through a change of session
/// leaves Pi on a file that is not the thread's, so that Pi is stopped.
struct Rolling {
    shared: Arc<Shared>,
    switched: bool,
}

impl Drop for Rolling {
    fn drop(&mut self) {
        self.shared.rolling_back.store(false, Ordering::SeqCst);
        if self.switched {
            let connection = self.shared.connection();
            tokio::spawn(async move { connection.terminate().await });
        }
    }
}

impl Shared {
    fn resolved(&self, file: &str) -> String {
        talia_claude::launch::resolve(Some(&self.cwd), file)
            .display()
            .to_string()
    }

    async fn ask(&self, command: Value) -> Result<Value, AdapterError> {
        self.request(command)
            .await
            .map_err(|error| self.rpc_failed(error))
    }

    /// `get_entries`, asked once for each `cache`.
    async fn tree(&self, cache: &mut Option<Value>) -> Result<Value, AdapterError> {
        if let Some(data) = cache {
            return Ok(data.clone());
        }
        let data = self.ask(json!({ "type": "get_entries" })).await?;
        Ok(cache.insert(data).clone())
    }

    /// Forks `source` with a Pi of its own, which puts the new file in this
    /// session's folder: `switch_session` would keep the old one.
    async fn fork_into_cwd(
        &self,
        source: &str,
        boundary: Option<&Boundary<'_>>,
        thread_created: Timestamp,
    ) -> Result<String, Failed> {
        let launch = Launch {
            launch_args: &self.launch_args,
            short_lived: true,
            disable_extensions: true,
            disable_tools: true,
            ..Launch::default()
        };
        let (mut args, environment) = launch::build(&launch, &self.environment);
        args.extend(["--fork".to_owned(), source.to_owned()]);
        let command = Command {
            program: &self.instance.settings.binary_path,
            args: &args,
            env: &environment,
            cwd: Some(Path::new(&self.cwd)),
            marker: self.instance.host.env.uuids.v4(),
        };
        let clock = Arc::clone(&self.instance.host.env.clock);
        // Recorded as the session's own Pi is.
        let spawning = async { Connection::spawn(&command, clock) };
        let spawned = self.native.clone().during(spawning).await;
        let (connection, mut events) = spawned.map_err(Failed::Rpc)?;
        tokio::spawn(async move { while events.recv().await.is_some() {} });
        let forked = async {
            let before = match boundary {
                None => None,
                Some(boundary) => Some(match boundary.entry {
                    Some(entry) => entry.to_owned(),
                    None => {
                        let get = json!({ "type": "get_entries" });
                        let data = connection.request(get).await.map_err(Failed::Rpc)?;
                        self.uncaptured_entry(boundary, thread_created, &data)
                            .map_err(Failed::Adapter)?
                    }
                }),
            };
            if let Some(entry) = before {
                let fork = json!({ "type": "fork", "entryId": entry });
                let answer = connection.request(fork).await.map_err(Failed::Rpc)?;
                if answer["cancelled"] == true {
                    let detail = "A Pi extension cancelled the session fork";
                    return Err(Failed::Adapter(self.protocol(detail)));
                }
            }
            let get = json!({ "type": "get_state" });
            let live = connection.request(get).await.map_err(Failed::Rpc)?;
            match self.session_file(&live) {
                Some(file) if file != source => Ok(file),
                _ => {
                    let detail = "Pi fork did not create a distinct session file";
                    Err(Failed::Adapter(self.protocol(detail)))
                }
            }
        }
        .await;
        connection.terminate().await;
        forked
    }

    fn failed_fork(&self, failed: Failed) -> AdapterError {
        match failed {
            Failed::Rpc(error) => self.rpc_failed(error),
            Failed::Adapter(error) => error,
        }
    }

    fn session_file(&self, live: &Value) -> Option<String> {
        let file = live["sessionFile"].as_str()?;
        Some(self.resolved(file))
    }

    fn uncaptured_entry(
        &self,
        boundary: &Boundary<'_>,
        thread_created: Timestamp,
        data: &Value,
    ) -> Result<String, AdapterError> {
        Listing::from_data(data)
            .and_then(|listing| boundary.uncaptured(&listing, thread_created.epoch_millis()))
            .ok_or_else(|| {
                self.protocol(format!(
                    "Pi turn {} has no captured session-tree entry and none was found in the session tree",
                    boundary.turn.ordinal
                ))
            })
    }

    /// Old records hold entry ids without their session file. It is found only
    /// when both prompts, at their times, are on one branch of a sibling.
    async fn historical_fork(&self, current: &str, boundary: &Boundary<'_>) -> Option<String> {
        let target = boundary.target?;
        let id = turn_entry(target)?;
        let entry = boundary.entry?;
        let from = target.started_at?.epoch_millis();
        let between = target.completed_at?.epoch_millis();
        let to = boundary.turn.completed_at?.epoch_millis();
        let current = PathBuf::from(self.resolved(current));
        for file in history::siblings(&current).await {
            if file == current {
                continue;
            }
            let Some(listing) = Listing::read(&file).await else {
                continue;
            };
            if listing.user_in_window(id, from, between)
                && listing.user_in_window(entry, between, to)
                && listing.reaches(listing.leaf.as_deref(), entry)
                && listing.reaches(Some(entry), id)
            {
                return Some(file.display().to_string());
            }
        }
        None
    }

    async fn historical_checkpoint(
        &self,
        boundary_file: &str,
        target: &str,
        from: i64,
        to: i64,
    ) -> Result<Option<Checkpoint>, AdapterError> {
        let boundary_file = PathBuf::from(boundary_file);
        let mut found: Option<Checkpoint> = None;
        for file in history::siblings(&boundary_file).await {
            if file == boundary_file {
                continue;
            }
            let Some(listing) = Listing::read(&file).await else {
                continue;
            };
            if !listing.user_in_window(target, from, to) {
                continue;
            }
            let Some(retained) = listing.retained(target, Some(to)) else {
                continue;
            };
            if let Some(held) = &found
                && !listing.same_history(
                    Some(&retained.head),
                    &held.listing,
                    Some(&held.retained.head),
                )
            {
                return Err(
                    self.protocol("Pi rollback found conflicting histories for the checkpoint")
                );
            }
            // One that needs no fork is better than one that does.
            if found
                .as_ref()
                .is_none_or(|held| held.retained.fork.is_some() && retained.fork.is_none())
            {
                found = Some(Checkpoint {
                    file: file.display().to_string(),
                    listing,
                    retained,
                });
            }
        }
        Ok(found)
    }

    pub(super) async fn file_in_cwd(
        &self,
        file: &str,
        created: Timestamp,
    ) -> Result<String, AdapterError> {
        if native::header_names(&self.resolved(file), &self.cwd) {
            return Ok(file.to_owned());
        }
        self.fork_into_cwd(file, None, created)
            .await
            .map_err(|failed| self.failed_fork(failed))
    }

    /// The thread as it is now, as a rollback answers.
    async fn kept(&self) -> Result<ThreadSnapshot, AdapterError> {
        let state = self.state.lock().await;
        let Some(thread) = state.thread.as_ref() else {
            return Err(self.protocol("Pi session has no registered thread"));
        };
        Ok(ThreadSnapshot {
            provider_thread: thread.record.clone(),
            messages: Vec::new(),
            reasoning_messages: Vec::new(),
            runtime_requests: Vec::new(),
            provider_payload: None,
        })
    }

    pub(super) async fn rollback(
        self: &Arc<Self>,
        input: &RollbackThread,
    ) -> Result<ThreadSnapshot, AdapterError> {
        if self.lifecycle.try_lock().is_err() {
            return Err(self.protocol("Cannot roll back a Pi thread during registration"));
        }
        let provider_thread = &input.provider_thread;
        let recorded = provider_thread
            .native_thread_ref
            .as_ref()
            .is_some_and(|it| it.native_id.is_some());
        // A new session has to load the thread before it can fork it.
        if recorded && self.state.lock().await.thread.is_none() {
            let thread = provider_thread
                .app_thread_id
                .clone()
                .unwrap_or_else(|| self.thread_id.clone());
            self.register_thread(thread, Some(provider_thread), false)
                .await?;
        }
        let (current, mut rolling) = {
            let state = self.state.lock().await;
            let Some(thread) = state.thread.as_ref() else {
                return Err(self.protocol("Pi session has no registered thread"));
            };
            if thread.record.id != provider_thread.id {
                return Err(
                    self.protocol("Pi rollback requested for a thread this session does not host")
                );
            }
            if thread.turn.is_some() {
                return Err(self.protocol("Cannot roll back while a Pi turn is active"));
            }
            if state.wake.is_some() {
                return Err(self.protocol("Cannot roll back while native Pi work awaits a turn"));
            }
            if state.closed
                || state.stop_requested
                || self.rolling_back.swap(true, Ordering::SeqCst)
            {
                return Err(
                    self.protocol("Pi rollback ownership changed before its fork could start")
                );
            }
            let rolling = Rolling {
                shared: Arc::clone(self),
                switched: false,
            };
            (state.native_file().map(str::to_owned), rolling)
        };
        let restored = self.rewind(input, current.as_deref(), &mut rolling).await;
        if restored.is_ok() {
            rolling.switched = false;
        }
        restored
    }

    #[allow(clippy::too_many_lines)]
    async fn rewind(
        self: &Arc<Self>,
        input: &RollbackThread,
        current: Option<&str>,
        rolling: &mut Rolling,
    ) -> Result<ThreadSnapshot, AdapterError> {
        let target = match &input.target {
            RollbackTarget::Turn { turn, .. } => Some(&**turn),
            RollbackTarget::ThreadStart { .. } => None,
        };
        let created = input.provider_thread.created_at;
        let target_file = target.and_then(turn_file);
        let target_id = target.and_then(turn_entry);
        let is_current =
            |file: &str| current.is_some_and(|it| self.resolved(it) == self.resolved(file));
        let target_path = target_file.map(|file| self.resolved(file));
        let is_target =
            |file: Option<&str>| file.is_some_and(|it| Some(self.resolved(it)) == target_path);
        let mut boundary = history::boundary(target, &input.turns, None);
        let boundary_file = boundary.as_ref().and_then(|it| turn_file(it.turn));
        let mut source = target_file.or(boundary_file).map(str::to_owned);
        let mut current_entries = None;
        let mut recovered = None;

        if target_file.is_some()
            && let Some(file) = boundary_file
            && !is_target(Some(file))
        {
            // An earlier fork can have carried the checkpoint into the
            // session that has the boundary.
            let listing = match target_id {
                None => None,
                Some(_) if is_current(file) => {
                    Listing::from_data(&self.ask(json!({ "type": "get_entries" })).await?)
                }
                Some(_) => Listing::read(Path::new(&self.resolved(file))).await,
            };
            let entry = boundary.as_ref().and_then(|it| it.entry);
            let carried = target_id
                .zip(listing.as_ref())
                .is_some_and(|(id, listing)| {
                    let leaf = listing.leaf.as_deref();
                    listing.has(id)
                        && entry.is_none_or(|it| listing.has(it) && listing.reaches(leaf, it))
                        && listing.reaches(entry.or(leaf), id)
                });
            if carried {
                source = Some(file.to_owned());
            } else {
                boundary = history::boundary(target, &input.turns, target_file);
            }
        }
        if source.is_none()
            && let Some(current) = current
            && let Some(boundary) = &boundary
            && let Some(entry) = boundary.entry
            && boundary.target.and_then(turn_entry).is_some()
            && boundary.turn.completed_at.is_some()
        {
            // The file is read rather than the whole tree asked for.
            let live = Listing::read(Path::new(&self.resolved(current))).await;
            if live.is_some_and(|live| !live.has(entry)) {
                source = self.historical_fork(current, boundary).await;
            }
        }
        let candidate = source.clone().or_else(|| current.map(str::to_owned));
        if target_file.is_none()
            && let Some(candidate) = candidate
            && let Some(target) = target
            && let Some(id) = target_id
            && let Some(started) = target.started_at
            && let Some(completed) = target.completed_at
        {
            let resolved = self.resolved(&candidate);
            let listing = if is_current(&candidate) {
                Listing::from_data(&self.tree(&mut current_entries).await?)
            } else {
                Listing::read(Path::new(&resolved)).await
            };
            let Some(listing) = listing else {
                return Err(self.protocol(UNVERIFIED));
            };
            let entry = boundary.as_ref().and_then(|it| it.entry);
            let missing = !listing.has(id)
                || match entry {
                    None => !listing.reaches(listing.leaf.as_deref(), id),
                    Some(entry) => !listing.has(entry),
                };
            if missing {
                let earliest = input
                    .turns
                    .iter()
                    .filter(|turn| turn.ordinal < target.ordinal)
                    .max_by_key(|turn| turn.ordinal)
                    .and_then(|turn| turn.completed_at)
                    .unwrap_or(created);
                let from = earliest.min(started).epoch_millis();
                let checkpoint = self
                    .historical_checkpoint(&resolved, id, from, completed.epoch_millis())
                    .await?
                    .ok_or_else(|| self.protocol("Pi rollback entry was not found in a session"))?;
                source = Some(checkpoint.file.clone());
                boundary = None;
                recovered = Some(checkpoint);
            } else if let Some(entry) = entry
                && (entry == id || !listing.reaches(Some(entry), id))
            {
                return Err(self.protocol(UNVERIFIED));
            }
        }

        let mut switched_to = false;
        if let Some(source) = &source
            && !is_current(source)
        {
            let file = self.file_in_cwd(source, created).await?;
            // Pi can change files before it answers the switch.
            rolling.switched = true;
            let switch = json!({ "type": "switch_session", "sessionPath": file });
            if self.lifecycle_request(switch).await? {
                rolling.switched = false;
                return Err(self.protocol("A Pi extension cancelled the session switch"));
            }
            let live = self.ask(json!({ "type": "get_state" })).await?;
            if self.session_file(&live) != Some(self.resolved(&file)) {
                return Err(self.protocol("Pi rollback did not attach the source session file"));
            }
            switched_to = true;
        }
        let left_target = target.is_some_and(|target| {
            is_target(source.as_deref())
                && input.turns.iter().any(|turn| {
                    turn.ordinal > target.ordinal
                        && turn_file(turn).is_some_and(|file| !is_target(Some(file)))
                })
        });
        let verify = left_target || (boundary.is_none() && switched_to);
        if boundary.is_none() && !verify && recovered.is_none() {
            return self.kept().await;
        }

        let mut fork_before = None;
        let mut switched_entries = None;
        let open = if switched_to {
            &mut switched_entries
        } else {
            &mut current_entries
        };
        let completed = target
            .and_then(|it| it.completed_at)
            .map(Timestamp::epoch_millis);
        if let Some(checkpoint) = &recovered {
            let listing = Listing::from_data(&self.tree(open).await?);
            let retained = listing.as_ref().zip(target_id).and_then(|(listing, id)| {
                let retained = listing.retained(id, completed)?;
                listing
                    .same_history(
                        Some(&retained.head),
                        &checkpoint.listing,
                        Some(&checkpoint.retained.head),
                    )
                    .then_some(retained)
            });
            let Some(retained) = retained else {
                return Err(self.protocol(UNVERIFIED));
            };
            fork_before = retained.fork;
        } else if verify {
            let listing = Listing::from_data(&self.tree(open).await?);
            // Without a prompt of the checkpoint's, back to an earlier one in
            // the same file, or to the root.
            let anchor = target_id.or_else(|| {
                let target = target?;
                input
                    .turns
                    .iter()
                    .filter(|turn| {
                        turn.ordinal < target.ordinal
                            && is_target(turn_file(turn))
                            && turn_entry(turn).is_some()
                    })
                    .max_by_key(|turn| turn.ordinal)
                    .and_then(turn_entry)
            });
            let walk = listing
                .as_ref()
                .filter(|listing| anchor.is_none_or(|it| listing.has(it)))
                .and_then(|listing| listing.walk(listing.leaf.as_deref(), anchor))
                .filter(|walk| walk.reached_stop);
            let (Some(listing), Some(walk)) = (listing.as_ref(), walk) else {
                return Err(self.protocol(UNVERIFIED));
            };
            // A handoff can leave a prompt before the next recorded turn.
            let entry = boundary.as_ref().and_then(|it| it.entry);
            for id in walk.users.iter().rev() {
                if entry == Some(id.as_str()) {
                    fork_before = Some(id.clone());
                    break;
                }
                let (Some(at), Some(completed)) = (listing.at(id), completed) else {
                    return Err(self.protocol(UNVERIFIED));
                };
                if at >= completed {
                    fork_before = Some(id.clone());
                    break;
                }
            }
        }
        if fork_before.is_none()
            && let Some(boundary) = &boundary
        {
            fork_before = Some(match boundary.entry {
                Some(entry) => entry.to_owned(),
                None => {
                    let data = self.tree(open).await?;
                    self.uncaptured_entry(boundary, created, &data)?
                }
            });
        }
        if let Some(entry) = fork_before {
            let fork = json!({ "type": "fork", "entryId": entry });
            if self.lifecycle_request(fork).await? {
                return Err(self.protocol("A Pi extension cancelled the session fork"));
            }
        }
        self.move_thread(input, recovered.as_ref()).await?;
        self.kept().await
    }

    /// Puts the thread on the file Pi is on after the fork.
    async fn move_thread(
        &self,
        input: &RollbackThread,
        recovered: Option<&Checkpoint>,
    ) -> Result<(), AdapterError> {
        let live = self.ask(json!({ "type": "get_state" })).await;
        let file = match live {
            Ok(live) => self
                .session_file(&live)
                .ok_or_else(|| self.protocol("Pi fork did not return a persisted session file")),
            Err(error) => Err(error),
        };
        let file = match file {
            Ok(file) => file,
            Err(error) => {
                self.state.lock().await.thread = None;
                return Err(error);
            }
        };
        let entries = self.request(json!({ "type": "get_entries" })).await.ok();
        let leaf = entries
            .as_ref()
            .and_then(|it| it["leafId"].as_str())
            .map(str::to_owned);
        if let Some(checkpoint) = recovered {
            let same = entries
                .as_ref()
                .and_then(Listing::from_data)
                .is_some_and(|listing| {
                    listing.same_history(
                        leaf.as_deref(),
                        &checkpoint.listing,
                        Some(&checkpoint.retained.head),
                    )
                });
            if !same {
                self.state.lock().await.thread = None;
                return Err(self.protocol(UNVERIFIED));
            }
        }
        // Answers pass the pump by, so what Pi wrote before them is let in
        // before the thread is moved.
        let (passed, waiting) = oneshot::channel();
        let closed = || self.protocol("Pi transport closed during rollback");
        {
            let mut state = self.state.lock().await;
            if state.closed {
                return Err(closed());
            }
            state.barrier = Some(passed);
        }
        self.connection()
            .inject(json!({ "type": "t3.rollback_barrier" }));
        waiting.await.map_err(|_| closed())?;
        let mut state = self.state.lock().await;
        let hosted = state
            .thread
            .as_ref()
            .is_some_and(|it| it.record.id == input.provider_thread.id && it.turn.is_none());
        if !hosted || state.closed || state.stop_requested {
            return Err(self.protocol("Pi rollback ownership changed during its fork"));
        }
        state.last_file = Some(file.clone());
        state.choices.model = None;
        state.choices.thinking = None;
        state.choices.name = None;
        state.leaf.clone_from(&leaf);
        state.leaf_stale = entries.is_none();
        let reference = state.native_ref(&file, "strong");
        let head = leaf.map(|leaf| state.native_ref(&leaf, "strong"));
        state.thread_changed(
            json!({ "nativeThreadRef": reference, "nativeConversationHeadRef": head }),
            None,
        );
        Ok(())
    }

    pub(super) async fn fork(
        self: &Arc<Self>,
        input: &ForkThread,
    ) -> Result<ProviderThread, AdapterError> {
        if self.state.lock().await.turn().is_some() {
            return Err(self.protocol("Cannot fork while a Pi turn is active"));
        }
        let source = &input.source;
        let Some(current) = source
            .native_thread_ref
            .as_ref()
            .and_then(|it| it.native_id.as_ref())
            .map(|id| id.as_str())
        else {
            return Err(self.protocol("Pi fork source has no session file"));
        };
        let turns: Vec<ProviderTurn> = input
            .source_turns
            .iter()
            .filter(|turn| turn.provider_thread_id == source.id)
            .cloned()
            .collect();
        let target = input
            .turn
            .as_ref()
            .and_then(|id| turns.iter().find(|turn| &turn.id == id));
        if input.turn.is_some() && target.is_none() {
            return Err(self.protocol("Pi fork target turn is missing"));
        }
        let target_file = target.and_then(turn_file);
        let boundary =
            target.and_then(|target| history::boundary(Some(target), &turns, target_file));
        let boundary_file = boundary.as_ref().and_then(|it| turn_file(it.turn));
        let from = target_file.or(boundary_file).unwrap_or(current);
        let created = source.created_at;
        let file = match self.fork_into_cwd(from, boundary.as_ref(), created).await {
            Ok(file) => file,
            Err(failed) => {
                // The entry may be in a sibling of the session.
                let elsewhere = matches!(
                    &failed,
                    Failed::Rpc(RpcError::Failed { operation, detail })
                        if operation == "fork" && detail.as_deref() == Some(BAD_ENTRY)
                );
                let retry = boundary
                    .as_ref()
                    .filter(|it| it.entry.is_some() && boundary_file.is_none() && elsewhere);
                let older = match retry {
                    Some(boundary) => self.historical_fork(current, boundary).await,
                    None => None,
                };
                let Some(older) = older else {
                    return Err(self.failed_fork(failed));
                };
                self.fork_into_cwd(&older, boundary.as_ref(), created)
                    .await
                    .map_err(|failed| self.failed_fork(failed))?
            }
        };
        let thread = {
            let state = self.state.lock().await;
            let now = state.now();
            let mut forked_from = json!({ "providerThreadId": source.id });
            if let Some(turn) = &input.turn {
                forked_from["providerTurnId"] = json!(turn);
            }
            let patch = json!({
                "id": derive::provider_thread(&state.driver, None, &file),
                "appThreadId": input.target_thread,
                "providerSessionId": self.session_id,
                "providerInstanceId": self.instance.id,
                "ownerNodeId": input.owner_node,
                "nativeThreadRef": state.native_ref(&file, "strong"),
                "nativeConversationHeadRef": null,
                "firstRunOrdinal": null,
                "lastRunOrdinal": null,
                "handoffIds": [],
                "pendingBackgroundTasks": [],
                "forkedFrom": forked_from,
                "createdAt": now,
                "updatedAt": now,
            });
            patched(&state.driver, source, patch)
                .ok_or_else(|| self.protocol("Failed to build a provider record"))?
        };
        self.register_thread(input.target_thread.clone(), Some(&thread), false)
            .await
    }
}
