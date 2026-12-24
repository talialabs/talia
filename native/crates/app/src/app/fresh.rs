//! `/clear`: the thread's next message starts a fresh session (the web app's `freshSessionArms.ts`
//! and `ComposerFreshSession.tsx`). The messages stay in sight; the agent is not given them.

use talia_native_client::thread::{Kind as ItemKind, ThreadView};

use super::Main;

impl Main {
    /// Whether the open thread can start over: it has something to leave behind, and the server
    /// can.
    #[must_use]
    pub fn fresh_offered(&self) -> bool {
        let able = &self.server_config().value()["environment"]["capabilities"]["freshContext"];
        let said = |thread: &ThreadView| {
            let mut items = thread.items.iter();
            items.any(|item| matches!(item.kind, ItemKind::User { .. }))
        };
        *able == true && self.new_draft().is_none() && self.thread().is_some_and(said)
    }

    /// The open thread's next message starts a fresh session.
    #[must_use]
    pub fn fresh_armed(&self) -> bool {
        let armed = |thread| self.fresh.contains(thread);
        self.thread_id().is_some_and(armed) && self.fresh_offered()
    }

    pub fn arm_fresh(&mut self) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            // A message that waits for its files is another send from now on.
            self.cancel_held(&thread);
            self.fresh.insert(thread);
        }
    }

    /// "Keep the current session".
    pub fn disarm_fresh(&mut self) {
        if let Some(thread) = self.thread_id().map(str::to_owned) {
            self.fresh.remove(&thread);
        }
    }
}
