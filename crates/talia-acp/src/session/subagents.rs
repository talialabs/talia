//! The subagents an agent starts: the records beside the turn that started them
//! (`emitSubagent`, and what `finalizeTurn` does with them).

use std::collections::HashSet;

use serde_json::{Value, json};
use talia_model::*;

use super::emit::Emit;
use super::transcripts::{Learned, may_reply_late};
use super::turn::{Ending, Turn};
use super::words::{Own, Place};
use crate::flavor::{SubagentReport, SubagentStatus};
use crate::model::CallStatus;
use crate::update::Update;

/// A subagent of the running turn, or one that sleeps between turns.
/// The first item of a subagent's thread is the task it was given.

#[derive(Debug, Clone)]
pub(crate) struct Subagent {
    /// What is known of it: the prompt and title it started with, the rest as
    /// last said.
    report: SubagentReport,
    thread: ThreadId,
    ordinal: i64,
    provider_thread: Option<ProviderThreadId>,
    started: Timestamp,
    /// Idle, and waiting to be woken.
    pub parked: bool,
    /// Counts the times it was taken up again.
    pub epoch: u32,
    /// The sessions of its call's workers, where they were learnt.
    pub workers: Option<Vec<String>>,
    /// The model of the catalogue it runs on, where its record showed one.
    selection: Option<ModelSelection>,
    /// Whether its result has been written into its thread, or its record
    /// has shown the reply.
    answered: bool,
    /// The last reply its record has shown.
    said: Option<String>,
    /// What it said and called in its own session.
    pub own: Own,
    /// The subagent as it was last written.
    record: Records,
    /// An end that was told of while nothing read the turns.
    told_over: Option<(SubagentStatus, Option<String>)>,
}

/// What stands of a subagent: its record, its nodes on both sides and its row.
#[derive(Debug, Clone, Default)]
struct Records {
    task: Value,
    run_node: Value,
    root_node: Value,
    item: Value,
}

impl Subagent {
    /// Its own work, and where that is written.
    fn words(&mut self) -> (&mut Own, Place<'_>) {
        let place = Place {
            task: &self.report.task,
            thread: &self.thread,
            provider_thread: self.provider_thread.as_ref(),
        };
        (&mut self.own, place)
    }

    pub fn status(&self) -> SubagentStatus {
        self.report.status
    }

    pub fn session(&self) -> Option<&str> {
        self.report.session.as_deref()
    }

    /// Whether the report is about this one.
    pub(super) fn is_of(&self, report: &SubagentReport) -> bool {
        let same = report.session.is_some() && self.report.session == report.session;
        same || self.report.task == report.task
    }

    /// The claim of a card of an earlier turn to a report, the higher the
    /// better: that of the very task first, then one at work.
    pub(super) fn claim(&self, report: &SubagentReport) -> Option<(bool, bool)> {
        let task = self.report.task == report.task;
        self.is_of(report).then(|| (task, self.is_working()))
    }

    /// The claim of the card of a child that a finished turn keeps, over or
    /// not: none where another call than its own names the session of one that
    /// is over, which launches the child anew.
    pub(super) fn claim_of_child(
        &self,
        report: &SubagentReport,
        call: &str,
    ) -> Option<(bool, bool)> {
        let launcher = self.report.task == report.task && report.task == call;
        let anew = !self.is_working() && !is_over(report.status) && !launcher;
        self.claim(report).filter(|_| !anew)
    }

    pub(super) fn task(&self) -> &str {
        &self.report.task
    }

    pub(super) fn is_working(&self) -> bool {
        !is_over(self.report.status)
    }

    pub(super) fn may_reply_late(&self) -> bool {
        may_reply_late(self.report.status)
    }

    pub(super) fn title(&self) -> Option<&str> {
        self.report.title.as_deref()
    }

    pub(super) fn prompt(&self) -> &str {
        &self.report.prompt
    }

    pub(super) fn thread(&self) -> &ThreadId {
        &self.thread
    }

    pub(super) fn provider_thread(&self) -> Option<&ProviderThreadId> {
        self.provider_thread.as_ref()
    }

    /// The thread that started it.
    pub(super) fn parent(&self) -> &Value {
        &self.record.task["threadId"]
    }

    /// Takes in what its thread was given from its record.
    pub(super) fn followed(&mut self, learned: &Learned) {
        self.answered |= learned.said.is_some();
        if learned.said.is_some() {
            self.said.clone_from(&learned.said);
        }
        // The places that the record's items took, in the order they took them.
        for native in &learned.natives {
            self.own.ordinal(native);
        }
    }

    /// Takes in what its record says of it; whether that changes anything.
    pub(super) fn learn(&mut self, learned: &Learned) -> bool {
        let mut changed = false;
        if let Some(model) = &learned.model
            && (self.report.model.as_ref() != Some(model) || self.selection != learned.selection)
        {
            self.report.model = Some(model.clone());
            self.selection.clone_from(&learned.selection);
            changed = true;
        }
        if let Some(reply) = &learned.reply
            && self.report.result.is_none()
        {
            self.report.result = Some(reply.clone());
            changed = true;
        }
        changed
    }

    /// Writes what was learnt into its record alone, which `tell` sends for a
    /// subagent no turn shows.
    pub(super) fn write_again(&mut self, emit: &mut Emit<'_>, tell: bool) {
        let Value::Object(record) = &mut self.record.task else {
            return;
        };
        record.insert("model".to_owned(), json!(self.report.model));
        record.insert("result".to_owned(), json!(self.report.result));
        if let Some(selection) = &self.selection {
            record.insert("modelSelection".to_owned(), json!(selection));
        }
        record.insert("updatedAt".to_owned(), json!(emit.now));
        if tell {
            emit.session_subagent(self.record.task.clone());
        }
    }

    /// Says that it sleeps or no longer does. The run that started it may be
    /// over, so the record stands for itself (`setSubagentParked`).
    pub fn park(&mut self, emit: &mut Emit<'_>, parked: bool) {
        self.parked = parked;
        let Value::Object(record) = &mut self.record.task else {
            return;
        };
        if parked {
            record.insert("parked".to_owned(), json!(true));
        } else {
            record.shift_remove("parked");
        }
        record.insert("updatedAt".to_owned(), json!(emit.now));
        emit.session_subagent(self.record.task.clone());
    }

    /// One update of its session.
    pub fn hear(&mut self, emit: &mut Emit<'_>, update: Update, commands: Option<&Vec<String>>) {
        let (own, place) = self.words();
        own.update(emit, &place, update, commands);
    }

    /// Writes what has been held back of its words.
    pub fn flush(&mut self, emit: &mut Emit<'_>) {
        let (own, place) = self.words();
        own.flush(emit, &place);
    }

    /// Keeps an end that is told while nothing reads the turns
    /// (`mutateCarryoverSubagentStatus`). The first one counts.
    pub fn over_later(&mut self, status: SubagentStatus, result: Option<String>) {
        self.told_over.get_or_insert((status, result));
    }

    /// Writes an end that was kept (`projectDeferredCarryoverTerminals`).
    /// Returns whether there was one.
    pub fn show_end(&mut self, emit: &mut Emit<'_>) -> bool {
        let Some((status, result)) = self.told_over.take() else {
            return false;
        };
        self.over(emit, status, result);
        true
    }

    /// Ends a subagent from its records, when the turn that started it is over
    /// (`projectCarryoverSubagentStatus`).
    pub fn over(&mut self, emit: &mut Emit<'_>, status: SubagentStatus, result: Option<String>) {
        let (own, place) = self.words();
        own.flush(emit, &place);
        own.end_calls(emit, &place);
        self.report.status = status;
        self.report.result = result
            .filter(|text| !text.is_empty())
            .or(self.report.result.take())
            .or_else(|| self.own.last_words());
        let now = emit.now;
        let records = &mut self.record;
        for record in [
            &mut records.task,
            &mut records.run_node,
            &mut records.root_node,
            &mut records.item,
        ] {
            record["status"] = json!(status);
            record["completedAt"] = json!(is_over(status).then_some(now));
        }
        records.task["result"] = json!(self.report.result);
        records.task["updatedAt"] = json!(now);
        records.item["result"] = json!(self.report.result);
        records.item["updatedAt"] = json!(now);
        emit.node(records.run_node.clone());
        emit.node(records.root_node.clone());
        emit.subagent(records.task.clone());
        emit.item(records.item.clone());
    }
}

/// `acpSubagentStatusIsTerminal`
pub(super) fn is_over(status: SubagentStatus) -> bool {
    !matches!(
        status,
        SubagentStatus::Pending | SubagentStatus::Running | SubagentStatus::Waiting
    )
}

impl Turn {
    /// Takes in what a tool call says about a subagent.
    pub fn subagent(&mut self, emit: &mut Emit<'_>, report: SubagentReport) {
        self.subagent_parked(emit, report, false);
    }

    /// The same, saying whether an idle subagent waits to be woken.
    pub fn subagent_parked(
        &mut self,
        emit: &mut Emit<'_>,
        mut report: SubagentReport,
        parked: bool,
    ) {
        // A failed child's result explains the failure; it is not its reply.
        let failed = report.status == SubagentStatus::Failed;
        let reply = report.result.clone().filter(|_| !failed);
        // Some agents answer Stop by failing what was running.
        let guesses = self.cancel_check.is_none();
        if guesses && self.interrupted && report.status == SubagentStatus::Failed {
            report.status = SubagentStatus::Interrupted;
        }
        report.model = report
            .model
            .map(|model| talia_prims::js::trim(&model).to_owned())
            .filter(|model| !model.is_empty());
        let known = self.subagents.get(&report.task).or_else(|| {
            let session = report.session.as_ref()?;
            let mut all = self.subagents.values();
            all.find(|known| known.report.session.as_ref() == Some(session))
        });
        let (mut subagent, is_new) = match known.cloned() {
            Some(mut known) => {
                let over = is_over(report.status);
                let same = known.report.status == report.status && known.parked == parked;
                if is_over(known.report.status) && (!over || same) {
                    return;
                }
                known.report.status = report.status;
                known.report.model = report.model.or(known.report.model);
                known.report.result = report.result.or(known.report.result);
                (known, false)
            }
            None => {
                if report.prompt.is_empty() && report.title.is_none() {
                    return;
                }
                self.close_texts_for_tool(emit);
                let native = format!("{}:task:{}", self.session, report.task);
                let thread = derive::subagent_thread(
                    &emit.names.driver,
                    Some(&emit.names.instance),
                    &native,
                    |_| false,
                );
                let mut first = report.clone();
                first.session = None;
                let subagent = Subagent {
                    report: first,
                    thread,
                    ordinal: self.ordinal(&report.task),
                    provider_thread: None,
                    started: emit.now,
                    parked: false,
                    epoch: 0,
                    workers: None,
                    selection: None,
                    answered: false,
                    said: None,
                    own: Own::default(),
                    record: Records::default(),
                    told_over: None,
                };
                (subagent, true)
            }
        };
        if is_new {
            let number = self.subagents.len() + 1;
            self.open_subagent_thread(emit, &subagent, number);
        }
        if subagent.report.session.is_none()
            && let Some(session) = report.session
        {
            subagent.provider_thread = Some(self.subagent_session(emit, &subagent, &session));
            subagent.report.session = Some(session);
        }
        subagent.parked = parked && subagent.report.status == SubagentStatus::Idle;
        // One that is over, and reported no result, said it in its record.
        if is_over(subagent.report.status) && subagent.report.result.is_none() && !failed {
            subagent.report.result.clone_from(&subagent.said);
        }
        let reply = reply.filter(|text| !text.is_empty());
        // The result is the last word only of one that said nothing itself, and
        // that of one that failed says why it failed.
        let status = subagent.report.status;
        if let Some(text) = reply
            && !subagent.answered
            && !subagent.own.spoke
            && !matches!(status, SubagentStatus::Running | SubagentStatus::Failed)
        {
            let (own, place) = subagent.words();
            own.say(emit, &place, None, &text, true);
            subagent.answered = true;
        }
        self.keep_subagent(emit, subagent);
    }

    fn keep_subagent(&mut self, emit: &mut Emit<'_>, mut subagent: Subagent) {
        let status = subagent.report.status;
        if is_over(status) {
            let (own, place) = subagent.words();
            own.flush(emit, &place);
            // One that works beside the turns may still report on its calls
            // when it has completed.
            if !(self.subagents_outlive && status == SubagentStatus::Completed) {
                own.end_calls(emit, &place);
            }
        }
        if subagent.report.result.is_none() {
            subagent.report.result = subagent.own.last_words();
        }
        subagent.record = self.subagent_records(emit, &subagent);
        self.subagents
            .insert(subagent.report.task.clone(), subagent);
    }

    /// What a subagent's own record says of it. False when the turn does not
    /// show it.
    pub(super) fn teach_subagent(
        &mut self,
        emit: &mut Emit<'_>,
        task: &str,
        learned: &Learned,
    ) -> bool {
        let Some(subagent) = self.subagents.get_mut(task) else {
            return false;
        };
        subagent.followed(learned);
        let mut subagent = subagent.clone();
        if subagent.learn(learned) {
            self.keep_subagent(emit, subagent);
        }
        true
    }

    /// Takes a subagent of an earlier turn, or one that was over, up in this
    /// one.
    pub fn resume_subagent(&mut self, emit: &mut Emit<'_>, mut subagent: Subagent) {
        subagent.ordinal = self.ordinal(&subagent.report.task);
        subagent.parked = false;
        // One that still works goes on as it was; only its turn is another.
        if is_over(subagent.report.status) {
            subagent.epoch += 1;
            subagent.report.result = None;
            // A new execution replaces its result.
            subagent.answered = false;
            subagent.own.restart();
            subagent.said = None;
            // A settled thread is unsettled only by work that began after it
            // settled.
            subagent.started = emit.now;
        }
        subagent.report.status = SubagentStatus::Running;
        self.keep_subagent(emit, subagent);
    }

    /// Writes what the subagent of `task` has open once more.
    pub(super) fn show_subagent_calls(&mut self, emit: &mut Emit<'_>, task: &str) {
        if let Some(subagent) = self.subagents.get_mut(task) {
            let (own, place) = subagent.words();
            own.show_open_calls(emit, &place);
        }
    }

    /// The subagent of `task` begins anew: what it said is no longer of what
    /// it does now.
    pub(super) fn restart_subagent(&mut self, emit: &mut Emit<'_>, task: &str) {
        if let Some(subagent) = self.subagents.get_mut(task) {
            subagent.flush(emit);
            subagent.report.result = None;
            subagent.answered = false;
            subagent.said = None;
            subagent.own.forget_words();
        }
    }

    /// Ends what the subagent of `task` has open (`terminalizeSubagentTools`).
    pub(super) fn end_subagent_calls(&mut self, emit: &mut Emit<'_>, task: &str) {
        if let Some(subagent) = self.subagents.get_mut(task) {
            // Its held words are written with the card's end, after them.
            let (own, place) = subagent.words();
            own.end_calls(emit, &place);
        }
    }

    pub fn knows_subagent(&self, task: &str, session: &str) -> bool {
        self.subagents.contains_key(task) || self.has_subagent_session(session)
    }

    pub fn has_subagent_session(&self, session: &str) -> bool {
        self.subagents
            .values()
            .any(|known| known.report.session.as_deref() == Some(session))
    }

    /// The subagent that runs in this session: one at work, if any is.
    pub fn subagent_of(&mut self, session: &str) -> Option<&mut Subagent> {
        let all = self.subagents.values_mut();
        let of = all.filter(|known| known.report.session.as_deref() == Some(session));
        of.min_by_key(|known| !known.is_working())
    }

    /// Writes the words of subagents that were held back long enough.
    pub fn flush_subagent_words(&mut self, emit: &mut Emit<'_>) {
        for subagent in self.subagents.values_mut() {
            if subagent.own.due().is_some_and(|due| due <= emit.now) {
                let (own, place) = subagent.words();
                own.flush(emit, &place);
            }
        }
    }

    /// When held words of a subagent are next due.
    pub fn subagent_words_due(&self) -> Option<Timestamp> {
        self.subagents
            .values()
            .filter_map(|subagent| subagent.own.due())
            .min()
    }

    pub fn has_working_subagents(&self) -> bool {
        self.subagents
            .values()
            .any(|subagent| !is_over(subagent.report.status))
    }

    /// `canIdleOutlivingSubagent`: it runs and the call that launched it is over.
    pub fn can_idle(&self, task: &str, status: SubagentStatus, allow_idle: bool) -> bool {
        allow_idle
            && status == SubagentStatus::Running
            && self.tools.get(task).is_none_or(|call| {
                matches!(
                    call.status,
                    Some(CallStatus::Completed | CallStatus::Failed)
                )
            })
    }

    pub fn idle_subagent(&mut self, emit: &mut Emit<'_>, task: &str, parked: bool) {
        let Some(known) = self.subagents.get(task) else {
            return;
        };
        let report = SubagentReport {
            status: SubagentStatus::Idle,
            result: None,
            ..known.report.clone()
        };
        self.subagent_parked(emit, report, parked);
    }

    /// The thread the subagent's words are read in, with the task it was given.
    fn open_subagent_thread(&mut self, emit: &mut Emit<'_>, subagent: &Subagent, number: usize) {
        let report = &subagent.report;
        let parent = &self.input.app_thread;
        let now = emit.now;
        let title = talia_rules::subagent_thread_title(
            parent.title.as_str(),
            report.title.as_deref(),
            &report.prompt,
            number as u64,
        );
        let mut selection = self.input.model_selection.clone();
        if let Some(Ok(model)) = report.model.as_deref().map(str::parse) {
            selection.model = model;
        }
        let node = emit.names.node(&report.task);
        match child_thread(
            parent,
            subagent.thread.clone(),
            node,
            &title,
            selection,
            now,
        ) {
            Some(thread) => emit
                .out
                .push(talia_provider::AdapterEvent::AppThreadCreated {
                    thread: Box::new(thread),
                    create_only: false,
                }),
            None => tracing::error!("a subagent's thread has no title"),
        }
        let native = format!("{}:prompt", report.task);
        let id = emit.names.message(&native);
        let root = emit.names.node(&format!("{}:child-root", report.task));
        let sender = &self.input.thread_id;
        emit.message(json!({
            "createdBy": "agent",
            "creationSource": "provider",
            "id": id,
            "threadId": subagent.thread,
            "runId": null,
            "nodeId": root,
            "role": "user",
            "senderThreadId": sender,
            "text": report.prompt,
            "attachments": [],
            "streaming": false,
            "createdAt": now,
            "updatedAt": now,
        }));
        emit.item(json!({
            "id": emit.names.item(&native),
            "threadId": subagent.thread,
            "runId": null,
            "nodeId": root,
            "providerThreadId": null,
            "providerTurnId": null,
            "nativeItemRef": emit.names.native(&native, "weak"),
            "parentItemId": null,
            "ordinal": 100,
            "status": "completed",
            "title": null,
            "startedAt": now,
            "completedAt": now,
            "updatedAt": now,
            "messageId": id,
            "text": report.prompt,
            "createdBy": "agent",
            "creationSource": "provider",
            "type": "user_message",
            "senderThreadId": sender,
            "inputIntent": "turn_start",
            "attachments": [],
        }));
    }

    /// Writes more that a subagent was asked to do into its thread.
    pub(super) fn tell_subagent(
        &mut self,
        emit: &mut Emit<'_>,
        task: &str,
        native: &str,
        text: &str,
    ) {
        let Some(subagent) = self.subagents.get_mut(task) else {
            return;
        };
        let ordinal = subagent.own.ordinal(native);
        let thread = subagent.thread.clone();
        let provider_thread = subagent.provider_thread.clone();
        let id = emit.names.message(native);
        let root = emit.names.node(&format!("{task}:child-root"));
        let sender = &self.input.thread_id;
        let now = emit.now;
        emit.message(json!({
            "createdBy": "agent",
            "creationSource": "provider",
            "id": id,
            "threadId": thread,
            "runId": null,
            "nodeId": root,
            "role": "user",
            "senderThreadId": sender,
            "text": text,
            "attachments": [],
            "streaming": false,
            "createdAt": now,
            "updatedAt": now,
        }));
        emit.item(json!({
            "id": emit.names.item(native),
            "threadId": thread,
            "runId": null,
            "nodeId": root,
            "providerThreadId": provider_thread,
            "providerTurnId": null,
            "nativeItemRef": emit.names.native(native, "weak"),
            "parentItemId": null,
            "ordinal": ordinal,
            "status": "completed",
            "title": null,
            "startedAt": now,
            "completedAt": now,
            "updatedAt": now,
            "messageId": id,
            "text": text,
            "createdBy": "agent",
            "creationSource": "provider",
            "type": "user_message",
            "senderThreadId": sender,
            "inputIntent": "turn_start",
            "attachments": [],
        }));
    }

    /// The record of the session the subagent runs in (`makeProviderThread`).
    fn subagent_session(
        &self,
        emit: &mut Emit<'_>,
        subagent: &Subagent,
        session: &str,
    ) -> ProviderThreadId {
        let names = emit.names;
        let id = derive::provider_thread(&names.driver, Some(&names.instance), session);
        let thread = super::emit::record::<ProviderThread>(
            &names.driver,
            json!({
                "id": id,
                "driver": names.driver,
                "providerInstanceId": names.instance,
                "providerSessionId": self.input.provider_thread.provider_session_id,
                "appThreadId": subagent.thread,
                "ownerNodeId": null,
                "nativeThreadRef": names.native(session, "strong"),
                "nativeConversationHeadRef": null,
                "status": "idle",
                "firstRunOrdinal": null,
                "lastRunOrdinal": null,
                "handoffIds": [],
                "forkedFrom": {
                    "providerThreadId": self.input.provider_thread.id,
                    "providerTurnId": self.id,
                },
                "contextUsage": null,
                "nativeMetadata": names.scoped.then(|| json!({"itemIdentityVersion": 2})),
                "createdAt": emit.now,
                "updatedAt": emit.now,
            }),
        );
        match thread {
            Ok(thread) => emit.thread(thread, false),
            Err(error) => tracing::error!(%error, "dropped the session of a subagent"),
        }
        id
    }

    /// The subagent as it now is: in the turn, and in its own thread.
    fn subagent_records(&self, emit: &mut Emit<'_>, subagent: &Subagent) -> Records {
        let report = &subagent.report;
        let status = report.status;
        let now = emit.now;
        let completed = is_over(status).then_some(now);
        let node = emit.names.node(&report.task);
        let native = emit.names.native(&report.task, "strong");
        let turn = &self.input;
        let selection = &turn.model_selection;
        let driver = &emit.names.driver;
        let mut task = json!({
            "id": node,
            "threadId": turn.thread_id,
            "runId": turn.run_id,
            "parentNodeId": turn.root_node_id,
            "origin": "provider_native",
            "createdBy": "agent",
            "driver": driver,
            "providerInstanceId": selection.instance_id,
            "providerThreadId": subagent.provider_thread,
            "childThreadId": subagent.thread,
            "nativeTaskRef": native,
            "prompt": report.prompt,
            "title": report.title,
            "result": report.result,
            "startedAt": subagent.started,
            "model": report.model,
            "status": status,
            "completedAt": completed,
            "updatedAt": now,
        });
        if subagent.parked {
            task["parked"] = json!(true);
        }
        if let Some(selection) = &subagent.selection {
            task["modelSelection"] = json!(selection);
        }
        let in_turn = json!({
            "id": node,
            "threadId": turn.thread_id,
            "runId": turn.run_id,
            "parentNodeId": turn.root_node_id,
            "rootNodeId": turn.root_node_id,
            "kind": "subagent",
            "status": status,
            "countsForRun": false,
            "providerThreadId": turn.provider_thread.id,
            "providerTurnId": self.id,
            "nativeItemRef": native,
            "runtimeRequestId": null,
            "checkpointScopeId": null,
            "startedAt": subagent.started,
            "completedAt": completed,
        });
        let root = emit.names.node(&format!("{}:child-root", report.task));
        let own: Value = json!({
            "id": root,
            "threadId": subagent.thread,
            "runId": null,
            "parentNodeId": null,
            "rootNodeId": root,
            "kind": "root_turn",
            "status": status,
            "countsForRun": false,
            "providerThreadId": subagent.provider_thread,
            "providerTurnId": null,
            "nativeItemRef": native,
            "runtimeRequestId": null,
            "checkpointScopeId": null,
            "startedAt": subagent.started,
            "completedAt": completed,
        });
        let item = json!({
            "id": emit.names.item(&report.task),
            "threadId": turn.thread_id,
            "runId": turn.run_id,
            "nodeId": node,
            "providerThreadId": turn.provider_thread.id,
            "providerTurnId": self.id,
            "nativeItemRef": native,
            "parentItemId": null,
            "ordinal": subagent.ordinal,
            "status": status,
            "title": report.title,
            "startedAt": subagent.started,
            "completedAt": completed,
            "updatedAt": now,
            "type": "subagent",
            "subagentId": node,
            "origin": "provider_native",
            "driver": driver,
            "providerInstanceId": selection.instance_id,
            "childThreadId": subagent.thread,
            "prompt": report.prompt,
            "result": report.result,
        });
        emit.node(in_turn.clone());
        emit.subagent(task.clone());
        emit.node(own.clone());
        emit.item(item.clone());
        Records {
            task,
            run_node: in_turn,
            root_node: own,
            item,
        }
    }

    /// The subagents that still work, with their words written.
    pub fn working_subagents(&mut self, emit: &mut Emit<'_>) -> Vec<Subagent> {
        let working = self.subagents.values_mut();
        working
            .filter(|subagent| !is_over(subagent.report.status))
            .map(|subagent| {
                subagent.flush(emit);
                subagent.clone()
            })
            .collect()
    }

    /// The agent says that the subagent of `session` is over.
    pub fn end_subagent(
        &mut self,
        emit: &mut Emit<'_>,
        session: &str,
        status: SubagentStatus,
        result: Option<String>,
    ) {
        let known = self.subagents.values().find(|known| {
            known.report.session.as_deref() == Some(session) && !is_over(known.report.status)
        });
        let Some(report) = known.map(|known| SubagentReport {
            status,
            result,
            ..known.report.clone()
        }) else {
            return;
        };
        self.subagent(emit, report);
    }

    /// Nothing is left to say that a subagent is working once the turn that
    /// started it is over (`subagentsIdleOnTurnCompletion`).
    pub fn settle_subagents(&mut self, emit: &mut Emit<'_>, ending: Ending, but: &HashSet<String>) {
        let status = match ending {
            Ending::Completed => SubagentStatus::Idle,
            Ending::Interrupted => SubagentStatus::Interrupted,
            Ending::Cancelled => SubagentStatus::Cancelled,
            Ending::Failed => SubagentStatus::Failed,
        };
        let working = [SubagentStatus::Pending, SubagentStatus::Running];
        self.restate(emit, status, |task, known| {
            working.contains(&known) && !but.contains(task)
        });
    }

    /// Gives the subagents that `which` picks a state of its own word.
    fn restate(
        &mut self,
        emit: &mut Emit<'_>,
        status: SubagentStatus,
        which: impl Fn(&str, SubagentStatus) -> bool,
    ) {
        let picked = self
            .subagents
            .iter()
            .filter(|(task, subagent)| which(task, subagent.report.status));
        let reports: Vec<SubagentReport> = picked
            .map(|(_, subagent)| SubagentReport {
                status,
                result: None,
                ..subagent.report.clone()
            })
            .collect();
        for report in reports {
            self.subagent(emit, report);
        }
    }
}

/// `makeSubagentChildThread`.
fn child_thread(
    parent: &Thread,
    id: ThreadId,
    node: NodeId,
    title: &str,
    selection: ModelSelection,
    now: Timestamp,
) -> Option<Thread> {
    use talia_contracts::OrchestrationV2Actor as Actor;
    use talia_contracts::OrchestrationV2AppThreadForkedFrom as ForkedFrom;
    use talia_contracts::OrchestrationV2AppThreadForkedFromNode as ForkedFromNode;
    use talia_contracts::OrchestrationV2AppThreadLineage as Lineage;
    use talia_contracts::OrchestrationV2AppThreadLineageRelationshipToParent as Relationship;
    use talia_contracts::OrchestrationV2CreationSource as Source;

    Some(Thread {
        created_by: Actor::Agent,
        creation_source: Source::Provider,
        id,
        title: title.parse().ok()?,
        title_regeneration: Some(None),
        title_renamed: Some(Some(false)),
        linked_pull_request: Some(None),
        pull_requests: Some(Some(Vec::new())),
        issues: Some(Some(Vec::new())),
        history_origin: Some(None),
        provider_instance_id: selection.instance_id.clone(),
        model_selection: selection,
        active_provider_thread_id: None,
        delegated_from: None,
        handoff: None,
        group: None,
        lineage: Lineage {
            parent_thread_id: Some(parent.id.clone()),
            relationship_to_parent: Some(Relationship::Subagent),
            root_thread_id: parent.lineage.root_thread_id.clone(),
            side_chat: None,
            side_chat_context_thread_id: None,
            workflow_step: None,
        },
        forked_from: Some(ForkedFrom::Node(ForkedFromNode {
            r#type: Default::default(),
            node_id: node,
        })),
        created_at: now,
        updated_at: now,
        archived_at: None,
        settled_override: None,
        settled_at: None,
        snoozed_until: Some(None),
        snoozed_at: Some(None),
        pinned_at: Some(None),
        pin_order_key: Some(None),
        auto_settle_disabled_at: Some(None),
        guest_share: Some(None),
        last_visited_at: None,
        deleted_at: None,
        ..parent.clone()
    })
}
