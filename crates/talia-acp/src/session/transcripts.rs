//! What subagents say and do, followed in the records their agent keeps and
//! written into their threads (`startSubagentTranscriptFollower`,
//! `drainSubagentTranscript` and `projectSubagentTranscriptEntry`).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use indexmap::IndexMap;
use serde_json::{Value, json};
use talia_contracts::OrchestrationV2ProviderFailureClass as FailureClass;
use talia_model::*;
use talia_provider::AdapterEvent;
use talia_provider::failure::{FailureInput, provider_failure};

use super::emit::Emit;
use super::subagents::Subagent;
use super::words::Own;
use super::{Shared, State};
use crate::flavor::{
    EntryContent, SiblingLaunch, SubagentStatus, SubagentTranscript, TranscriptEntry,
    TranscriptQuery,
};
use crate::item;
use crate::model::{CallStatus, ToolCall, mcp_identity};
use crate::prompt::strip_instructions;

/// How long after a look at a working subagent the next one is, growing while
/// nothing new is said.
const POLL: [i64; 3] = [1_000, 2_000, 5_000];
/// How long the last reads before a turn's end may take.
const LAST_READ: Duration = Duration::from_secs(5);
/// A subagent can be reported over before its record has the closing reply.
const TRAILING: [i64; 10] = [
    500, 1_000, 1_500, 2_000, 2_000, 3_000, 4_000, 5_000, 5_000, 6_000,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Working {
        quiet: usize,
    },
    /// Over, and not yet read to the end.
    Over,
    /// Read to the end, but for a closing reply that may still be written.
    Trailing {
        look: usize,
    },
    Done,
}

/// What has been written of one subagent's record.
#[derive(Debug)]
struct Follower {
    phase: Phase,
    due: Option<i64>,
    parked: bool,
    epoch: u32,
    fingerprints: HashMap<String, String>,
    started: HashMap<String, Timestamp>,
    /// The entries whose work goes on.
    open: IndexMap<String, TranscriptEntry>,
    /// What was said since it was last taken up.
    heard: HashSet<String>,
    /// Whether the last entry of each transcript is a reply.
    replies: HashMap<Option<String>, bool>,
    reply: String,
}

impl Follower {
    fn new(subagent: &Subagent, now: i64) -> Self {
        Self {
            phase: if subagent.is_working() {
                Phase::Working { quiet: 0 }
            } else {
                Phase::Over
            },
            due: Some(now),
            parked: subagent.parked,
            epoch: subagent.epoch,
            fingerprints: HashMap::new(),
            started: HashMap::new(),
            open: IndexMap::new(),
            heard: HashSet::new(),
            replies: HashMap::new(),
            reply: String::new(),
        }
    }

    fn settled(&self) -> bool {
        !self.replies.is_empty() && self.replies.values().all(|reply| *reply)
    }

    /// Takes in how the subagent now stands.
    fn see(&mut self, subagent: &Subagent, now: i64) {
        if subagent.epoch != self.epoch {
            self.epoch = subagent.epoch;
            self.heard.clear();
            self.replies.clear();
            self.reply.clear();
        }
        // A worker that slept and ended has said what it had to.
        let ended = self.parked && !subagent.parked;
        self.parked = subagent.parked;
        if subagent.is_working() {
            if !matches!(self.phase, Phase::Working { .. }) {
                self.phase = Phase::Working { quiet: 0 };
                self.due = Some(now);
            }
        } else if matches!(self.phase, Phase::Working { .. }) || ended {
            self.phase = Phase::Over;
            self.due = Some(now);
        }
    }
}

/// The followers of a session's subagents, by native session and task.
#[derive(Debug, Default)]
pub(super) struct Followers(IndexMap<(String, String), Follower>);

impl Followers {
    pub fn due(&self) -> Option<i64> {
        self.0.values().filter_map(|follower| follower.due).min()
    }
}

impl State {
    /// The subagents of `turn` that still work, as their records are known.
    fn working_keys(&self, turn: &ProviderTurnId) -> Vec<(String, String)> {
        let running = self.turn.as_ref().filter(|running| &running.id == turn);
        let Some(running) = running else {
            return Vec::new();
        };
        let working = running.subagents.iter().filter(|(_, it)| it.is_working());
        working
            .map(|(task, _)| (running.session.clone(), task.clone()))
            .collect()
    }

    /// Every subagent that is known, by native session: those of the turn, and
    /// those that are idle between turns.
    fn known_subagents(&self) -> IndexMap<(String, String), &Subagent> {
        let mut known = IndexMap::new();
        if let Some(turn) = &self.turn {
            for (task, subagent) in &turn.subagents {
                known.insert((turn.session.clone(), task.clone()), subagent);
            }
        }
        for (session, task, subagent) in self.background.idle_subagents() {
            known
                .entry((session.to_owned(), task.to_owned()))
                .or_insert(subagent);
        }
        known
    }

    /// Starts, wakes and ends followers as their subagents stand.
    pub(super) fn follow_subagents(&mut self, now: i64) {
        let mut followers = std::mem::take(&mut self.transcripts);
        for (key, subagent) in self.known_subagents() {
            match followers.0.get_mut(&key) {
                Some(follower) => follower.see(subagent, now),
                None => {
                    followers.0.insert(key, Follower::new(subagent, now));
                }
            }
        }
        self.transcripts = followers;
    }

    /// The records that are to be read now.
    fn transcripts_due(&mut self, now: i64) -> Vec<((String, String), TranscriptQuery)> {
        let due: Vec<(String, String)> = self
            .transcripts
            .0
            .iter()
            .filter(|(_, follower)| follower.due.is_some_and(|due| due <= now))
            .map(|(key, _)| key.clone())
            .collect();
        let known = self.known_subagents();
        let mut asked = Vec::new();
        let mut gone = Vec::new();
        for key in due {
            let Some(subagent) = known.get(&key) else {
                gone.push(key);
                continue;
            };
            let follower = &self.transcripts.0[&key];
            let over = matches!(follower.phase, Phase::Trailing { .. });
            if over && !subagent.may_reply_late() {
                gone.push(key);
                continue;
            }
            let finalize = !matches!(follower.phase, Phase::Working { .. });
            let query = self.transcript_query(&known, &key, subagent, finalize);
            asked.push((key, query));
        }
        for key in gone {
            if let Some(follower) = self.transcripts.0.get_mut(&key) {
                follower.phase = Phase::Done;
                follower.due = None;
            }
        }
        asked
    }

    /// What the record of one subagent is asked for.
    fn transcript_query(
        &self,
        known: &IndexMap<(String, String), &Subagent>,
        key: &(String, String),
        subagent: &Subagent,
        finalize: bool,
    ) -> TranscriptQuery {
        let (session, task) = (&key.0, &key.1);
        let siblings = known
            .iter()
            .filter(|(other, _)| &other.0 == session && &other.1 != task)
            .map(|((_, task), sibling)| SiblingLaunch {
                task: task.clone(),
                title: sibling.title().map(str::to_owned),
                prompt: sibling.prompt().to_owned(),
            })
            .collect();
        TranscriptQuery {
            session: session.clone(),
            task: task.clone(),
            child_session: subagent.session().map(str::to_owned),
            title: subagent.title().map(str::to_owned),
            prompt: subagent.prompt().to_owned(),
            instance: self.names.instance.clone(),
            siblings,
            finalize,
        }
    }

    /// The last read of the records of `keys`, whose subagents are about to be
    /// over.
    fn last_queries(
        &self,
        keys: Vec<(String, String)>,
    ) -> Vec<((String, String), TranscriptQuery)> {
        let known = self.known_subagents();
        keys.into_iter()
            .filter_map(|key| {
                let subagent = known.get(&key)?;
                let query = self.transcript_query(&known, &key, subagent, true);
                Some((key, query))
            })
            .collect()
    }

    /// Writes what a read of a record brought. Says whether that is new.
    pub(super) fn write_transcript(
        &mut self,
        key: &(String, String),
        finalize: bool,
        read: SubagentTranscript,
        searched: &dyn Fn(&str) -> bool,
        out: &mut Vec<AdapterEvent>,
        now: Timestamp,
    ) -> bool {
        let known = self.known_subagents();
        let Some(subagent) = known.get(key).map(|subagent| (*subagent).clone()) else {
            return false;
        };
        let Some(mut follower) = self.transcripts.0.shift_remove(key) else {
            return false;
        };
        let names = self.names.clone();
        let mut emit = Emit {
            names: &names,
            now,
            out,
        };
        let mut writer = Writer {
            follower: &mut follower,
            subagent: &subagent,
            key,
            searched,
            own: subagent.own.clone(),
            natives: Vec::new(),
        };
        let mut changed = false;
        let mut seen = HashSet::new();
        for entry in &read.entries {
            seen.insert(entry.id.clone());
            if writer.entry(&mut emit, entry) {
                changed = true;
                writer.follower.heard.insert(entry.id.clone());
            }
            if writer.follower.heard.contains(&entry.id) {
                let reply = matches!(entry.content, EntryContent::Assistant(_));
                writer.follower.replies.insert(entry.child.clone(), reply);
            }
        }
        if finalize {
            // What scrolled out of the part that is read is over too.
            let open: Vec<TranscriptEntry> = writer
                .follower
                .open
                .values()
                .filter(|entry| !seen.contains(&entry.id))
                .cloned()
                .collect();
            for mut entry in open {
                match &mut entry.content {
                    EntryContent::Reasoning { running, .. } => *running = false,
                    EntryContent::Tool { call, interrupted } => {
                        call.status = Some(CallStatus::Failed);
                        *interrupted = true;
                    }
                    _ => {}
                }
                changed |= writer.entry(&mut emit, &entry);
                writer.follower.open.shift_remove(&entry.id);
            }
        }

        let natives = writer.natives;
        let now = now.epoch_millis();
        match follower.phase {
            Phase::Working { quiet } => {
                let quiet = if changed {
                    0
                } else {
                    (quiet + 1).min(POLL.len() - 1)
                };
                follower.phase = Phase::Working { quiet };
                follower.due = Some(now + POLL[quiet]);
            }
            Phase::Over if subagent.may_reply_late() && !follower.settled() => {
                follower.phase = Phase::Trailing { look: 0 };
                follower.due = Some(now + TRAILING[0]);
            }
            Phase::Trailing { look } if !follower.settled() && look + 1 < TRAILING.len() => {
                follower.phase = Phase::Trailing { look: look + 1 };
                follower.due = Some(now + TRAILING[look + 1]);
            }
            Phase::Over | Phase::Trailing { .. } | Phase::Done => {
                follower.phase = Phase::Done;
                follower.due = None;
            }
        }
        let learned = Learned {
            said: (!follower.reply.is_empty()).then(|| follower.reply.clone()),
            natives,
            model: read.model,
            selection: read.model_selection,
            reply: (!subagent.is_working() && !follower.reply.is_empty())
                .then(|| follower.reply.clone()),
        };
        self.transcripts.0.insert(key.clone(), follower);
        self.teach(key, &learned, &mut emit);
        changed
    }

    /// Puts what a record says of its subagent into the subagent's own record.
    fn teach(&mut self, key: &(String, String), learned: &Learned, emit: &mut Emit<'_>) {
        let (session, task) = key;
        let mut shown = false;
        if let Some(turn) = self.turn.as_mut()
            && &turn.session == session
        {
            shown = turn.teach_subagent(emit, task, learned);
        }
        if let Some(subagent) = self.background.idle_subagent(session, task) {
            subagent.followed(learned);
            if subagent.learn(learned) {
                // The turn that started it may be over.
                subagent.write_again(emit, !shown);
            }
        }
    }
}

/// What a record says of its subagent beside what it did.
pub(super) struct Learned {
    pub model: Option<String>,
    pub selection: Option<ModelSelection>,
    /// The closing words of one that is over.
    pub reply: Option<String>,
    /// The last reply that the record has given its thread.
    pub said: Option<String>,
    /// The record's items, which take places among the thread's.
    pub natives: Vec<String>,
}

struct Writer<'a> {
    follower: &'a mut Follower,
    subagent: &'a Subagent,
    key: &'a (String, String),
    searched: &'a dyn Fn(&str) -> bool,
    /// Says where each item of the thread stands.
    own: Own,
    natives: Vec<String>,
}

impl Writer<'_> {
    /// Writes one entry, unless it says what it said before.
    fn entry(&mut self, emit: &mut Emit<'_>, entry: &TranscriptEntry) -> bool {
        let fingerprint = format!("{:?}", entry.content);
        if self.follower.fingerprints.get(&entry.id) == Some(&fingerprint) {
            return false;
        }
        self.follower
            .fingerprints
            .insert(entry.id.clone(), fingerprint);
        let (session, task) = self.key;
        let native = format!("{session}:{task}:transcript:{}", entry.id);
        let now = emit.now;
        let started = *self
            .follower
            .started
            .entry(entry.id.clone())
            .or_insert_with(|| entry.created_at.unwrap_or(now));
        let ordinal = self.own.ordinal(&native);
        self.natives.push(native.clone());
        let root = emit.names.node(&format!("{task}:child-root"));
        let thread = self.subagent.thread();
        let id = emit.names.item(&native);
        let mut item = json!({
            "id": id,
            "threadId": thread,
            "runId": null,
            "nodeId": root,
            "providerThreadId": self.subagent.provider_thread(),
            "providerTurnId": null,
            "nativeItemRef": emit.names.native(&native, "strong"),
            "parentItemId": null,
            "ordinal": ordinal,
            "startedAt": started,
            "updatedAt": now,
        });
        let open = match &entry.content {
            EntryContent::Reasoning {
                title,
                text,
                running,
            } => {
                let status = if *running { "running" } else { "completed" };
                add(
                    &mut item,
                    json!({
                        "status": status,
                        "title": title,
                        "completedAt": (!running).then_some(now),
                        "type": "reasoning",
                        "text": text,
                        "streaming": running,
                    }),
                );
                *running
            }
            EntryContent::Assistant(text) | EntryContent::User(text) => {
                let user = matches!(entry.content, EntryContent::User(_));
                let at = entry.created_at.unwrap_or(now);
                let message = emit.names.message(&native);
                let text = if user {
                    strip_instructions(text)
                } else {
                    self.follower.reply.clone_from(text);
                    text
                };
                let mut said = json!({
                    "createdBy": "agent",
                    "creationSource": "provider",
                    "id": message,
                    "threadId": thread,
                    "runId": null,
                    "nodeId": root,
                    "role": if user { "user" } else { "assistant" },
                    "text": text,
                    "attachments": [],
                    "streaming": false,
                    "createdAt": at,
                    "updatedAt": at,
                });
                add(
                    &mut item,
                    json!({
                        "nativeItemRef": emit.names.native(&native, "weak"),
                        "status": "completed",
                        "title": null,
                        "startedAt": at,
                        "completedAt": at,
                        "updatedAt": at,
                        "messageId": message,
                        "text": text,
                    }),
                );
                if user {
                    let sender = self.subagent.parent();
                    add(&mut said, json!({"senderThreadId": sender}));
                    add(
                        &mut item,
                        json!({
                            "createdBy": "agent",
                            "creationSource": "provider",
                            "type": "user_message",
                            "senderThreadId": sender,
                            "inputIntent": "turn_start",
                            "attachments": [],
                        }),
                    );
                } else {
                    add(
                        &mut item,
                        json!({"type": "assistant_message", "streaming": false}),
                    );
                }
                emit.message(said);
                false
            }
            EntryContent::Error(message) => {
                let failure = provider_failure(FailureInput {
                    message: Some(message),
                    class: Some(FailureClass::ProviderError),
                    ..FailureInput::default()
                });
                add(
                    &mut item,
                    json!({
                        "status": "failed",
                        "title": null,
                        "completedAt": now,
                        "type": "error",
                        "failure": failure,
                    }),
                );
                false
            }
            EntryContent::Tool { call, interrupted } => {
                let status = tool_status(call, *interrupted);
                let over = matches!(status, "completed" | "failed" | "interrupted");
                add(
                    &mut item,
                    json!({
                        "status": status,
                        "title": call.title,
                        "completedAt": over.then_some(now),
                    }),
                );
                let fields = match mcp_identity(call) {
                    Some(identity) => item::mcp_fields(call, &identity),
                    None => item::fields(call, status, self.searched),
                };
                if let Value::Object(item) = &mut item {
                    item.extend(fields);
                }
                !over
            }
        };
        if open {
            self.follower.open.insert(entry.id.clone(), entry.clone());
        } else {
            self.follower.open.shift_remove(&entry.id);
        }
        emit.item(item);
        true
    }
}

fn add(to: &mut Value, fields: Value) {
    if let (Value::Object(to), Value::Object(fields)) = (to, fields) {
        to.extend(fields);
    }
}

fn tool_status(call: &ToolCall, interrupted: bool) -> &'static str {
    if interrupted {
        return "interrupted";
    }
    match call.status {
        Some(CallStatus::Completed) => "completed",
        Some(CallStatus::Failed) => "failed",
        Some(CallStatus::Pending) => "pending",
        _ => "running",
    }
}

impl Shared {
    /// Reads the records that are due and writes what is new in them.
    pub(super) async fn read_transcripts(self: &Arc<Self>) {
        // What was just read may show that a subagent is done.
        if self.drain_transcripts().await {
            self.reconcile(true).await;
        }
    }

    /// Reads the records that are due. Whether anything was new.
    async fn drain_transcripts(&self) -> bool {
        let flavor = &self.adapter.flavor;
        if !flavor.follows_subagents() {
            return false;
        }
        let _one = self.draining.lock().await;
        let now = self.adapter.host.env.clock.now_millis();
        let asked = self.lock().transcripts_due(now);
        let mut changed = false;
        for (key, query) in asked {
            let finalize = query.finalize;
            let read = flavor.subagent_transcript(query).await;
            let searched = self.searched();
            changed |= self.update(|state, out, now| {
                state.write_transcript(&key, finalize, read, &searched, out, now)
            });
        }
        changed
    }

    /// Reads to the end the records of `keys`, due or not.
    pub(super) async fn last_transcripts(
        &self,
        keys: Vec<(String, String)>,
    ) -> IndexMap<(String, String), SubagentTranscript> {
        let flavor = &self.adapter.flavor;
        let mut read = IndexMap::new();
        if flavor.follows_subagents() {
            let asked = self.lock().last_queries(keys);
            for (key, query) in asked {
                read.insert(key, flavor.subagent_transcript(query).await);
            }
        }
        read
    }

    /// Reads to the end the records of the subagents that still work, before
    /// the turn that is about to end says that they are over: their threads
    /// get their last words, and no row is left running.
    pub(super) async fn close_transcripts(&self, turn: &ProviderTurnId) {
        if !self.adapter.flavor.follows_subagents() {
            return;
        }
        // A Stop waits behind this: a disk that hangs must not hold it up, nor a
        // look at the records that hangs and has the lock.
        let last = async {
            let one = self.draining.lock().await;
            let keys = self.lock().working_keys(turn);
            let read = self.last_transcripts(keys.clone()).await;
            (one, keys, read)
        };
        let clock = &*self.adapter.host.env.clock;
        let last = talia_prims::clock::timeout(clock, LAST_READ, last).await;
        let Some((_one, keys, read)) = last.filter(|(_, keys, _)| !keys.is_empty()) else {
            return;
        };
        let searched = self.searched();
        self.update(|state, out, now| {
            if state.working_keys(turn) != keys {
                return;
            }
            for (key, read) in read {
                state.write_transcript(&key, true, read, &searched, out, now);
            }
        });
    }

    /// Whether a file that a record names was there to be searched.
    pub(super) fn searched(&self) -> impl Fn(&str) -> bool + use<> {
        let cwd = self.cwd.clone();
        move |path: &str| std::path::Path::new(&cwd).join(path).is_file()
    }
}

/// The states in which a subagent's closing reply may still come.
pub(super) fn may_reply_late(status: SubagentStatus) -> bool {
    matches!(status, SubagentStatus::Idle | SubagentStatus::Completed)
}
