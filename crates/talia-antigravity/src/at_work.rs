//! Who of `agy`'s subagents is still working, by its own records. Upstream:
//! `readAntigravityOutlivingrenAtWork` of `AntigravityChildWork.ts` and
//! what it stands on. `agy` names no end of a child over ACP: a child is done
//! once its message or idle notice is in its parent's inbox, or its record
//! says killed.
//!
//! These answers decide whether work is cancelled. A record that cannot be
//! read is taken as upstream takes it, which in some places means "at work"
//! and in others drops the child. Everything here blocks.

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::path::Path;

use indexmap::{IndexMap, IndexSet};
use serde_json::Value;
use talia_acp::flavor::{ChildrenAtWork, ChildrenQuery, Outliving};

use crate::records::{
    Call, HIGH_PRIORITY, LOW_PRIORITY, MAX_DETACHED_CHILDREN, Message, ParentInbox, Records,
    is_native_id,
};
use crate::subagents::{BATCH_TITLE, Launch, describe, launches};

const MAX_DESCENDANT_DEPTH: usize = 4;

/// The call of `root` that launched whoever got `message` (`detachedLaunchCall`).
pub(crate) fn launch_call<'a>(message: &'a Message, root: &str) -> Option<&'a Call> {
    let call = message.call.as_ref()?;
    let own = message.sender == root
        && message
            .tool_conversation
            .as_deref()
            .is_none_or(|it| it == root);
    (own && (call.name == "invoke_subagent" || call.name == "swarm")).then_some(call)
}

/// A parent's inbox, read once when it is first asked for.
pub(crate) struct Parent<'a> {
    records: &'a Records,
    session: &'a str,
    inbox: OnceCell<Option<ParentInbox>>,
}

impl<'a> Parent<'a> {
    pub fn new(records: &'a Records, session: &'a str) -> Self {
        Self {
            records,
            session,
            inbox: OnceCell::new(),
        }
    }

    pub fn inbox(&self) -> Option<&ParentInbox> {
        let read = || self.records.parent_inbox(self.session).ok();
        self.inbox.get_or_init(read).as_ref()
    }
}

impl Records {
    /// A child that has reported is at work again once its parent, or any agent
    /// above it, writes to it after its report.
    pub(crate) fn instructed_since_report(
        &self,
        reported: &IndexMap<Option<String>, f64>,
        child: &str,
        inbox: &[Message],
        ancestors: &[&str],
    ) -> bool {
        let Some(&last) = reported.get(&Some(child.to_owned())) else {
            return true;
        };
        inbox.iter().any(|message| {
            ancestors.contains(&message.sender.as_str())
                && self.message_time(message, f64::NEG_INFINITY) > last
        })
    }

    /// A child that has reported may only have sent an interim update while
    /// subagents of its own still work (`hasDescendantAtWork`). The last of
    /// `ancestors` is that child.
    pub(crate) fn descendant_at_work(&self, ancestors: &[&str], depth: usize) -> bool {
        if depth >= MAX_DESCENDANT_DEPTH {
            return false;
        }
        let Some(&parent_id) = ancestors.last() else {
            return false;
        };
        let children = self.child_ids(parent_id).unwrap_or_default();
        let parent = Parent::new(self, parent_id);
        for child in &children {
            let record = self.child(parent_id, child);
            if record.is_none_or(|record| record.killed()) {
                continue;
            }
            let Some(parent) = parent.inbox() else {
                return false;
            };
            let Ok(inbox) = self.inbox(child) else {
                continue;
            };
            let working = self.instructed_since_report(&parent.reported, child, &inbox, ancestors)
                || self.descendant_at_work(&[ancestors, &[child]].concat(), depth + 1);
            if working && !self.stopped_by_notice(child, &inbox, parent.stopped_at, None) {
                return true;
            }
        }
        false
    }

    /// A restart can leave a cancelled worker marked working. Board messages
    /// alone cannot disprove that roster entry, so require a stop notice and
    /// check for a later wake (`stoppedSwarmWorker`).
    pub(crate) fn stopped_swarm_worker(
        &self,
        child: &str,
        parent: &Parent<'_>,
        inbox: Option<&[Message]>,
    ) -> bool {
        let Some(last) = self.last_step(child) else {
            return false;
        };
        if last.kind != "PLANNER_RESPONSE" || last.status.as_deref() != Some("CANCELED") {
            return false;
        }
        let Some(stopped_at) = parent.inbox().and_then(|parent| parent.stopped_at) else {
            return false;
        };
        let stopped =
            |inbox: &[Message]| self.stopped_by_notice(child, inbox, Some(stopped_at), Some(last));
        match inbox {
            Some(inbox) => stopped(inbox),
            None => self.inbox(child).is_ok_and(|inbox| stopped(&inbox)),
        }
    }
}

/// Which of the launching calls of `query` still have somebody at work
/// (`readAntigravityChildrenAtWork`). `agy` 1.5 children outlive their launch
/// call and report no end.
#[must_use]
pub fn children_at_work(profile: &Path, query: &ChildrenQuery) -> ChildrenAtWork {
    let found = (is_native_id(&query.session) && !query.tasks.is_empty())
        .then(|| Records::open(profile))
        .flatten()
        .map(|records| records.children_at_work(query));
    found.unwrap_or_default()
}

/// Whether `agy` has a high-priority wake queued in the session's inbox, or has
/// taken it up as the last step of its transcript and not answered it
/// (`readAntigravityPendingReply`). No when the records cannot tell.
#[must_use]
pub fn pending_reply(profile: &Path, session: &str) -> bool {
    let records = is_native_id(session)
        .then(|| Records::open(profile))
        .flatten();
    records.is_some_and(|records| records.pending_reply(session))
}

impl Records {
    fn pending_reply(&self, session: &str) -> bool {
        if self.unread_waking(session) == Some(true) {
            return true;
        }
        let Some(last) = self.last_step(session) else {
            return false;
        };
        let has = |content: &str, priority: &str| content.contains(&format!("priority={priority}"));
        last.kind == "SYSTEM_MESSAGE"
            && last
                .content
                .as_deref()
                .is_none_or(|content| has(content, HIGH_PRIORITY) || !has(content, LOW_PRIORITY))
    }

    fn children_at_work(&self, query: &ChildrenQuery) -> ChildrenAtWork {
        let root = query.session.as_str();
        let detached = if query.parked_only {
            None
        } else {
            self.child_ids(root)
        };
        let swarm = self.roster(root);
        if detached.is_none() && swarm.is_empty() {
            return ChildrenAtWork::default();
        }
        // The calls a worker is known for, and the workers of a call that
        // sleeps.
        let mut tasks_of = IndexMap::<&str, Vec<String>>::new();
        let mut workers = HashMap::<String, Vec<String>>::new();
        for task in &query.tasks {
            let ids: Vec<&str> = match query.sessions.get(task) {
                Some(ids) => ids.iter().map(String::as_str).collect(),
                None => task.strip_prefix("swarm:").into_iter().collect(),
            };
            for &id in &ids {
                if is_native_id(id) {
                    tasks_of.entry(id).or_default().push(task.clone());
                }
            }
            if query.parked_only || query.parked.contains(task) {
                workers.insert(task.clone(), ids.into_iter().map(str::to_owned).collect());
            }
        }
        let launch_tasks = |messages: &[Message]| -> Vec<String> {
            messages
                .iter()
                .filter_map(|message| launch_call(message, root))
                .filter(|call| query.tasks.contains(&call.id))
                .map(|call| call.id.clone())
                .collect()
        };
        // A dead worker's inbox only matters for a task no worker is directly
        // known for.
        let known: HashSet<&str> = tasks_of
            .values()
            .flatten()
            .chain(query.tasks.iter().filter(|task| task.starts_with("swarm:")))
            .map(String::as_str)
            .collect();
        let unknown = query
            .tasks
            .iter()
            .any(|task| !known.contains(task.as_str()));
        let mut lookups = if unknown { MAX_DETACHED_CHILDREN } else { 0 };
        let mut dead = HashSet::<String>::new();
        let mut ended = IndexSet::<String>::new();
        let mut mark_ended = |child: &str| {
            dead.insert(child.to_owned());
            let mut direct = tasks_of.get(child).cloned().unwrap_or_default();
            if !query.parked_only && direct.is_empty() && lookups > 0 {
                lookups -= 1;
                direct.extend(launch_tasks(&self.inbox(child).unwrap_or_default()));
            }
            ended.extend(direct);
        };

        let mut children = IndexSet::<String>::new();
        let mut swarm_count = 0;
        for (id, member) in &swarm {
            // A wake poll uses the bindings learnt before. It reads no other
            // inbox.
            if query.parked_only && !tasks_of.contains_key(id.as_str()) {
                continue;
            }
            if member.killed || member.stopped {
                mark_ended(id);
                continue;
            }
            if swarm_count >= MAX_DETACHED_CHILDREN {
                break;
            }
            swarm_count += 1;
            children.insert(id.clone());
        }
        children.extend(detached.into_iter().flatten());

        let parent = Parent::new(self, root);
        let mut at_work = IndexSet::<String>::new();
        let mut parked = IndexSet::<String>::new();
        for child in &children {
            let member = swarm.get(child);
            if member.is_some_and(|it| it.killed || it.stopped || (!it.parked && !it.working)) {
                continue;
            }
            // `manage_subagents` kill only marks the record; a killed child
            // never reports.
            let killed = self
                .child(root, child)
                .is_some_and(|record| record.killed());
            if killed
                || (member.is_some_and(|it| it.working)
                    && self.stopped_swarm_worker(child, &parent, None))
            {
                mark_ended(child);
                continue;
            }
            let direct = tasks_of.get(child.as_str()).cloned().unwrap_or_default();
            // A sleeping worker the roster does not list proves nothing.
            if member.is_none() && direct.iter().any(|task| query.parked.contains(task)) {
                continue;
            }
            let mut inbox = None;
            // Swarm workers report to the coordinator while still at work: for
            // them the roster decides, not the parent's inbox.
            if member.is_none() {
                let Some(parent) = parent.inbox() else {
                    continue;
                };
                if parent.reported.contains_key(&Some(child.clone())) {
                    let Ok(read) = self.inbox(child) else {
                        continue;
                    };
                    let works =
                        self.instructed_since_report(&parent.reported, child, &read, &[root])
                            || self.descendant_at_work(&[root, child], 0);
                    if !works {
                        continue;
                    }
                    inbox = Some(read);
                }
                if parent.stopped_at.is_some() {
                    inbox = inbox.or_else(|| self.inbox(child).ok());
                    if inbox.as_deref().is_some_and(|inbox| {
                        self.stopped_by_notice(child, inbox, parent.stopped_at, None)
                    }) {
                        continue;
                    }
                }
            }
            let sleeps = member.is_some_and(|it| it.parked);
            let matched = if sleeps { &mut parked } else { &mut at_work };
            let mut remember = |task: &String| {
                let ids = workers.entry(task.clone()).or_default();
                if !ids.contains(child) {
                    ids.push(child.clone());
                }
            };
            for task in &direct {
                if member.is_some() {
                    remember(task);
                }
                matched.insert(task.clone());
            }
            if member.is_some() && !direct.is_empty() {
                continue;
            }
            let Some(inbox) = inbox.or_else(|| self.inbox(child).ok()) else {
                continue;
            };
            for call in inbox
                .iter()
                .filter_map(|message| launch_call(message, root))
            {
                if !query.tasks.contains(&call.id)
                    || (member.is_none()
                        && (call.name == "swarm" || query.parked.contains(&call.id)))
                {
                    continue;
                }
                if member.is_some() {
                    remember(&call.id);
                }
                matched.insert(call.id.clone());
            }
        }
        // One launch can add several workers; the task is at work while any of
        // them is.
        parked.retain(|task| !at_work.contains(task));
        ended.retain(|task| {
            let all_dead = workers
                .get(task)
                .is_none_or(|ids| ids.iter().all(|id| dead.contains(id)));
            !at_work.contains(task) && !parked.contains(task) && all_dead
        });
        ChildrenAtWork {
            at_work: at_work.into_iter().collect(),
            parked: parked.into_iter().collect(),
            ended: ended.into_iter().collect(),
            workers,
        }
    }
}

/// The `invoke_subagent` children and swarm workers of the session that still
/// live (`readAntigravityOutlivingrenAtWork`). They outlive the process and
/// the run that launched them; `agy` resumes them after a restart and wakes
/// them on `send_message` or a board post.
#[must_use]
pub fn detached_children(profile: &Path, root: &str) -> Vec<Outliving> {
    let found = is_native_id(root)
        .then(|| Records::open(profile))
        .flatten()
        .map(|records| records.detached_children(root));
    found.unwrap_or_default()
}

impl Records {
    fn detached_children(&self, root: &str) -> Vec<Outliving> {
        let Some(ids) = self.child_ids(root).filter(|ids| !ids.is_empty()) else {
            return Vec::new();
        };
        let roster = self.roster(root);
        let parent = Parent::new(self, root);
        let mut children = IndexMap::<String, Outliving>::new();
        for id in &ids {
            let Some(record) = self.child(root, id).filter(|record| !record.killed()) else {
                continue;
            };
            let member = roster.get(id);
            if let Some(member) = member
                && (member.killed || member.stopped || (!member.parked && !member.working))
            {
                continue;
            }
            let Ok(inbox) = self.inbox(id) else {
                continue;
            };
            // Board posts are not completion notices. The roster decides for
            // swarm workers.
            match member {
                None => {
                    let Some(parent) = parent.inbox() else {
                        continue;
                    };
                    if !self.instructed_since_report(&parent.reported, id, &inbox, &[root])
                        && !self.descendant_at_work(&[root, id], 0)
                    {
                        continue;
                    }
                    if self.stopped_by_notice(id, &inbox, parent.stopped_at, None) {
                        continue;
                    }
                }
                Some(member) => {
                    if member.working && self.stopped_swarm_worker(id, &parent, Some(&inbox)) {
                        continue;
                    }
                }
            }
            let name = if member.is_none() {
                "invoke_subagent"
            } else {
                "swarm"
            };
            let found = inbox.iter().find_map(|message| {
                let call = launch_call(message, root).filter(|call| call.name == name)?;
                Some((message, call))
            });
            let Some((message, call)) = found else {
                continue;
            };
            let parked = member.is_some_and(|member| member.parked);
            // One `swarm add` can launch several workers that share a task; it
            // is parked only if all are.
            if let Some(sibling) = children.get_mut(&call.id) {
                sibling.parked &= parked;
                continue;
            }
            let arguments = call.arguments.as_deref();
            let arguments: Option<Value> = arguments.and_then(|json| talia_json::parse(json).ok());
            let asked = arguments.as_ref().and_then(launches).unwrap_or_else(|| {
                vec![Launch {
                    role: record
                        .role
                        .clone()
                        .unwrap_or_else(|| BATCH_TITLE.to_owned()),
                    prompt: message.content.clone().unwrap_or_default(),
                }]
            });
            let (title, prompt) = describe(&asked);
            let child = Outliving {
                task: call.id.clone(),
                session: id.clone(),
                title,
                prompt,
                parked,
            };
            children.insert(call.id.clone(), child);
        }
        children.into_values().collect()
    }
}
