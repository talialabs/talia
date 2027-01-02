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
        let Some(kept) = &mut self.kept else {
            return self.tell(Event::NoKeptConfig);
        };
        let (config, list, way) =
            tokio::join!(kept.read_config(), kept.read_list(), kept.read_way());
        let list = list.map(|list| kept.go_on_with_list(list));
        self.ways.recall(way);
        // Before the list, whose rows are drawn with it.
        self.tell(config.map_or(Event::NoKeptConfig, Event::KeptConfig));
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
        // All at once, and each is shown when it is read.
        let untouched = { self.threads.iter() }.filter(|one| !one.asked && one.fold.is_untouched());
        let reads: Vec<_> = untouched
            .map(|one| (one.fold.id().to_owned(), kept.read_thread(one.fold.id())))
            .collect();
        for (id, read) in reads {
            let Ok(Some(thread)) = read.await else {
                continue;
            };
            let opened = { self.threads.iter_mut() }.find(|one| one.fold.id() == id);
            if let (Some(one), Some(kept)) = (opened, &mut self.kept) {
                one.keep(thread, kept);
                self.publish_thread(&id);
            }
        }
    }
}
