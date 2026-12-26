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
        self.read_found().await;
        let Some(kept) = &self.kept else {
            return;
        };
        let (config, list, way) =
            tokio::join!(kept.read_config(), kept.read_list(), kept.read_way());
        self.ways.recall(way);
        // Before the list, whose rows are drawn with it.
        if let Some(config) = config {
            self.tell(Event::KeptConfig(config));
        }
        if let Some(list) = list {
            self.shell = list;
            self.publish_shell();
        }
    }

    /// The followed threads of which nothing is known yet.
    pub(super) async fn show_kept_threads(&mut self) {
        let Some(kept) = &self.kept else {
            return;
        };
        let mut read = Vec::new();
        for one in self
            .threads
            .iter_mut()
            .filter(|one| one.fold.is_untouched())
        {
            if let Some(mut thread) = kept.read_thread(one.fold.id()).await {
                // Already asked for: the copy may lack the latest until the server says.
                if one.fold.is_behind() {
                    thread.await_sync();
                }
                read.push(thread.id().to_owned());
                one.fold = thread;
            }
        }
        for thread in read {
            self.publish_thread(&thread);
        }
    }
}
