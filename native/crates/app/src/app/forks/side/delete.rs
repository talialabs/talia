//! Deleting a side chat: asked for in its pane, and an unused one when its tab is closed
//! (`SideThreadPane`, `ThreadSurfaceTab`). The only places a side chat is deleted.

use serde_json::json;
use talia_native_client::{Call, NOT_REACHED};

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

    /// Its delete is under way.
    #[must_use]
    pub fn side_deleting(&self, thread: &str) -> bool {
        self.forks.side.going.contains(thread)
    }

    /// The user's "Delete", which goes by what the pane asked about.
    pub fn delete_side(&mut self) {
        let Some(thread) = self.forks.side.deleting.take() else {
            return;
        };
        // Its thread may be in no list, archived say: the side chat is deleted all the same.
        let row = self.view.shell.thread(&thread);
        if !row.is_some_and(|row| row.kin.side_chat)
            || !self.forks.side.going.insert(thread.clone())
        {
            return;
        }
        // The pane that asked is in the open thread's panel.
        let panel = self.thread_id().map(str::to_owned);
        let payload = json!({"type": "thread.delete", "threadId": thread});
        self.call(Call::command(payload), move |main, answer| {
            main.forks.side.going.remove(&thread);
            match answer {
                Ok(_) => {
                    // While it is known what its find has asked for.
                    main.navigate_side_left(&thread);
                    main.forks.side.chats.remove(&thread);
                    if let Some(panel) = panel {
                        main.drop_surface(&panel, &Surface::Side(thread).id());
                    }
                }
                Err(refusal) => {
                    let said = if refusal.tag == NOT_REACHED && !refusal.never_sent() {
                        "It is not known whether the side chat was deleted."
                    } else {
                        "Could not delete the side chat."
                    };
                    main.say_here(format!("{said} {}", refusal.text));
                }
            }
        });
        self.refold_side();
    }

    /// A side chat that was never written to goes with its tab, unless something is typed in it or
    /// was sent from it. The server decides whether it was written to.
    pub(crate) fn delete_unused_side(&mut self, panel: &str, thread: &str) {
        let wrote = self.side_chat(thread).is_some_and(|chat| chat.wrote);
        if self.side_parent(thread).as_deref() != Some(panel)
            || self.side_written(thread)
            || self.side_deleting(thread)
            || wrote
            || !self.side_untyped(thread)
            // Not asked for by a session that may not operate, as in the web app.
            || self.session_denies_operate()
        {
            return;
        }
        let payload = json!({"type": "thread.delete", "threadId": thread, "onlyIfUnused": true});
        self.call(Call::command(payload), |_, _| {});
    }
}
