//! Shows what a running command prints, while it runs.

use std::sync::{Arc, Mutex, PoisonError, Weak};

use talia_claude_events::ProcessId;
use talia_contracts::OrchestrationV2ExecutionNodeStatus;
use talia_model::*;
use talia_provider::{AdapterError, AdapterEvent};
use tokio::sync::mpsc::WeakUnboundedSender;

use super::{Shared, State};
use crate::tail::{POLL, Tail};

pub(super) struct Running {
    /// Held while the file is read and the output is sent on, so that the last
    /// look comes after every other.
    tail: Mutex<Tail>,
    thread: ThreadId,
    item: TurnItemId,
    out: WeakUnboundedSender<Result<AdapterEvent, AdapterError>>,
}

impl Running {
    /// `false` when nothing more will come.
    fn look(&self) -> bool {
        let mut tail = self.tail.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(chunk) = tail.poll() {
            self.send(chunk);
        }
        !tail.is_over()
    }

    fn end(&self) {
        let mut tail = self.tail.lock().unwrap_or_else(PoisonError::into_inner);
        for chunk in tail.finish() {
            self.send(chunk);
        }
    }

    fn send(&self, chunk: String) {
        if let Some(out) = self.out.upgrade() {
            let event = AdapterEvent::CommandOutput {
                thread: self.thread.clone(),
                item: self.item.clone(),
                chunk,
                replace: false,
            };
            let _ = out.send(Ok(event));
        }
    }
}

impl State {
    /// The command of this node is over: the last of its output goes out before
    /// its result. It is a short read, so it is done here.
    pub(super) fn end_tail(&mut self, node: &Node) {
        if node.status != OrchestrationV2ExecutionNodeStatus::Running
            && let Some(running) = self.tails.remove(&node.id)
        {
            running.end();
        }
    }
}

impl Shared {
    pub(super) fn tail(
        self: &Arc<Self>,
        process: ProcessId,
        node: NodeId,
        (thread, item): (ThreadId, TurnItemId),
        (session, task): (&str, &str),
    ) {
        let running = {
            let mut state = self.lock();
            let State {
                live, out, tails, ..
            } = &mut *state;
            let live = live.as_ref().filter(|live| live.process == process);
            let (Some(live), Some(out)) = (live, out) else {
                return;
            };
            if tails.contains_key(&node) {
                return;
            }
            let running = Arc::new(Running {
                tail: Mutex::new(Tail::new(live.output_root.clone(), session, task)),
                thread,
                item,
                out: out.downgrade(),
            });
            tails.insert(node, Arc::clone(&running));
            Arc::downgrade(&running)
        };
        let clock = Arc::clone(&self.adapter.host.env.clock);
        let ended = self.ended.clone();
        tokio::spawn(async move {
            while look(&running).await {
                tokio::select! {
                    () = clock.sleep(POLL) => {}
                    () = ended.cancelled() => return,
                }
            }
        });
    }
}

/// `false` when the command is over, or its output was never found.
async fn look(running: &Weak<Running>) -> bool {
    let Some(running) = running.upgrade() else {
        return false;
    };
    let look = tokio::task::spawn_blocking(move || running.look());
    look.await.unwrap_or(false)
}
