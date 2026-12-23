//! Deleting a side chat: asked for in its pane, and an unused one when its tab is closed
//! (`SideThreadPane`, `ThreadSurfaceTab`). The only places a side chat is deleted.

use serde_json::json;
use talia_native_client::Call;

use crate::app::Main;
use crate::app::right::Surface;

impl Main {
    /// The side chat whose pane asks whether to delete it.
    #[must_use]
    pub fn side_delete_asked(&self) -> Option<&str> {
        self.forks.side.deleting.as_deref()
    }

    pub fn ask_delete_side(&mut self, thread: &str) {
        self.forks.side.deleting = Some(thread.to_owned());
        self.refold_side();
    }

    pub fn keep_side(&mut self) {
        self.forks.side.deleting = None;
    }

    /// The user's "Delete", which goes by what the pane asked about.
    pub fn delete_side(&mut self) {
        let Some(thread) = self.forks.side.deleting.take() else {
            return;
        };
        let Some(panel) = self.side_parent(&thread) else {
            return;
        };
        let payload = json!({"type": "thread.delete", "threadId": thread});
        self.call(Call::command(payload), move |main, answer| match answer {
            Ok(_) => {
                main.forks.side.chats.remove(&thread);
                main.drop_surface(&panel, &Surface::Side(thread).id());
            }
            Err(refusal) => {
                main.notice = Some(format!("Could not delete the side chat. {}", refusal.text));
            }
        });
    }

    /// A side chat that was never written to goes with its tab. The server decides whether it was.
    pub(crate) fn delete_unused_side(&mut self, panel: &str, thread: &str) {
        if self.side_parent(thread).as_deref() != Some(panel) || self.side_written(thread) {
            return;
        }
        let payload = json!({"type": "thread.delete", "threadId": thread, "onlyIfUnused": true});
        self.call(Call::command(payload), |_, _| {});
    }
}
