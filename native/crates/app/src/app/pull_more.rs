//! The rest of a long conversation on a line, read when it is asked for.

use std::collections::HashSet;

use talia_native_client::Call;
use talia_native_client::pull_talk;

use super::Main;
use super::notices::Notice;

#[derive(Default)]
pub struct State {
    /// What is being read: the page, the conversation and the place in it.
    asked: HashSet<(String, String, String)>,
}

impl Main {
    #[must_use]
    pub fn pull_more_busy(&self, thread: &str) -> bool {
        let page = self.pull_key().unwrap_or_default();
        let mut asked = self.pull_more.asked.iter();
        asked.any(|(at, one, _)| *at == page && one == thread)
    }

    /// "Load more comments" of the conversation, on the page it was drawn for.
    pub fn load_more_pull_comments(&mut self, page: &str, thread: &str, cursor: &str) {
        let Some(shown) = self.shown_pull().filter(|shown| shown.key == page) else {
            return;
        };
        let asked = (shown.key.clone(), thread.to_owned(), cursor.to_owned());
        if self.pull_more_busy(thread) || !self.pull_more.asked.insert(asked.clone()) {
            return;
        }
        let mut input = shown.payload;
        input["threadId"] = thread.into();
        input["cursor"] = cursor.into();
        self.call(Call::read(pull_talk::MORE, input), move |main, answer| {
            main.pull_more.asked.remove(&asked);
            let (key, thread, cursor) = asked;
            let added = answer.ok().and_then(|answer| {
                let mut activity = main.pull_code.activity.get(&key)?.clone();
                let comments = answer["comments"].is_array();
                // Read again meanwhile: what was asked for is of the list before.
                let added = pull_talk::add_comments(&mut activity, &thread, &cursor, &answer);
                if added {
                    if let Some(loaded) = main.pull_loaded(&key) {
                        loaded.keep(&thread, &answer);
                    }
                    main.retalk_pull(&key, &activity);
                    // A host that gives the same place again is not asked for ever.
                    if answer["nextCursor"] != cursor.as_str() {
                        main.reach_pull_rewrite(&key);
                    }
                }
                comments.then_some(())
            });
            if added.is_none() {
                main.notify(Notice::error("More comments could not be loaded"));
            }
        });
    }
}
