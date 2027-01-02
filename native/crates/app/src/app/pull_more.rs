//! The rest of a long conversation on a line, read when it is asked for.

use std::collections::{HashMap, HashSet};

use talia_native_client::Call;
use talia_native_client::pull_talk;
use talia_native_client::unloaded::Unloaded;

use super::Main;
use crate::late::Lost;

#[derive(Default)]
pub struct State {
    /// What is being read: the page, the conversation and the place in it.
    asked: HashSet<(String, String, String)>,
    /// What did not come, by the page and the conversation, with the place in it. Also while it is
    /// asked for again.
    lost: HashMap<(String, String), (String, Lost)>,
}

impl Main {
    #[must_use]
    pub fn pull_more_busy(&self, thread: &str) -> bool {
        let page = self.pull_key().unwrap_or_default();
        let mut asked = self.pull_more.asked.iter();
        asked.any(|(at, one, _)| *at == page && one == thread)
    }

    /// Where the next comments of the conversation begin, as the page that is shown has it now.
    pub(crate) fn pull_more_cursor(&self, thread: &str) -> Option<String> {
        let activity = self.pull_code.activity.get(&self.pull_key()?)?;
        pull_talk::cursor_of(activity, thread)
    }

    /// Why the rest of the conversation that begins at `cursor` did not come.
    pub(crate) fn pull_more_lost(&self, thread: &str, cursor: &str) -> Option<&Lost> {
        let of = (self.pull_key()?, thread.to_owned());
        let (at, lost) = self.pull_more.lost.get(&of)?;
        (at == cursor).then_some(lost)
    }

    /// The server is there again: what the page of the pull request that is shown did not get is
    /// asked for once more.
    pub(super) fn pull_page_reconnected(&mut self) {
        self.pull_more_reconnected();
        self.pull_pictures_reconnected();
    }

    pub(super) fn pull_more_reconnected(&mut self) {
        let Some(page) = self.pull_key() else {
            return;
        };
        let again = { self.pull_more.lost.iter() }
            .filter(|((at, _), (_, lost))| *at == page && self.asks_anew(lost))
            .map(|((_, thread), (cursor, _))| (thread.clone(), cursor.clone()));
        for (thread, cursor) in again.collect::<Vec<_>>() {
            self.load_more_pull_comments(&page, &thread, &cursor);
        }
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
        let of = (shown.key.clone(), thread.to_owned());
        if let Some((_, lost)) = self.pull_more.lost.get_mut(&of) {
            lost.asked = true;
        }
        let (host, over) = (self.pull_host(), self.connection_number());
        let mut input = shown.payload;
        input["threadId"] = thread.into();
        input["cursor"] = cursor.into();
        self.call(Call::read(pull_talk::MORE, input), move |main, answer| {
            main.pull_more.asked.remove(&asked);
            main.pull_more.lost.remove(&of);
            let (key, thread, cursor) = asked;
            let refused =
                { answer.as_ref().err() }.map(|refusal| Lost::of_host(refusal, &host, over));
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
                let lost = refused.unwrap_or_else(|| {
                    let why = Unloaded::again("The server's answer could not be read.");
                    Lost::new(why, false, over)
                });
                let anew = main.asks_anew(&lost);
                main.pull_more.lost.insert(of, (cursor, lost));
                if anew {
                    main.pull_more_reconnected();
                }
            }
        });
    }
}
