//! Who looks at which thread (`ThreadViewers.ts`): a client is counted while
//! it follows a thread. A linked environment that reads one is not.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use talia_app::{RpcError, RpcRequest, RpcSink, Streaming};
use talia_kernel::ThreadViewers;
use talia_model::ThreadId;

use crate::subscribe::ThreadStream;

#[derive(Default)]
pub(crate) struct Viewers(Mutex<HashMap<String, usize>>);

impl Viewers {
    fn count(&self, thread: &str, by: isize) {
        let mut viewers = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let count = viewers.entry(thread.to_owned()).or_default();
        *count = count.saturating_add_signed(by);
        if *count == 0 {
            viewers.remove(thread);
        }
    }
}

impl ThreadViewers for Viewers {
    fn is_viewed(&self, thread_id: &ThreadId) -> bool {
        let viewers = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        viewers.contains_key(thread_id.as_str())
    }
}

/// Counts one viewer until it is dropped.
struct Viewing {
    viewers: Arc<Viewers>,
    thread: String,
}

impl Viewing {
    fn new(viewers: Arc<Viewers>, thread: &str) -> Self {
        viewers.count(thread, 1);
        let thread = thread.to_owned();
        Self { viewers, thread }
    }
}

impl Drop for Viewing {
    fn drop(&mut self) {
        self.viewers.count(&self.thread, -1);
    }
}

/// `orchestration.subscribeThread` as a client of this server calls it.
pub(crate) struct Viewed {
    pub stream: ThreadStream,
    pub viewers: Arc<Viewers>,
}

#[async_trait]
impl Streaming for Viewed {
    async fn run(&self, request: RpcRequest, out: &mut dyn RpcSink) -> Result<(), RpcError> {
        let thread = request.payload["threadId"].as_str();
        let _viewing = thread.map(|thread| Viewing::new(Arc::clone(&self.viewers), thread));
        self.stream.run(request, out).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_is_viewed_until_its_last_viewer_leaves() {
        let viewers = Arc::new(Viewers::default());
        let thread: ThreadId = serde_json::from_str("\"thread:1\"").expect("an id");
        let first = Viewing::new(Arc::clone(&viewers), thread.as_str());
        let second = Viewing::new(Arc::clone(&viewers), thread.as_str());
        assert!(viewers.is_viewed(&thread));
        drop(first);
        assert!(viewers.is_viewed(&thread));
        drop(second);
        assert!(!viewers.is_viewed(&thread));
    }
}
