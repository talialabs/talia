//! Runs an agent asks for by itself: upstream's
//! `provider-core/src/server/ProviderContinuationRequests.ts`, without the
//! delegated tasks, which have a queue of their own.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use talia_contracts::OrchestrationV2Notification;
use talia_model::{MessageId, ProviderDriverKind, ProviderThreadId, ThreadId};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// How the agent hears of what it is woken for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContinuationDelivery {
    /// It holds the news itself; the message is not sent to it.
    Buffered,
    /// The same, and it knows what it holds by the id of the message.
    BufferedAs(MessageId),
    /// The text of the message says it.
    MessageText,
}

/// The agent goes on without a prompt, and its adapter holds what it says until
/// a turn takes it. The turn is of a run whose message was created by the agent
/// and comes from the provider.
#[derive(Clone)]
pub struct ContinuationRequest {
    pub delivery: ContinuationDelivery,
    pub thread_id: ThreadId,
    pub provider_thread_id: ProviderThreadId,
    pub driver: ProviderDriverKind,
    /// The text of the message, if the agent gave one.
    pub detail: Option<String>,
    pub notification: Option<Box<OrchestrationV2Notification>>,
    /// Whether the request still stands (`dispatchIfCurrent`): not once the
    /// work it is about was stopped or lost. No run is made for one that does
    /// not.
    pub current: Arc<dyn Fn() -> bool + Send + Sync>,
    /// Nobody will take what is held (`clearIfCurrent`,
    /// `onRunEndedWithoutStarting`). Does nothing for a request that is over.
    pub retire: Arc<dyn Fn() + Send + Sync>,
}

impl fmt::Debug for ContinuationRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContinuationRequest")
            .field("thread_id", &self.thread_id)
            .field("provider_thread_id", &self.provider_thread_id)
            .field("driver", &self.driver)
            .field("notification", &self.notification)
            .finish_non_exhaustive()
    }
}

/// Where adapters leave their requests for the service that dispatches them.
pub struct Continuations {
    send: UnboundedSender<ContinuationRequest>,
    receive: Mutex<Option<UnboundedReceiver<ContinuationRequest>>>,
}

impl Default for Continuations {
    fn default() -> Self {
        let (send, receive) = unbounded_channel();
        Self {
            send,
            receive: Mutex::new(Some(receive)),
        }
    }
}

impl Continuations {
    pub fn offer(&self, request: ContinuationRequest) {
        // Only a server that stops no longer listens.
        let _ = self.send.send(request);
    }

    /// The requests, for the one who dispatches them. `None` when somebody has
    /// them already.
    pub fn requests(&self) -> Option<UnboundedReceiver<ContinuationRequest>> {
        self.receive
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
    }
}
