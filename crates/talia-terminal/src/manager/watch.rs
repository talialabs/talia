//! What one terminal does, for a reader inside the server (`subscribe` in
//! upstream's `Manager.ts`).

use std::sync::Arc;

use futures_util::Stream;
use futures_util::stream::unfold;
use talia_contracts_rpc::TerminalAttachStreamEvent as Event;
use talia_kernel::ShellEvent;
use tokio::sync::mpsc;

use super::{Delivery, Inner, Listener, Terminals};

fn told(event: &Event) -> Option<ShellEvent> {
    Some(match event {
        Event::Snapshot(_) | Event::Restarted(_) => ShellEvent::Started,
        Event::Output(e) => ShellEvent::Output(e.data.clone()),
        Event::Activity(e) => ShellEvent::Activity {
            running: e.has_running_subprocess,
        },
        Event::Exited(e) => ShellEvent::Exited {
            code: e.exit_code,
            signal: e.exit_signal,
        },
        Event::Closed(_) => ShellEvent::Closed,
        Event::Error(e) => ShellEvent::Failed(e.message.clone()),
        Event::Cleared(_) => return None,
    })
}

/// Unsubscribes when dropped.
struct Subscription {
    inner: Arc<Inner>,
    id: u64,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.inner.state().listeners.remove(&self.id);
    }
}

impl Terminals {
    /// Everything the terminal does from now on, whether or not it exists yet.
    pub fn watch(
        &self,
        thread_id: &str,
        terminal_id: &str,
    ) -> impl Stream<Item = ShellEvent> + Send + 'static {
        let (send, receive) = mpsc::unbounded_channel();
        let mut state = self.0.state();
        let id = state.next_id();
        let listener = Listener {
            key: (thread_id.to_owned(), terminal_id.to_owned()),
            viewer: None,
            queue: None,
            listen: Box::new(
                move |event| match told(event).map(|event| send.send(event)) {
                    Some(Err(_)) => Delivery::Overflowed,
                    _ => Delivery::Keep,
                },
            ),
        };
        state.listeners.insert(id, listener);
        let subscription = Subscription {
            inner: Arc::clone(&self.0),
            id,
        };
        unfold(
            (receive, subscription),
            |(mut receive, subscription)| async move {
                let event = receive.recv().await?;
                Some((event, (receive, subscription)))
            },
        )
    }
}
