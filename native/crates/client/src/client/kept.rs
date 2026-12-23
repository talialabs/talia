//! What the copy on this computer shows before the server has spoken.

use super::*;

impl Worker {
    pub(super) fn keep_now(&mut self, done: std::sync::mpsc::Sender<()>) {
        match &mut self.kept {
            Some(kept) => kept.keep_now(done),
            // Nothing is kept, so there is nothing to wait for.
            None => drop(done),
        }
    }

    pub(super) async fn show_kept_list(&mut self) {
        let Some(kept) = &self.kept else {
            return;
        };
        if let Some(list) = kept.read_list().await {
            self.shell = list;
            let shell = Arc::new(self.shell.view());
            self.publish(|view| view.shell = shell);
        }
    }

    /// The open thread, when nothing is known of it yet.
    pub(super) async fn show_kept_thread(&mut self) {
        let Some((kept, open)) = self.kept.as_ref().zip(self.thread.as_ref()) else {
            return;
        };
        if !open.is_untouched() {
            return;
        }
        if let Some(thread) = kept.read_thread(open.id()).await {
            self.thread = Some(thread);
            self.publish_thread();
        }
    }
}
