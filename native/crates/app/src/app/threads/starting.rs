//! A new thread stands in the list from the key on that sends its first message. The server needs its
//! time to make the thread, and a row that comes only then moves the list a second time, long after
//! the message and the page are at rest. The web app waits for the server.
//!
//! It is only drawn: whatever asks whether the server has a thread asks [`Main::view`], which does
//! not have this one. The server's own row has the same id, and takes its place without a movement.
//! A launch that is refused or not answered makes the thread a draft again, and the row goes.

use std::cell::RefCell;
use std::sync::Arc;

use talia_native_client::shell::{ShellView, ThreadRow};
use talia_native_client::threads::{self as start, Launch};

use super::{Draft, Stage};
use crate::app::Main;

/// The server's list with the rows of what is being started.
#[derive(Default)]
pub(super) struct State(RefCell<Option<With>>);

/// It is made once for as long as both are the same: the list of all servers is kept by it.
struct With {
    of: Arc<ShellView>,
    rows: Vec<Arc<ThreadRow>>,
    gone: Vec<String>,
    shell: Arc<ShellView>,
}

fn same(now: &[Arc<ThreadRow>], was: &[Arc<ThreadRow>]) -> bool {
    now.len() == was.len() && now.iter().zip(was).all(|(now, was)| Arc::ptr_eq(now, was))
}

impl Draft {
    /// Its row, until the server must have told of the thread.
    fn starting_row(&self, shell: &ShellView) -> Option<&Arc<ThreadRow>> {
        let waits = match self.stage {
            Stage::Sending(_) => true,
            // One that the list does not have by now is in no list, or gone again.
            Stage::Started => {
                { self.made_at.zip(shell.sequence) }.is_none_or(|(at, told)| told < at)
            }
            Stage::Writing | Stage::Asked(_) => false,
        };
        let row = self.listed.as_ref().filter(|_| waits)?;
        shell.thread(&row.id).is_none().then_some(row)
    }
}

impl Main {
    /// The first message of a new thread is sent: its row is in the list from now on.
    pub(super) fn list_started(&mut self, launch: &Launch) {
        let (shell, now) = (Arc::clone(&self.view.shell), self.outbox_time());
        if let Some(draft) = self.threads.find_mut(&launch.thread) {
            let row = start::started_row(&draft.row, &launch.model, &launch.access, &shell, now);
            draft.listed = Some(Arc::new(row));
            draft.made_at = None;
        }
    }

    /// The row of a thread that is being started and that the server's list does not have.
    pub(crate) fn starting_row(&self, id: &str) -> Option<&Arc<ThreadRow>> {
        self.threads.find(id)?.starting_row(&self.view.shell)
    }

    /// What the lists show of this server: its own list with the threads that are being started, and
    /// without those that were just archived.
    pub(crate) fn listed_shell(&self) -> Arc<ShellView> {
        let shell = &self.view.shell;
        let rows: Vec<Arc<ThreadRow>> = { self.threads.drafts.iter() }
            .filter_map(|draft| draft.starting_row(shell))
            .cloned()
            .collect();
        let gone = self.just_archived();
        let mut kept = self.threads.starts.0.borrow_mut();
        if rows.is_empty() && gone.is_empty() {
            *kept = None;
            return Arc::clone(shell);
        }
        if let Some(kept) = &*kept
            && Arc::ptr_eq(&kept.of, shell)
            && same(&rows, &kept.rows)
            && gone == kept.gone
        {
            return Arc::clone(&kept.shell);
        }
        let mut with = shell.with_rows(&rows);
        if !gone.is_empty() {
            with = with.without(&gone);
        }
        let with = Arc::new(with);
        *kept = Some(With {
            of: Arc::clone(shell),
            rows,
            gone,
            shell: Arc::clone(&with),
        });
        with
    }
}
