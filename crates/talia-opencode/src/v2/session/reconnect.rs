//! The event stream of a session, and what happens when it is lost (`follow`,
//! `reconnect`, `reconcile`, `backfill`, `recoverImages` and `failAll` of
//! `v2/adapter.ts`). OpenCode sends an event once: what was missed is read from
//! its lists and from the history, and a server that was started again cannot
//! end what the one before it ran.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use futures_util::StreamExt as _;
use serde_json::{Value, json};
use talia_contracts::OrchestrationV2ProviderFailureClass as FailureClass;
use talia_model::*;
use talia_prims::timeout;
use talia_provider::{AdapterError, Disposition};

use super::turn::{End, Since};
use super::{CONFIRM, INVENTORY, Refused, Shared, State, capabilities, cause, encoded};
use crate::client::Events;
use crate::session::{Out, patched};
use crate::v2::api::Failure;
use crate::v2::server::Connection;
use crate::version;

/// `SILENT_STREAM_TIMEOUT`: heartbeats come every 10 to 15 seconds.
const SILENCE: Duration = Duration::from_secs(45);
const ATTEMPTS: usize = 5;
/// Between two attempts; the first pause before a request to a server of
/// talia's own is sent again, which doubles up to the longest.
const PAUSE: Duration = Duration::from_secs(2);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// `RECONCILE_TIMEOUT`, for a server whose end nobody tells talia.
const RECONCILE: Duration = Duration::from_secs(15);
/// `RECONNECT_WAIT`: how long a turn waits to begin.
const WAIT: Duration = Duration::from_secs(30);
const GOALS_AT_ONCE: usize = 4;

const RECONNECTING: &str = "The OpenCode event stream was lost. Reconnecting.";
const LOST: &str = "The OpenCode event stream was lost and could not reconnect.";
const FAILED_MEANWHILE: &str =
    "OpenCode ended the turn with an error while T3 Code was reconnecting.";
const LOST_BACKGROUND: &str =
    "T3 Code lost its connection to OpenCode while this subagent ran, so its result is not shown.";

/// Why an attempt to come back failed.
#[derive(Debug, thiserror::Error)]
enum Unrecovered {
    #[error(transparent)]
    Failed(#[from] Failure),
    #[error("{0}")]
    Connect(String),
    #[error("The OpenCode server exited.")]
    Exited,
}

impl Unrecovered {
    fn is_permanent(&self) -> bool {
        matches!(self, Self::Failed(error) if error.is_permanent())
    }
}

/// What the history says of the end of an execution nobody heard.
#[derive(PartialEq)]
enum Found {
    Nothing,
    /// The session is gone.
    Missing,
    Ended(String),
}

impl State {
    /// `setStartupPhase`
    fn startup_phase(&mut self, out: &mut Out, phase: Option<&str>) {
        let current = serde_json::to_value(&self.session).unwrap_or_default();
        if current["startupPhase"].as_str() == phase {
            return;
        }
        let patch = json!({ "startupPhase": phase, "updatedAt": out.now });
        if let Some(session) = patched(out.driver(), &self.session, patch) {
            self.session = session;
            out.push(talia_provider::AdapterEvent::SessionUpdated(Box::new(
                self.session.clone(),
            )));
        }
    }

    /// `failAll`: nothing more is heard, so nothing more is shown to run.
    fn fail_all(&mut self, out: &mut Out) {
        self.stream_failure = Some(LOST);
        let sessions: Vec<String> = self.threads.keys().cloned().collect();
        for native in &sessions {
            let end = End::failed(LOST, FailureClass::TransportError);
            self.finish_as(out, native, end, Disposition::Broken);
        }
        for native in &sessions {
            self.lose_background(out, native, LOST);
        }
        self.status(out, "error", Some(LOST));
    }

    /// How many calls are above a subagent's session.
    fn depth(&self, session: &str) -> usize {
        let mut current = session;
        let mut depth = 0;
        // No way up is longer than there are calls.
        while depth <= self.calls.len()
            && let Some(child) = self.threads.get(current).and_then(|it| it.child.as_ref())
        {
            current = &child.call.0;
            depth += 1;
        }
        depth
    }

    /// Whether talia shows what `session` does, and for which thread.
    fn owner_of(&self, session: &str) -> Option<String> {
        let known = self.owners.contains_key(session) || self.threads.contains_key(session);
        known.then(|| self.root_of(session).to_owned())
    }

    /// Takes over what the history has of the running turn (the locked part of
    /// `backfill`). `read` is the newest first.
    fn catch_up(&mut self, out: &mut Out, native: &str, id: &ProviderTurnId, read: &[Value]) {
        let newest = read.iter().find(|it| it["type"] == "assistant");
        let turn = self.threads.get_mut(native).and_then(|it| it.turn.as_mut());
        if let (Some(turn), Some(newest)) = (turn, newest) {
            turn.missed_retry(out, newest);
        }
        for message in read.iter().rev() {
            if !self.runs(native, id) {
                return;
            }
            let Some(name) = message["id"].as_str() else {
                continue;
            };
            match message["type"].as_str() {
                Some("user") => {
                    self.steer_left(out, native, name, true);
                }
                Some("assistant") => self.missed_response(out, native, id, name, message),
                _ => {}
            }
        }
    }

    fn missed_response(
        &mut self,
        out: &mut Out,
        native: &str,
        id: &ProviderTurnId,
        name: &str,
        message: &Value,
    ) {
        let content = message["content"].as_array().map_or(&[][..], Vec::as_slice);
        let streams = message["time"]["streamed"].is_null();
        let mut ordinals = HashMap::from([("text", 0), ("reasoning", 0)]);
        for (at, part) in content.iter().enumerate() {
            let kind = match part["type"].as_str() {
                Some("text") => "text",
                Some("reasoning") => "reasoning",
                Some("tool") => {
                    self.missed_call(out, native, id, part);
                    continue;
                }
                _ => continue,
            };
            let ordinal = ordinals.entry(kind).or_default();
            let block = *ordinal;
            *ordinal += 1;
            let Some(turn) = self.threads.get_mut(native).and_then(|it| it.turn.as_mut()) else {
                return;
            };
            // OpenCode keeps the text of a block once the block ends: the last
            // one of a response that still comes stays open.
            let open = streams && at + 1 == content.len();
            let text = part["text"].as_str().unwrap_or_default();
            turn.missed_text(out, kind, name, block, text, open);
        }
    }

    fn missed_call(&mut self, out: &mut Out, native: &str, id: &ProviderTurnId, part: &Value) {
        let Some(call) = part["id"].as_str() else {
            return;
        };
        // The history calls the launch of a shell done while the shell runs.
        let shell = self
            .shells
            .values()
            .any(|it| it.running && it.is_of(id, call));
        let Some(thread) = self.threads.get_mut(native) else {
            return;
        };
        let Some(turn) = thread.turn.as_mut() else {
            return;
        };
        turn.called_since();
        if shell {
            return;
        }
        let state = &part["state"];
        let done = state["status"] == "completed";
        // So it does with that of an image, whose row its report ends.
        if let Some(image) = thread.images.values().find(|it| it.is_of(id, call)) {
            if done && image.runs() {
                image.show_launch(out, &state["content"]);
            }
            return;
        }
        turn.missed_call(out, call, part);
        if !done {
            return;
        }
        let data = json!({
            "id": call, "content": state["content"], "metadata": state["metadata"],
        });
        if self.image_launched(out, native, &data) {
            return;
        }
        if part["name"] == "execute" {
            self.script_launched(out, native, &data["metadata"]);
        }
        if let Some(turn) = self.threads.get_mut(native).and_then(|it| it.turn.as_mut()) {
            turn.end_call(out, call, "completed", &data);
        }
    }

    /// Settles what runs beside the turns of `root` and whose reports went
    /// into the gap.
    fn settle_background(&mut self, out: &mut Out, root: &str, active: &HashSet<String>) {
        for key in self.running_calls() {
            let runs = |call: &super::Call| call.child().is_some_and(|it| active.contains(it));
            if self.is_under(&key.0, root) && !self.calls.get(&key).is_some_and(runs) {
                let words = Some(LOST_BACKGROUND.to_owned());
                self.settle_call(out, &key, "interrupted", words);
            }
        }
        let sessions = self.sessions_of(root);
        for session in &sessions {
            let Some(thread) = self.threads.get_mut(session) else {
                continue;
            };
            let wakes = std::mem::take(&mut thread.wakes);
            thread.reports.clear();
            self.discard(session, wakes);
        }
        for session in sessions.iter().rev() {
            self.sync_one(out, session);
        }
    }
}

impl Shared {
    /// Hears the server until the session ends, over one stream after the
    /// other.
    pub(super) async fn follow(self: Arc<Self>, mut events: Events) {
        let clock = Arc::clone(&self.instance.host.env.clock);
        let hear = async {
            loop {
                while let Some(Ok(event)) = events.next_unless_silent(&*clock, SILENCE).await {
                    self.handle(&event).await;
                }
                tracing::warn!("lost the OpenCode event stream; reconnecting");
                self.update(|state, out| {
                    state.stream_failure = Some(RECONNECTING);
                    state.startup_phase(out, Some("connecting"));
                });
                let next = self.reconnect().await;
                self.update(|state, out| state.startup_phase(out, None));
                match next {
                    Ok(next) => events = next,
                    Err(error) => {
                        tracing::warn!(%error, "could not reconnect to the OpenCode event stream");
                        let _one = self.order.lock().await;
                        self.update(State::fail_all);
                        // Nothing more comes, so the session is opened anew for
                        // the next message.
                        self.lock().out = None;
                        self.reconnected.notify_waiters();
                        return;
                    }
                }
                self.lock().stream_failure = None;
                self.reconnected.notify_waiters();
            }
        };
        tokio::select! {
            () = self.ended.cancelled() => {}
            () = hear => {}
        }
    }

    /// Waits until the server is heard again, so that a turn that begins
    /// meanwhile is not sent into the gap.
    pub(super) async fn heard_again(&self) -> Result<(), AdapterError> {
        let reconnected = self.reconnected.notified();
        if self.lock().stream_failure == Some(RECONNECTING) {
            let _ = timeout(&*self.instance.host.env.clock, WAIT, reconnected).await;
        }
        match self.lock().stream_failure {
            Some(why) => Err(self.unheard(why)),
            None => Ok(()),
        }
    }

    pub(super) fn unheard(&self, why: &str) -> AdapterError {
        AdapterError::EventStream {
            driver: self.driver().clone(),
            session: self.session_id.clone(),
            detached_thread: None,
            raised_by_server: false,
            cause: cause(Refused(why.to_owned())),
        }
    }

    async fn reconnect(self: &Arc<Self>) -> Result<Events, Unrecovered> {
        let mut attempts = 1;
        loop {
            let error = match self.reconnect_once().await {
                Ok(events) => return Ok(events),
                Err(error) => error,
            };
            let hopeless = !self.external && error.is_permanent();
            if attempts == ATTEMPTS || hopeless {
                return Err(error);
            }
            tracing::debug!(%error, "OpenCode could not be reached again yet");
            attempts += 1;
            self.instance.host.env.clock.sleep(PAUSE).await;
        }
    }

    async fn reconnect_once(self: &Arc<Self>) -> Result<Events, Unrecovered> {
        let (instance, clock) = (&self.instance, &*self.instance.host.env.clock);
        let home = instance.host.cwd.display().to_string();
        let next = instance.v2.connect(&home, &instance.env).await;
        let next = Arc::new(next.map_err(Unrecovered::Connect)?);
        let open = || async {
            let events = timeout(clock, CONFIRM, next.api.events()).await;
            Ok(events.ok_or(Failure::Slow)??)
        };
        let events = self.while_alive(&next, open).await?;
        // The one before is given back only now: a server that still runs
        // stays up.
        *self
            .connection
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Arc::clone(&next);
        let probed = instance.probed_version().unwrap_or_default();
        let sessions = {
            let mut state = self.lock();
            let patch = json!({ "capabilities": capabilities(&probed) });
            if let Some(session) = patched(self.driver(), &state.session, patch) {
                state.session = session;
            }
            for thread in state.threads.values_mut() {
                // A server that was started again has forgotten T3's own tools;
                // the next turn adds them. The user's stay noted, as one that
                // only dropped the stream still has them.
                thread.mcp = None;
                thread.goal.forget();
                // One may have started a prompt unseen: none marks where a
                // later wake begins.
                for prompt in thread.external.values_mut() {
                    prompt.leads = false;
                }
            }
            state.threads.keys().cloned().collect::<Vec<_>>()
        };
        if version::native_goals(&probed) {
            let reads = sessions.clone().into_iter().map(|native| async move {
                self.read_goal(&native).await;
            });
            let reads = futures_util::stream::iter(reads)
                .buffer_unordered(GOALS_AT_ONCE)
                .for_each(|_| std::future::ready(()));
            let _ = timeout(clock, INVENTORY, reads).await;
        }
        for native in &sessions {
            self.recover_shells(native).await;
        }
        // The end of its process bounds the wait for a server of talia's own.
        if self.external {
            let settled = timeout(clock, RECONCILE, self.reconcile()).await;
            settled.unwrap_or(Err(Failure::Slow.into()))?;
        } else {
            self.while_alive(&next, || self.reconcile()).await?;
        }
        Ok(events)
    }

    /// Asks a server of talia's own again until it answers, refuses for good or
    /// ends.
    async fn while_alive<T, F>(
        &self,
        server: &Connection,
        ask: impl Fn() -> F,
    ) -> Result<T, Unrecovered>
    where
        F: Future<Output = Result<T, Unrecovered>>,
    {
        let Some(exit) = server.exit() else {
            return ask().await;
        };
        let asked = async {
            let mut pause = PAUSE;
            loop {
                match ask().await {
                    Err(error) if !error.is_permanent() => {
                        tracing::debug!(%error, "OpenCode did not answer yet");
                    }
                    done => return done,
                }
                self.instance.host.env.clock.sleep(pause).await;
                pause = LONGEST_PAUSE.min(pause * 2);
            }
        };
        tokio::select! {
            biased;
            done = asked => done,
            () = exit => Err(Unrecovered::Exited),
        }
    }

    /// Settles what ended or began while nothing was heard. No request is made
    /// with the order of the events held, so that Stop still ends a turn.
    async fn reconcile(self: &Arc<Self>) -> Result<(), Unrecovered> {
        let (running, background) = {
            let state = self.lock();
            let turn = |(native, thread): (&String, &super::Thread)| {
                Some((native.clone(), thread.turn.as_ref()?.id.clone()))
            };
            let mut running: Vec<_> = state.threads.iter().filter_map(turn).collect();
            // The turn of a subagent ends before that of who waits for it.
            running.sort_by_key(|(native, _)| std::cmp::Reverse(state.depth(native)));
            let background: Vec<String> = { state.threads.iter() }
                .filter(|(native, it)| it.child.is_none() && state.has_background(native))
                .map(|(native, _)| native.clone())
                .collect();
            let rests = state.threads.values().all(|it| !it.busy && !it.unsettled);
            if running.is_empty() && background.is_empty() && rests && state.strays.is_empty() {
                return Ok(());
            }
            (running, background)
        };
        let listed = self.api().get("/api/session/active").await?;
        let listed = listed["data"].as_object().ok_or(Failure::Unreadable)?;
        let mut active: HashSet<String> = listed.keys().cloned().collect();
        {
            let mut state = self.lock();
            for (native, thread) in &mut state.threads {
                if !active.contains(native) {
                    thread.busy = false;
                    thread.unsettled_started |= thread.unsettled;
                }
            }
            state.strays.retain(|child, _| active.contains(child));
        }
        for (native, turn) in &running {
            self.settle_turn(native, turn, &mut active).await?;
        }
        let sessions: Vec<String> = self.lock().threads.keys().cloned().collect();
        for native in &sessions {
            let scripts = {
                let state = self.lock();
                let thread = state.threads.get(native);
                thread.is_some_and(|it| it.unread_scripts.is_some() || !it.scripts.is_empty())
            };
            if scripts {
                self.recover_scripts(native).await;
            }
            let _one = self.order.lock().await;
            let images = self.recover_images(native);
            match timeout(&*self.instance.host.env.clock, INVENTORY, images).await {
                Some(Ok(())) => {}
                Some(Err(error)) => tracing::warn!(%error, "could not read OpenCode's images"),
                None => tracing::warn!("OpenCode did not list its images in time"),
            }
        }
        {
            let _one = self.order.lock().await;
            let callers = self.update(|state, out| {
                for root in &background {
                    state.settle_background(out, root, &active);
                }
                let callers = state.strays.values();
                let callers = callers.map(|it| state.root_of(it).to_owned());
                callers.collect::<HashSet<String>>()
            });
            for root in callers {
                let shared = Arc::clone(self);
                tokio::spawn(async move { shared.stop_strays(&root).await });
            }
        }
        self.settle_questions(&active).await
    }

    /// A turn that ran when the stream was lost: what it did since, and its end.
    async fn settle_turn(
        self: &Arc<Self>,
        native: &str,
        turn: &ProviderTurnId,
        active: &mut HashSet<String>,
    ) -> Result<(), Unrecovered> {
        if let Some(running) = self.lock().turn_mut(native, turn) {
            running.missed_events = true;
        } else {
            return Ok(());
        }
        let found = self.backfill(native, turn).await?;
        if found == Found::Missing {
            active.remove(native);
        }
        let _one = self.order.lock().await;
        let doubted = self.update(|state, out| {
            if found == Found::Missing
                && let Some(thread) = state.threads.get_mut(native)
            {
                thread.busy = false;
            }
            let Some(running) = state.turn_mut(native, turn) else {
                return false;
            };
            if active.contains(native) {
                running.held_end = None;
                return false;
            }
            let end = match &found {
                Found::Missing => {
                    state.finish_as(out, native, End::Interrupted, Disposition::Broken);
                    return false;
                }
                Found::Ended(outcome) if outcome == "succeeded" && !running.interrupted => {
                    End::Completed
                }
                Found::Ended(outcome) if outcome == "failed" => {
                    End::failed(FAILED_MEANWHILE, FailureClass::ProviderError)
                }
                // Without a word on its end it went down with its server.
                _ => End::Interrupted,
            };
            state.end_execution(out, native, end)
        });
        if doubted {
            self.refresh_goal(native);
        }
        Ok(())
    }

    /// What the history has of the running turn is shown, and says how it
    /// ended.
    async fn backfill(&self, native: &str, turn: &ProviderTurnId) -> Result<Found, Failure> {
        let since = self.lock().turn_mut(native, turn).and_then(|it| it.since());
        let Some(since) = since else {
            return Ok(Found::Nothing);
        };
        let start = match &since {
            Since::Start => None,
            Since::After(id) | Since::With(id) => Some(id.as_str()),
        };
        let until = |message: &Value| start.is_some() && message["id"].as_str() == start;
        let mut read = match self.messages(native, "order=desc", 50, until).await {
            Ok(read) => read,
            Err(Failure::Refused { body, .. }) if body["_tag"] == "SessionNotFoundError" => {
                return Ok(Found::Missing);
            }
            Err(error) => return Err(error),
        };
        // Without its start, all that was read may be older than the turn.
        if start.is_some() && !read.last().is_some_and(until) {
            return Ok(Found::Nothing);
        }
        if matches!(since, Since::After(_)) {
            read.pop();
        }
        let _one = self.order.lock().await;
        Ok(self.update(|state, out| {
            if !state.runs(native, turn) {
                return Found::Nothing;
            }
            state.catch_up(out, native, turn, &read);
            let idle = read.iter().find(|it| it["type"] == "idle");
            match idle.and_then(|it| it["outcome"].as_str()) {
                Some(outcome) => Found::Ended(outcome.to_owned()),
                None => Found::Nothing,
            }
        }))
    }

    /// The messages of a session, page after page, up to and with the first for
    /// which `until` holds (`paginate`).
    async fn messages(
        &self,
        native: &str,
        first: &str,
        limit: u32,
        until: impl Fn(&Value) -> bool,
    ) -> Result<Vec<Value>, Failure> {
        let path = format!("/api/session/{}/message", encoded(native));
        let mut query = format!("{first}&limit={limit}");
        let mut found = Vec::new();
        loop {
            let mut page = self.api().get(&format!("{path}?{query}")).await?;
            let Value::Array(messages) = page["data"].take() else {
                return Err(Failure::Unreadable);
            };
            let empty = messages.is_empty();
            for message in messages {
                let last = until(&message);
                found.push(message);
                if last {
                    return Ok(found);
                }
            }
            let next = page["cursor"]["next"].as_str().filter(|_| !empty);
            let Some(next) = next else {
                return Ok(found);
            };
            // The order is the cursor's.
            let kept = first.strip_prefix("order=desc").unwrap_or(first);
            let joint = if kept.is_empty() { "" } else { "&" };
            query = format!("{kept}{joint}limit={limit}&cursor={}", encoded(next));
        }
    }

    /// The images whose reports went into the gap, from the history or from the
    /// list of the jobs. The caller holds the order of the events.
    async fn recover_images(&self, native: &str) -> Result<(), Failure> {
        let wanted = || {
            let state = self.lock();
            let thread = state.threads.get(native);
            thread.is_some_and(|it| it.images.values().any(|image| image.runs()))
        };
        if !wanted() {
            return Ok(());
        }
        const SOURCE: &str = "experimental_image_generate";
        let read = self.messages(native, "type=synthetic", 100, |_| false);
        for message in read.await? {
            if message["type"] == "synthetic" && message["metadata"]["source"] == SOURCE {
                self.image_reported(native, &message).await;
            }
        }
        let probed = self.instance.probed_version().unwrap_or_default();
        if !wanted() || !version::lists_images(&probed) {
            return Ok(());
        }
        let path = format!(
            "/api/experimental/job?sessionID={}&kind=image",
            encoded(native)
        );
        for job in self.api().list(&path, None).await? {
            let text = |key: &str| job[key].as_str();
            let (Some(id), Some(status), Some(path), Some(model)) =
                (text("id"), text("status"), text("path"), text("model"))
            else {
                continue;
            };
            if job["sessionID"] != native || status == "running" {
                continue;
            }
            let report = json!({
                "text": format!("Image generation {status}. Output path: {path} ({model})."),
                "metadata": { "source": SOURCE, "jobID": id, "state": status },
            });
            self.image_reported(native, &report).await;
        }
        Ok(())
    }

    /// The questions OpenCode waits on are shown, and those it no longer waits
    /// on are withdrawn.
    async fn settle_questions(
        self: &Arc<Self>,
        active: &HashSet<String>,
    ) -> Result<(), Unrecovered> {
        let shown = |state: &State| -> HashSet<String> {
            let all = state.pending.values().map(|it| it.native.id().to_owned());
            all.collect()
        };
        let place = |state: &State, session: &str| {
            let turn = state.place_for(session).map(|it| it.id.clone());
            state.owner_of(session).map(|owner| (owner, turn))
        };
        let mut listed: HashMap<String, HashSet<String>> = HashMap::new();
        for session in active {
            let (Some(asker), known) = ({
                let state = self.lock();
                (place(&state, session), shown(&state))
            }) else {
                continue;
            };
            let path = |kind: &str| format!("/api/session/{}/{kind}", encoded(session));
            let (permissions, forms) = (path("permission"), path("form"));
            let api = self.api();
            let (permissions, forms) =
                tokio::try_join!(api.list(&permissions, None), api.list(&forms, None))?;
            let _one = self.order.lock().await;
            let now_shown = {
                let state = self.lock();
                if place(&state, session).as_ref() != Some(&asker) {
                    continue;
                }
                shown(&state)
            };
            let name = |asked: &Value| asked["id"].as_str().map(str::to_owned);
            let all = permissions.iter().chain(&forms).filter_map(name);
            listed.insert(session.clone(), all.collect());
            // One that was answered during the read is not asked again.
            let new = |asked: &&Value| {
                let id = asked["id"].as_str().unwrap_or_default();
                !known.contains(id) && !now_shown.contains(id)
            };
            for asked in permissions.iter().filter(new) {
                self.permission_asked(session, asked);
            }
            for form in forms.iter().filter(new) {
                self.form_created(session, form);
            }
        }
        let _one = self.order.lock().await;
        self.update(|state, out| {
            let waits = |asked: &super::Pending| {
                let of_session = listed.get(&asked.session);
                of_session.is_some_and(|it| it.contains(asked.native.id()))
            };
            let gone = state.pending.iter().filter(|(_, it)| !waits(it));
            let gone: Vec<String> = gone.map(|(id, _)| id.clone()).collect();
            for id in gone {
                if let Some(asked) = state.forget(out, &id)
                    && !asked.answering
                {
                    asked.settle(out, "cancelled");
                }
            }
        });
        Ok(())
    }
}
