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
use std::path::Path;

use indexmap::IndexMap;
use serde_json::Value;
use talia_acp::flavor::Outliving;

use crate::records::{Call, Message, ParentInbox, Records, is_native_id};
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
