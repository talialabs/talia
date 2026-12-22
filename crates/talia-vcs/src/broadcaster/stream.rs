//! The two subscriptions.

use std::sync::Arc;

use serde_json::Value;
use talia_app::{RpcError, RpcSink};
use talia_contracts::lit;
use talia_contracts_rpc::{
    VcsBranchStatus, VcsStatusLocalResult, VcsStatusRemoteResult, VcsStatusStreamEvent,
    VcsStatusStreamEventLocalUpdated, VcsStatusStreamEventRemoteUpdated,
    VcsStatusStreamEventSnapshot, VcsStatusSubscriptionInput,
};

use super::state::{Branch, Change, Folder, LocalStatus, Mail, Mailbox, Remote, StatusChange};
use super::{Broadcaster, Inner, StatusParts, real_folder};
use crate::error::Result;

/// A subscriber's place in the list of those that are told.
struct Listening<C: Change> {
    inner: Arc<Inner>,
    cwd: String,
    id: u64,
    mailbox: Arc<Mailbox<C>>,
    list: fn(&mut Folder) -> &mut Vec<(u64, Arc<Mailbox<C>>)>,
}

impl<C: Change> Drop for Listening<C> {
    fn drop(&mut self) {
        let mut state = self.inner.state();
        if let Some(folder) = state.folders.get_mut(&self.cwd) {
            (self.list)(folder).retain(|(id, _)| *id != self.id);
        }
        state.trim();
    }
}

impl Inner {
    /// Adds a subscriber and returns what it starts from, in one step: what was
    /// published before is in there, what comes later is in the mailbox.
    fn listen<C: Change>(
        self: &Arc<Self>,
        cwd: &str,
        list: fn(&mut Folder) -> &mut Vec<(u64, Arc<Mailbox<C>>)>,
        first: impl FnOnce(&Folder) -> C::Latest,
    ) -> (Listening<C>, C::Latest)
    where
        C::Latest: Clone,
    {
        let mut state = self.state();
        let id = state.next();
        let folder = state.folder(cwd);
        let first = first(folder);
        let mailbox = Arc::new(Mailbox::new(first.clone()));
        list(folder).push((id, Arc::clone(&mailbox)));
        let listening = Listening {
            inner: Arc::clone(self),
            cwd: cwd.to_owned(),
            id,
            mailbox,
            list,
        };
        (listening, first)
    }
}

fn wire(event: impl serde::Serialize) -> Result<Value, RpcError> {
    serde_json::to_value(event).map_err(|error| RpcError::Die(error.to_string()))
}

/// How one client wants its status.
struct Form {
    omit_files: bool,
}

impl Form {
    fn local(&self, local: &LocalStatus) -> VcsStatusLocalResult {
        if self.omit_files {
            local.compact().clone()
        } else {
            local.value.clone()
        }
    }

    fn snapshot(&self, parts: &StatusParts) -> VcsStatusStreamEvent {
        VcsStatusStreamEvent::Snapshot(Box::new(VcsStatusStreamEventSnapshot {
            tag: lit::Snapshot,
            local: self.local(&parts.local),
            remote: remote_value(&parts.remote),
        }))
    }

    fn change(&self, change: &StatusChange) -> VcsStatusStreamEvent {
        match change {
            StatusChange::Local(local) => VcsStatusStreamEvent::LocalUpdated(Box::new(
                VcsStatusStreamEventLocalUpdated {
                    tag: lit::LocalUpdated,
                    local: self.local(local),
                },
            )),
            StatusChange::Remote(remote) => VcsStatusStreamEvent::RemoteUpdated(Box::new(
                VcsStatusStreamEventRemoteUpdated {
                    tag: lit::RemoteUpdated,
                    remote: remote_value(remote),
                },
            )),
        }
    }

    fn events(&self, mail: Mail<StatusChange>) -> Vec<VcsStatusStreamEvent> {
        let changes = match mail {
            Mail::Changes(changes) => changes,
            // Cleared first, so that at no time one branch's local status
            // stands beside another's remote.
            Mail::CaughtUp(StatusParts { local, remote }) => {
                let mut changes = vec![StatusChange::Remote(None), StatusChange::Local(local)];
                if remote.is_some() {
                    changes.push(StatusChange::Remote(remote));
                }
                changes
            }
        };
        changes.iter().map(|change| self.change(change)).collect()
    }
}

fn remote_value(remote: &Remote) -> Option<VcsStatusRemoteResult> {
    remote.as_deref().cloned()
}

fn branch_event(branch: &Branch) -> Result<Value, RpcError> {
    wire(VcsBranchStatus {
        ref_name: branch.ref_name.clone(),
        is_repo: Some(Some(branch.is_repo)),
    })
}

impl Broadcaster {
    /// `subscribeVcsStatus`: a snapshot, then what changes. Runs until the
    /// client leaves; dropping it lets go of the folder.
    pub async fn stream_status(
        &self,
        input: &VcsStatusSubscriptionInput,
        sink: &mut dyn RpcSink,
    ) -> Result<(), RpcError> {
        let inner = &self.0;
        let cwd = &real_folder(&input.cwd).await;
        let include_remote = input.include_remote.flatten() != Some(false);
        let form = Form {
            omit_files: input.omit_working_tree_files.flatten() == Some(true),
        };
        let first_subscriber = inner.state().folder(cwd).detailed == 0;
        let _detailed = inner.hold(cwd, |f| f.detailed += 1, |f| f.detailed -= 1);
        let _totals = include_remote.then(|| inner.hold_totals(cwd));
        // Before the read, so that a checkout in between is still sent.
        let _watch = inner.hold_watch(cwd).await;
        let loaded = {
            let _lock = inner.local_locks.lock(cwd).await;
            // While nobody followed the folder, edits went unseen.
            inner.local_status_locked(cwd, first_subscriber).await?
        };
        let (listening, first) = inner.listen::<StatusChange>(
            cwd,
            |folder| &mut folder.status_mail,
            |folder| {
                folder.parts().unwrap_or(StatusParts {
                    local: loaded,
                    remote: None,
                })
            },
        );
        let _poller = include_remote.then(|| {
            let unread = inner.cached_remote(cwd).is_none();
            inner.hold_poller(cwd, &input.cwd, unread)
        });
        let mut events = vec![wire(form.snapshot(&first))?];
        loop {
            if sink.send(events).await.is_err() {
                return Ok(());
            }
            let mail = listening.mailbox.next().await;
            events = form
                .events(mail)
                .into_iter()
                .map(wire)
                .collect::<Result<_, _>>()?;
        }
    }

    /// `subscribeVcsBranch`: the branch, then each other one.
    pub async fn stream_branch(
        &self,
        cwd: &str,
        sink: &mut dyn RpcSink,
    ) -> Result<(), RpcError> {
        let inner = &self.0;
        let cwd = &real_folder(cwd).await;
        let _watch = inner.hold_watch(cwd).await;
        let read = inner.refresh_branch(cwd).await?;
        let (listening, first) = inner.listen::<Branch>(
            cwd,
            |folder| &mut folder.branch_mail,
            |folder| folder.branch().unwrap_or(read),
        );
        let mut last = first;
        let mut events = vec![branch_event(&last)?];
        loop {
            if !events.is_empty() && sink.send(events).await.is_err() {
                return Ok(());
            }
            let branches = match listening.mailbox.next().await {
                Mail::Changes(branches) => branches,
                Mail::CaughtUp(now) => vec![now],
            };
            events = Vec::new();
            for branch in branches {
                if branch != last {
                    events.push(branch_event(&branch)?);
                    last = branch;
                }
            }
        }
    }
}
