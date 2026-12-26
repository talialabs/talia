//! The shells that run on after the call that began them: their rows, their
//! output as it comes, what is found running when talia loads a session, and
//! Stop (`emitShell`, `fetchShellOutput`, `recoverShells`, `stopShell` and
//! `awaitBackgroundTasks` of `v2/adapter.ts`).

use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use hyper::Method;
use serde_json::{Value, json};
use talia_model::*;
use talia_prims::{js, timeout};
use talia_provider::{AdapterError, AdapterEvent, AwaitTasks};

use super::place::{Place, Running, Shown};
use super::{INVENTORY, Shared, State, encoded};
use crate::session::{Out, record};
use crate::v2::api::Failure;
use crate::version;

/// How many shells are remembered (`shellInfo`).
const REMEMBERED: usize = 128;
/// How much of an output is kept, in the units JavaScript counts in.
const KEPT: usize = 262_144;
/// How many bytes one read asks for.
const PAGE: i64 = 65_536;
/// How often running shells are read, and how many at once.
const POLL: Duration = Duration::from_secs(2);
const READERS: usize = 4;

/// How a shell ended.
#[derive(Clone, Copy)]
pub(super) struct Ended {
    pub status: &'static str,
    pub exit: Option<i64>,
}

impl Ended {
    pub fn new(killed: bool, exit: Option<i64>) -> Self {
        let status = match exit {
            _ if killed => "interrupted",
            Some(0) => "completed",
            _ => "failed",
        };
        Self { status, exit }
    }

    /// What OpenCode says of a shell, `None` while it runs.
    fn of(info: &Value) -> Option<Self> {
        let status = info["status"].as_str();
        (status != Some("running")).then(|| Self::new(status == Some("killed"), exit(info)))
    }
}

fn exit(info: &Value) -> Option<i64> {
    info["exit"].as_i64()
}

/// What stands for a shell in the thread.
enum Row {
    /// The call that launched it.
    Call {
        place: Arc<Place>,
        id: String,
        tool: Running,
    },
    /// It was found running and no turn shows it: a row of the thread itself.
    Found {
        thread: ThreadId,
        run: Option<RunId>,
    },
}

/// How the agent marked a shell.
#[derive(Clone, Default)]
pub(super) struct Mark {
    /// The agent waits for it, and only a person can end it.
    pub awaited: bool,
    pub needs_user: bool,
    /// What that person has to do, in the agent's words.
    pub action: Option<Value>,
}

/// A shell that outlasted its call.
pub(super) struct Shell {
    /// The session that runs it.
    pub session: String,
    pub command: String,
    row: Row,
    pub running: bool,
    pub mark: Mark,
    /// Talia is ending it, and says so itself.
    stopping: bool,
    output: String,
    /// How far it was read, in bytes.
    cursor: i64,
    started: Option<Timestamp>,
    published: bool,
    output_published: bool,
}

/// Output that was read and is not taken over yet.
struct Read {
    cursor: i64,
    output: String,
    delta: String,
}

/// The end of `output` that is kept, which never begins with half a character.
fn kept(output: String) -> String {
    if output.len() <= KEPT {
        return output;
    }
    let mut units = js::utf16_len(&output);
    let mut from = 0;
    for (at, char) in output.char_indices() {
        from = at;
        if units <= KEPT {
            break;
        }
        units -= char.len_utf16();
    }
    output[from..].to_owned()
}

impl Shell {
    fn new(session: String, command: String, row: Row) -> Self {
        Self {
            session,
            command,
            row,
            running: true,
            mark: Mark::default(),
            stopping: false,
            output: String::new(),
            cursor: 0,
            started: None,
            published: false,
            output_published: false,
        }
    }

    /// Whether the call `id` of `turn` began it.
    pub fn is_of(&self, turn: &ProviderTurnId, id: &str) -> bool {
        matches!(&self.row, Row::Call { place, id: call, .. } if place.id == *turn && call == id)
    }

    /// `commitShellOutput`: what is new.
    fn commit(&mut self, read: Read) -> String {
        if read.cursor <= self.cursor {
            return String::new();
        }
        self.cursor = read.cursor;
        self.output = read.output;
        read.delta
    }

    /// Whether the row has to say once that there is output: from then on the
    /// clients ask for it.
    fn needs_output_row(&self) -> bool {
        !self.output_published && !js::trim(&self.output).is_empty()
    }

    fn item(&self, out: &Out, id: &str) -> (ThreadId, TurnItemId) {
        let driver = out.driver();
        match &self.row {
            Row::Call {
                place, id: call, ..
            } => {
                let native = format!("{}{call}", place.scope);
                let item = derive::turn_item_from_provider_item(driver, &native);
                (place.thread.clone(), item)
            }
            Row::Found { thread, .. } => (
                thread.clone(),
                derive::turn_item_from_provider_item(driver, id),
            ),
        }
    }

    /// `emitShellOutputDelta`
    fn emit_output(&self, out: &mut Out, id: &str, chunk: String, replace: bool) {
        if chunk.is_empty() {
            return;
        }
        let (thread, item) = self.item(out, id);
        out.push(AdapterEvent::CommandOutput {
            thread,
            item,
            chunk,
            replace,
        });
    }
}

impl State {
    /// Whether a shell of `session` runs.
    pub(super) fn runs_shell(&self, session: &str) -> bool {
        self.shells
            .values()
            .any(|it| it.running && it.session == session)
    }

    /// OpenCode says of a shell before the call that began it does.
    fn shell_created(&mut self, info: &Value) {
        let (Some(id), Some(session)) =
            (info["id"].as_str(), info["metadata"]["sessionID"].as_str())
        else {
            return;
        };
        if !self.threads.contains_key(session) && !self.owners.contains_key(session) {
            return;
        }
        self.known_shells.insert(id.to_owned(), Ended::of(info));
        if self.known_shells.len() > REMEMBERED {
            self.known_shells.shift_remove_index(0);
        }
    }

    /// Takes the call `id` out of the turn of `session` if it answered with a
    /// shell that goes on. Returns the shell's id, and how it ended if that is
    /// known already.
    fn launch_shell(
        &mut self,
        session: &str,
        call: &str,
        metadata: &Value,
    ) -> Option<(String, Option<Ended>)> {
        let id = metadata["shellID"].as_str()?;
        let turn = self.threads.get_mut(session)?.turn.as_mut()?;
        if turn.awaiting_start || turn.called(call)?.name != "shell" {
            return None;
        }
        if super::background::is_over(metadata) {
            self.known_shells.shift_remove(id);
            return None;
        }
        let mut tool = turn.release(call)?;
        tool.can_background = false;
        let command = tool.input["command"].as_str().unwrap_or("Shell command");
        let command = command.to_owned();
        let row = Row::Call {
            place: Arc::clone(&turn.place),
            id: call.to_owned(),
            tool,
        };
        let mut shell = Shell::new(session.to_owned(), command, row);
        let replaying = &self.replaying;
        shell.mark = replaying.marks.get(id).cloned().unwrap_or_default();
        let ended = replaying.ended.get(id).copied();
        let ended = ended.or_else(|| self.known_shells.get(id).copied().flatten());
        shell.running = ended.is_none();
        self.shells.insert(id.to_owned(), shell);
        Some((id.to_owned(), ended))
    }

    /// `emitShell`: the shell's row. Its output comes by itself while it runs;
    /// the row holds it once, and at the end.
    fn emit_shell(&mut self, out: &mut Out, id: &str, status: &str, exit: Option<i64>) {
        let Some(shell) = self.shells.get_mut(id) else {
            return;
        };
        let shows = status != "running" || shell.needs_output_row();
        if shows {
            shell.output_published = true;
        }
        shell.published = true;
        let output = shows.then_some(shell.output.as_str());
        let (thread, run) = match &shell.row {
            Row::Call {
                place,
                id: call,
                tool,
            } => {
                let mut metadata = json!({ "shellID": id });
                if let Some(exit) = exit {
                    metadata["exit"] = exit.into();
                }
                let shown = Shown {
                    output,
                    metadata: &metadata,
                    files: &[],
                    task: Some(id),
                };
                place.tool(out, call, tool, status, &shown);
                return;
            }
            Row::Found { thread, run } => (thread, run),
        };
        let Some(owner) = self.threads.get(&shell.session) else {
            return;
        };
        let driver = out.driver().clone();
        let mut item = json!({
            "id": derive::turn_item_from_provider_item(&driver, id),
            "threadId": thread,
            "runId": run,
            "nodeId": null,
            "providerThreadId": owner.record.id,
            "providerTurnId": null,
            "nativeItemRef": out.native_ref(id, "strong"),
            "parentItemId": null,
            "ordinal": 0,
            "status": status,
            "title": null,
            "startedAt": shell.started.unwrap_or(out.now),
            "completedAt": (status != "running").then_some(out.now),
            "updatedAt": out.now,
            "type": "command_execution",
            "input": shell.command,
        });
        if let Some(output) = output {
            item["output"] = output.into();
        }
        if let Some(exit) = exit {
            item["exitCode"] = exit.into();
        }
        match record::<TurnItem>(&driver, item) {
            Ok(item) => out.push(AdapterEvent::TurnItemUpdated {
                item: Box::new(item),
                rate_limited: None,
                retry_model: None,
                session_scoped: true,
            }),
            Err(error) => tracing::error!(%error, "dropped a shell of OpenCode"),
        }
    }

    /// A tracked shell is over: its row says so and it is forgotten.
    fn settle_shell(&mut self, out: &mut Out, id: &str, ended: Ended) {
        if let Some(shell) = self.shells.get_mut(id) {
            shell.running = false;
        }
        self.emit_shell(out, id, ended.status, ended.exit);
        self.known_shells.shift_remove(id);
        if let Some(shell) = self.shells.shift_remove(id) {
            self.sync_roster(out, &shell.session);
        }
    }

    /// The shells that run in `session` or below it.
    fn shells_under(&self, session: &str) -> Vec<String> {
        let below = self.sessions_of(session);
        { self.shells.iter() }
            .filter(|(_, it)| it.running && below.contains(&it.session))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// Marks shells of `native`, or of those below it, as waited for. One that
    /// a wake launched is marked there, as no run shows it yet.
    pub(super) fn await_shells(
        &mut self,
        out: &mut Out,
        native: &str,
        input: &AwaitTasks,
    ) -> Vec<String> {
        let needs_user = input.awaited && input.needs_user_action;
        let mark = Mark {
            awaited: input.awaited,
            needs_user,
            action: input.user_action.clone().filter(|_| needs_user),
        };
        let sessions = self.sessions_of(native);
        let mut matched: Vec<String> = Vec::new();
        for id in &input.task_ids {
            if matched.contains(id) {
                continue;
            }
            let found = match self.shells.get_mut(id) {
                Some(shell) if shell.running && sessions.contains(&shell.session) => {
                    shell.mark = mark.clone();
                    let session = shell.session.clone();
                    self.sync_roster(out, &session);
                    true
                }
                Some(_) => false,
                None => self.mark_in_wake(native, id, &mark),
            };
            if found {
                matched.push(id.clone());
            }
        }
        matched
    }
}

impl Shared {
    /// `fetchShellOutput`: what a shell wrote since `cursor`. A read is
    /// bounded, and of what an ended shell wrote only the end is kept.
    async fn fetch_output(
        &self,
        id: &str,
        directory: &str,
        cursor: i64,
        output: String,
        settled: bool,
    ) -> Option<Read> {
        let mut read = Read {
            cursor,
            output,
            delta: String::new(),
        };
        let fetch = async {
            for _ in 0..if settled { 5 } else { 4 } {
                let path = format!(
                    "/api/shell/{}/output?location%5Bdirectory%5D={}&cursor={}&limit={PAGE}",
                    encoded(id),
                    encoded(directory),
                    read.cursor,
                );
                let answer = self.api().read(&path, None).await?;
                let (Some(text), Some(cursor), Some(size)) = (
                    answer["output"].as_str(),
                    answer["cursor"].as_i64(),
                    answer["size"].as_i64(),
                ) else {
                    return Err(Failure::Unreadable);
                };
                read.output.push_str(text);
                read.output = kept(std::mem::take(&mut read.output));
                read.delta.push_str(text);
                let before = read.cursor;
                read.cursor = cursor;
                if cursor >= size || cursor <= before {
                    break;
                }
                let end = i64::try_from(KEPT).unwrap_or(i64::MAX);
                if settled && size - cursor > end {
                    read.cursor = size - end;
                    read.output.clear();
                    read.delta.clear();
                }
            }
            Ok(())
        };
        match timeout(&*self.instance.host.env.clock, INVENTORY, fetch).await {
            Some(Ok(())) => Some(read),
            _ => {
                tracing::debug!("could not read the output of an OpenCode shell");
                None
            }
        }
    }

    /// Reads on in the output of a tracked shell and returns what is new
    /// (`readShellDelta`). The caller holds the order of the events.
    async fn read_output(&self, id: &str, settled: bool) -> String {
        let from = {
            let state = self.lock();
            state.shells.get(id).map(|shell| {
                let thread = state.threads.get(&shell.session);
                let directory = thread.map(|it| it.directory.clone());
                let directory = directory.unwrap_or_default();
                (directory, shell.cursor, shell.output.clone())
            })
        };
        let Some((directory, cursor, output)) = from else {
            return String::new();
        };
        let read = self.fetch_output(id, &directory, cursor, output, settled);
        let Some(read) = read.await else {
            return String::new();
        };
        let mut state = self.lock();
        let shell = state.shells.get_mut(id);
        shell.map(|shell| shell.commit(read)).unwrap_or_default()
    }

    /// The event of a shell, which names no session.
    pub(super) async fn shell_event(&self, kind: &str, data: &Value) {
        if kind == "shell.created" {
            self.lock().shell_created(&data["info"]);
            return;
        }
        let Some(id) = data["id"].as_str() else {
            return;
        };
        let deleted = kind == "shell.deleted";
        let ended = Ended::new(deleted || data["status"] == "killed", exit(data));
        {
            let mut state = self.lock();
            if let Some(known) = state.known_shells.get_mut(id) {
                *known = Some(ended);
            }
            let shell = state.shells.get(id);
            if !shell.is_some_and(|it| it.running && !it.stopping) {
                return;
            }
        }
        if !deleted {
            self.read_output(id, true).await;
        }
        self.update(|state, out| state.settle_shell(out, id, ended));
    }

    /// The call `data` names answered. True when it left a shell running, whose
    /// row this shows.
    pub(super) async fn shell_launched(&self, session: &str, data: &Value) -> bool {
        let Some(call) = data["id"].as_str() else {
            return false;
        };
        let launched = self.lock().launch_shell(session, call, &data["metadata"]);
        let Some((id, ended)) = launched else {
            return false;
        };
        let new = self.read_output(&id, ended.is_some()).await;
        self.update(|state, out| {
            let (status, exit) = match ended {
                Some(ended) => (ended.status, ended.exit),
                None => ("running", None),
            };
            state.emit_shell(out, &id, status, exit);
            if ended.is_none()
                && let Some(shell) = state.shells.get(&id)
            {
                shell.emit_output(out, &id, new, true);
            }
            // Otherwise its report, which is still to come, names its command.
            if state.replaying.ended.contains_key(&id) {
                state.shells.shift_remove(&id);
            }
            state.sync_roster(out, session);
        });
        self.shells_begun.notify_one();
        true
    }

    /// The report of a shell came: its row is settled as the report says, if
    /// nothing did that before.
    pub(super) async fn shell_reported(&self, session: &str, id: &str, status: &'static str) {
        {
            let state = self.lock();
            match state.shells.get(id) {
                Some(shell) if shell.stopping => return,
                Some(shell) if shell.running && shell.session == session => {}
                _ => {
                    drop(state);
                    let mut state = self.lock();
                    state.shells.shift_remove(id);
                    state.known_shells.shift_remove(id);
                    return;
                }
            }
        }
        self.read_output(id, true).await;
        self.update(|state, out| state.settle_shell(out, id, Ended { status, exit: None }));
    }

    /// Reads what the running shells write, as long as there are any.
    pub(super) async fn follow_shells(self: Arc<Self>) {
        let clock = Arc::clone(&self.instance.host.env.clock);
        loop {
            tokio::select! {
                () = self.ended.cancelled() => return,
                () = self.shells_begun.notified() => {}
            }
            while self.lock().shells.values().any(|it| it.running) {
                tokio::select! {
                    () = self.ended.cancelled() => return,
                    () = clock.sleep(POLL) => {}
                }
                self.poll_shells().await;
            }
        }
    }

    async fn poll_shells(&self) {
        let running: Vec<(String, String, i64, String)> = {
            let state = self.lock();
            let running = state.shells.iter().filter(|(_, it)| it.running);
            running
                .filter_map(|(id, shell)| {
                    let directory = state.threads.get(&shell.session)?.directory.clone();
                    Some((id.clone(), directory, shell.cursor, shell.output.clone()))
                })
                .collect()
        };
        let reads = running
            .into_iter()
            .map(|(id, directory, from, output)| async move {
                let read = self.fetch_output(&id, &directory, from, output, false);
                let Some(read) = read.await else {
                    return;
                };
                let _one = self.order.lock().await;
                self.update(|state, out| {
                    // Something else may have read it, or ended it, meanwhile.
                    let shell = state.shells.get_mut(&id);
                    let Some(shell) = shell.filter(|it| it.running && it.cursor == from) else {
                        return;
                    };
                    let new = shell.commit(read);
                    if shell.needs_output_row() {
                        state.emit_shell(out, &id, "running", None);
                    }
                    if let Some(shell) = state.shells.get(&id) {
                        shell.emit_output(out, &id, new, from == 0);
                    }
                });
            });
        futures_util::stream::iter(reads)
            .buffer_unordered(READERS)
            .collect::<()>()
            .await;
    }

    /// `stopShell`. False when OpenCode did not say that it stopped it.
    pub(super) async fn stop_shell(&self, id: &str) -> Result<(), String> {
        let _one = self.order.lock().await;
        let from = {
            let state = self.lock();
            let shell = state.shells.get(id).filter(|it| it.running);
            shell.and_then(|shell| {
                let thread = state.threads.get(&shell.session)?;
                Some((thread.directory.clone(), shell.cursor))
            })
        };
        let Some((directory, from)) = from else {
            return Ok(());
        };
        let new = self.read_output(id, true).await;
        self.update(|state, out| {
            if let Some(shell) = state.shells.get_mut(id) {
                shell.stopping = true;
                // What was skipped leaves the end, which is all there is.
                let whole = js::utf16_len(&new) == js::utf16_len(&shell.output);
                shell.emit_output(out, id, new, from == 0 || whole);
            }
        });
        let path = format!(
            "/api/shell/{}?location%5Bdirectory%5D={}",
            encoded(id),
            encoded(&directory)
        );
        let remove = self.call(Method::DELETE, &path, None);
        let removed = timeout(&*self.instance.host.env.clock, INVENTORY, remove).await;
        self.update(|state, out| {
            if let Some(shell) = state.shells.get_mut(id) {
                shell.stopping = false;
                if matches!(removed, Some(Ok(_)))
                    && let Some(thread) = state.threads.get_mut(&shell.session)
                {
                    thread.stopped.insert(id.to_owned());
                    let ended = Ended::new(true, None);
                    state.settle_shell(out, id, ended);
                }
            }
        });
        match removed {
            Some(Ok(_)) => Ok(()),
            Some(Err(error)) => Err(error.to_string()),
            None => Err("OpenCode did not answer in time.".to_owned()),
        }
    }

    /// Stops the shells that run in `native` and below it.
    pub(super) async fn stop_shells(&self, native: &str) {
        let running = self.lock().shells_under(native);
        for id in running {
            if let Err(error) = self.stop_shell(&id).await {
                tracing::warn!(%error, "could not stop an OpenCode shell");
            }
        }
    }

    /// The shells that OpenCode still runs for a session that talia loads
    /// (`recoverShells`).
    pub(super) async fn recover_shells(&self, native: &str) {
        let probed = self.instance.probed_version().unwrap_or_default();
        if !version::lists_shells(&probed) {
            return;
        }
        let _one = self.order.lock().await;
        let clock = &*self.instance.host.env.clock;
        let recovered = timeout(clock, INVENTORY, async {
            let Some(found) = self.running_shells(native, &probed).await else {
                return;
            };
            self.update(|state, _| {
                for (id, session, command) in found {
                    state.find_shell(native, &self.thread_id, id, session, command);
                }
            });
            let running = self.lock().shells_under(native);
            for id in running {
                self.recover_shell(&id).await;
            }
        });
        if recovered.await.is_none() {
            tracing::warn!("could not read the shells of an OpenCode session");
        }
        // One whose state could not be read is shown all the same.
        self.update(|state, out| {
            for id in state.shells_under(native) {
                if state.shells.get(&id).is_some_and(|it| !it.published) {
                    state.emit_shell(out, &id, "running", None);
                }
            }
            state.sync_roster(out, native);
        });
        self.shells_begun.notify_one();
    }

    /// The running shells of `native` and its subagents, each with its session
    /// and its command.
    async fn running_shells(
        &self,
        native: &str,
        probed: &str,
    ) -> Option<Vec<(String, String, String)>> {
        let text = |value: &Value| value.as_str().map(str::to_owned);
        if !version::slow_tools(probed) {
            let path = format!(
                "/api/experimental/job?sessionID={}&kind=shell&descendants=true",
                encoded(native)
            );
            if let Ok(jobs) = self.api().list(&path, None).await {
                let runs = jobs.iter().map(|job| {
                    Some((
                        text(&job["shellID"])?,
                        text(&job["sessionID"])?,
                        text(&job["command"])?,
                    ))
                });
                return Some(runs.flatten().collect());
            }
        }
        let directory = self.lock().threads.get(native)?.directory.clone();
        let listed = self.api().list("/api/shell", Some(&directory)).await;
        let listed = listed
            .inspect_err(|error| tracing::warn!(%error, "could not list the shells of OpenCode"))
            .ok()?;
        let state = self.lock();
        let runs = listed.iter().filter_map(|info| {
            let session = text(&info["metadata"]["sessionID"])?;
            let known = state.threads.contains_key(&session) || state.owners.contains_key(&session);
            known.then_some((text(&info["id"])?, session, text(&info["command"])?))
        });
        Some(runs.collect())
    }

    /// What became of a shell that was found or lost sight of.
    async fn recover_shell(&self, id: &str) {
        let from = {
            let state = self.lock();
            state.shells.get(id).and_then(|shell| {
                let thread = state.threads.get(&shell.session)?;
                Some((thread.directory.clone(), shell.cursor))
            })
        };
        let Some((directory, from)) = from else {
            return;
        };
        let path = format!("/api/shell/{}", encoded(id));
        let api = self.api();
        let read = api.read(&path, Some(&directory));
        let read = timeout(&*self.instance.host.env.clock, INVENTORY, read).await;
        let info = match read {
            Some(Ok(info)) => info,
            Some(Err(Failure::Refused { body, .. })) if body["_tag"] == "ShellNotFoundError" => {
                self.update(|state, out| {
                    state.emit_shell(out, id, "interrupted", None);
                    state.shells.shift_remove(id);
                });
                return;
            }
            _ => {
                tracing::warn!("could not recover an OpenCode shell");
                self.update(|state, out| {
                    if state.shells.get(id).is_some_and(|it| !it.published) {
                        state.emit_shell(out, id, "running", None);
                    }
                });
                return;
            }
        };
        if let Some(shell) = self.lock().shells.get_mut(id) {
            let started = info["time"]["started"].as_i64();
            shell.started = started.and_then(Timestamp::from_epoch_millis);
        }
        let ended = Ended::of(&info);
        let new = self.read_output(id, ended.is_some()).await;
        self.update(|state, out| {
            if let Some(ended) = ended {
                state.emit_shell(out, id, ended.status, ended.exit);
                state.shells.shift_remove(id);
                return;
            }
            let shell = state.shells.get(id);
            if shell.is_some_and(|it| !it.published || it.needs_output_row()) {
                state.emit_shell(out, id, "running", None);
            }
            if let Some(shell) = state.shells.get(id) {
                shell.emit_output(out, id, new, from == 0);
            }
        });
    }

    /// `stopTask`: a person stops one shell or script.
    pub(super) async fn stop_one(&self, native: &str, id: &str) -> Result<(), AdapterError> {
        let (shell, script) = {
            let state = self.lock();
            let below = state.sessions_of(native);
            let shell = state.shells.get(id);
            let shell = shell.is_some_and(|it| below.contains(&it.session));
            let script = below.into_iter().find(|session| {
                let thread = state.threads.get(session);
                thread.is_some_and(|it| it.scripts.contains(id))
            });
            (shell, script)
        };
        let (stopped, what) = match script {
            Some(session) => (self.stop_script(&session, id).await, "script"),
            None if shell => (self.stop_shell(id).await, "shell"),
            None => return Ok(()),
        };
        stopped.map_err(|error| {
            tracing::warn!(%error, "could not stop what an OpenCode session runs");
            self.protocol(format!("Could not stop the OpenCode {what}."))
        })
    }
}

impl State {
    /// Tracks a shell that OpenCode says runs in `session`.
    fn find_shell(
        &mut self,
        native: &str,
        opened_for: &ThreadId,
        id: String,
        session: String,
        command: String,
    ) {
        // A session nobody has heard of is a subagent's that is not loaded.
        let owner = if self.threads.contains_key(&session) {
            session.clone()
        } else {
            match self.owners.get(&session) {
                Some(owner) => owner.clone(),
                None => native.to_owned(),
            }
        };
        if !self.is_under(&owner, native) || self.shells.contains_key(&id) {
            return;
        }
        let beside = self.has_background(native);
        if let Some(thread) = self.threads.get_mut(native)
            && thread.turn.is_none()
            && !beside
        {
            thread.session_scoped = true;
            thread.published = None;
        }
        let place = self.place_for(&owner);
        let (mark, held) = (self.mark_of(native, &id), self.mark_in_wake_of(native, &id));
        let Some(thread) = self.threads.get(&owner) else {
            return;
        };
        let row = match place {
            Some(place) => Row::Call {
                place,
                id: id.clone(),
                tool: Running {
                    name: "shell".to_owned(),
                    input: json!({ "command": command }),
                    started: None,
                    can_background: false,
                },
            },
            None => {
                let app = thread.record.app_thread_id.clone();
                let app = app.unwrap_or_else(|| opened_for.clone());
                let run = thread.record.last_run_ordinal;
                let run = run.map(|ordinal| derive::run(&app, ordinal));
                Row::Found { thread: app, run }
            }
        };
        let mut shell = Shell::new(owner, command, row);
        shell.mark = Mark {
            awaited: mark.awaited || held.awaited,
            needs_user: mark.needs_user || held.needs_user,
            action: held.action.or(mark.action),
        };
        self.shells.insert(id, shell);
    }

    /// How the thread's record, written before a restart, marks a task.
    fn mark_of(&self, native: &str, id: &str) -> Mark {
        let Some(thread) = self.threads.get(native) else {
            return Mark::default();
        };
        let tasks = serde_json::to_value(&thread.record.pending_background_tasks);
        let tasks = tasks.unwrap_or_default();
        let mut tasks = tasks.as_array().into_iter().flatten();
        let task = tasks.find(|it| it["taskId"] == id);
        let marked = |key: &str| task.is_some_and(|it| it[key] == true);
        Mark {
            awaited: marked("awaited"),
            needs_user: marked("needsUserAction"),
            action: task
                .and_then(|it| it.get("userAction"))
                .filter(|_| marked("needsUserAction"))
                .cloned(),
        }
    }
}
