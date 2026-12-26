//! Open threads that a new list of the server leaves out without a word of what became of them, such
//! as those of a machine that came back with older data.
//!
//! The web app asks the thread itself (`resolveThreadRouteRenderState`): it closes one that its own
//! stream says was deleted or archived, and any other stays readable, with its field and what is
//! typed there. One that is not on the screen has let its conversation go; its row is kept while
//! something is written or attached there, so that one can go back to it.

use std::collections::HashSet;
use std::sync::Arc;

use talia_native_client::shell::{ShellView, ThreadRow};

use crate::app::Main;

impl Main {
    /// Keeps the rows of such threads, before anything asks which are there. Returns those of
    /// which it is known by now that they were put away.
    pub(in crate::app) fn follow_unlisted(&mut self, before: &ShellView) -> Vec<Arc<ThreadRow>> {
        let shell = &self.view.shell;
        if !shell.loaded || shell.copied {
            return Vec::new();
        }
        // Between two whole lists the server says of each thread that it leaves. What stood in a
        // copy is read anew, and is no thread that was here.
        let whole = before.loaded
            && !before.copied
            && (before.lists != shell.lists || before.sequence > shell.sequence);
        let shown = self.of_panes(|main| {
            let thread = main.own_thread()?;
            (thread.loaded || thread.put_away).then(|| (thread.id.clone(), thread.put_away))
        });
        let (away, here): (Vec<_>, Vec<_>) = { shown.into_iter().flatten() }.partition(|one| one.1);
        let away: HashSet<String> = away.into_iter().map(|(id, _)| id).collect();
        let mut here: Vec<String> = here.into_iter().map(|(id, _)| id).collect();
        if whole {
            let left = before.threads.iter().map(|row| &row.id);
            let left = left.filter(|id| self.view.shell.thread(id).is_none());
            let written = left.filter(|id| !away.contains(*id) && self.holds_words(id));
            here.extend(written.cloned());
        }

        let mut kept = std::mem::take(&mut self.threads.unlisted);
        if whole {
            for id in here {
                let left = !kept.iter().any(|row| row.id == id)
                    && !self.is_deleting(&id)
                    && !self.is_archiving(&id);
                kept.extend(before.thread(&id).filter(|_| left).cloned());
            }
        }
        kept.retain(|row| {
            let id = &row.id;
            self.view.shell.thread(id).is_none() && (self.has_a_tab(id) || self.holds_words(id))
        });
        let gone = kept.extract_if(.., |row| away.contains(&row.id)).collect();
        self.threads.unlisted = kept;
        gone
    }

    /// It is open, and the list has it no more, though nothing says that it was put away.
    pub(in crate::app) fn is_unlisted(&self, thread: &str) -> bool {
        { self.threads.unlisted.iter() }.any(|row| row.id == thread)
    }
}
