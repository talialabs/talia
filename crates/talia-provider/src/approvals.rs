//! What talia's own MCP tools are asking the person behind a thread to approve
//! (the approval requests of `McpProviderSessions.ts`).
//!
//! A tool leaves its question here before it asks its client. The adapter the
//! question reaches knows it for talia's own by that record, shows it to the
//! person and leaves the answer here. For an instance whose adapter does so,
//! that answer is what the tool goes by, not what the client replies.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

use talia_contracts::ProviderApprovalPushHooks;
use talia_model::{ProviderInstanceId, ThreadId};

/// Requests a thread may have waiting; the oldest give way.
const MAX_KEPT: usize = 8;

/// One question of a tool.
#[derive(Clone, Debug)]
pub struct ApprovalRequest {
    /// The whole question, as the provider's client hands it on.
    pub message: String,
    pub push_hooks: Option<ProviderApprovalPushHooks>,
    /// What an answer is given for; an answer to another state does not count.
    pub state: String,
}

/// A request with the person's answer, once an adapter has shown it.
#[derive(Clone, Debug)]
pub struct KeptApproval {
    pub id: String,
    pub request: ApprovalRequest,
    pub approved: Option<bool>,
}

#[derive(Debug, Default)]
struct State {
    kept: HashMap<ThreadId, Vec<KeptApproval>>,
    shown: HashSet<ProviderInstanceId>,
}

/// The requests of every thread, and whose adapters show them.
#[derive(Debug, Default)]
pub struct ApprovalRequests(Mutex<State>);

impl ApprovalRequests {
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Keeps `request` under `id`, which only this call may forget: two calls
    /// may ask the same thing at once.
    pub fn record(&self, thread: &ThreadId, id: String, request: ApprovalRequest) {
        let mut state = self.state();
        let kept = state.kept.entry(thread.clone()).or_default();
        kept.push(KeptApproval {
            id,
            request,
            approved: None,
        });
        let over = kept.len().saturating_sub(MAX_KEPT);
        kept.drain(..over);
    }

    /// The request of the thread asking `message`, for an adapter.
    pub fn find(&self, thread: &ThreadId, message: &str) -> Option<ApprovalRequest> {
        let state = self.state();
        let mut kept = state.kept.get(thread)?.iter();
        let found = kept.find(|kept| kept.request.message == message)?;
        Some(found.request.clone())
    }

    /// The person's answer in the app to the request an adapter found and
    /// showed. The adapter is handed no id, so it counts for every request of
    /// the thread that asks the same about the same: the message shows only
    /// the start of what is approved, which two sets of hooks can share. A
    /// request's first answer stands.
    pub fn answer(&self, thread: &ThreadId, shown: &ApprovalRequest, approved: bool) {
        let mut state = self.state();
        for kept in state.kept.get_mut(thread).into_iter().flatten() {
            let asks = &kept.request;
            if asks.message == shown.message && asks.state == shown.state && kept.approved.is_none()
            {
                kept.approved = Some(approved);
            }
        }
    }

    /// Ends the request and gives it as it was.
    pub fn take(&self, thread: &ThreadId, id: &str) -> Option<KeptApproval> {
        let mut state = self.state();
        let kept = state.kept.get_mut(thread)?;
        let at = kept.iter().position(|kept| kept.id == id)?;
        let taken = kept.remove(at);
        if kept.is_empty() {
            state.kept.remove(thread);
        }
        Some(taken)
    }

    /// The thread's session ended or was replaced.
    pub(crate) fn forget_thread(&self, thread: &ThreadId) {
        self.state().kept.remove(thread);
    }

    /// An adapter that shows these requests to the person, and passes each
    /// answer on, says so for its instance.
    pub fn shown_by(&self, instance: &ProviderInstanceId) {
        self.state().shown.insert(instance.clone());
    }

    pub fn is_shown_by(&self, instance: &ProviderInstanceId) -> bool {
        self.state().shown.contains(instance)
    }
}

#[cfg(test)]
mod tests {
    use talia_model::ThreadId;

    use super::{ApprovalRequest, ApprovalRequests};

    fn asking(state: &str) -> ApprovalRequest {
        ApprovalRequest {
            message: "Push main and run the hooks (contents 01234567)?".to_owned(),
            push_hooks: None,
            state: state.to_owned(),
        }
    }

    #[test]
    fn a_yes_counts_for_what_was_shown_and_not_for_another_that_reads_the_same() {
        let requests = ApprovalRequests::default();
        let thread = ThreadId::try_from("thread").expect("an id");
        requests.record(&thread, "one".to_owned(), asking("01234567a 1"));
        requests.record(&thread, "two".to_owned(), asking("01234567b 1"));
        let shown = requests.find(&thread, &asking("").message);
        requests.answer(&thread, &shown.expect("a request"), true);
        let approved = |id| requests.take(&thread, id).and_then(|kept| kept.approved);
        assert_eq!(approved("one"), Some(true));
        assert_eq!(approved("two"), None);
    }
}
