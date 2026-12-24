//! What a thread asks for, in the request's own words, for the rows of the short thread list
//! (`useThreadAsk.ts` of the `refurnish` fork). A server's list tells only of which kind the
//! request is, so the thread that asks is followed on its server while it does. Until it has come
//! the row says the kind.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;
use talia_native_client::glance::Link;
use talia_native_client::shell::inbox::{self, Line};
use talia_native_client::thread::ThreadFold;
use talia_native_client::time::Millis;
use talia_native_client::{Follow, News, STALLED};

use super::children::apply;
use super::{App, Main, short_list};

/// So many threads at most are followed on one server.
const MOST: usize = 20;

#[derive(Default)]
pub struct State {
    /// By the thread that asks.
    followed: BTreeMap<String, Asking>,
}

struct Asking {
    /// The stream's, until it ends.
    number: Option<u64>,
    fold: ThreadFold,
    words: Option<String>,
}

impl Main {
    /// What this thread asks for, once that is known.
    pub(crate) fn asked_words(&self, thread: &str) -> Option<&str> {
        self.request_words.followed.get(thread)?.words.as_deref()
    }

    /// The threads whose requests its rows tell of, the latest asked first.
    fn asks_in_rows(&self, before: Millis, now: Millis) -> BTreeSet<String> {
        let link = Link::of(&self.view.connection);
        let mut asking: Vec<(Millis, String)> = { self.view.shell.threads.iter() }
            .filter(|row| inbox::has_row(row))
            .filter_map(|row| match inbox::line(row, link, before, now) {
                // Another server's is followed there: its thread has a row too.
                Line::Asks {
                    server: None,
                    thread,
                    ..
                } => Some((row.at, thread)),
                _ => None,
            })
            .collect();
        asking.sort_by(|a, b| b.cmp(a));
        { asking.into_iter() }
            .take(MOST)
            .map(|(_, thread)| thread)
            .collect()
    }

    /// Follows these and drops the others.
    fn follow_asks(&mut self, wanted: &BTreeSet<String>) {
        let mut gone = Vec::new();
        self.request_words.followed.retain(|thread, asking| {
            let kept = wanted.contains(thread);
            if !kept {
                gone.extend(asking.number);
            }
            kept
        });
        for number in gone {
            self.unfollow(number);
        }
        for thread in wanted {
            if self.request_words.followed.contains_key(thread) {
                continue;
            }
            let payload = json!({
                "threadId": thread, "requestCompletionMarker": true, "acceptTextDeltas": true,
            });
            let follow = Follow::retrying("orchestration.subscribeThread", payload);
            let heard = thread.clone();
            let number = self.follow(follow, move |main, news| main.ask_news(&heard, news));
            let asking = Asking {
                number: Some(number),
                fold: ThreadFold::new(thread.as_str()),
                words: None,
            };
            self.request_words.followed.insert(thread.clone(), asking);
        }
    }

    fn ask_news(&mut self, thread: &str, news: News) {
        let Some(asking) = self.request_words.followed.get_mut(thread) else {
            return;
        };
        match news {
            News::Again => asking.fold = ThreadFold::new(thread),
            News::Values(values) => {
                if !apply(&mut asking.fold, values) {
                    // Something is missing: it is asked for again from the start.
                    let number = asking.number;
                    self.request_words.followed.remove(thread);
                    if let Some(number) = number {
                        self.unfollow(number);
                    }
                    return;
                }
                let view = asking.fold.view();
                if view.loaded {
                    asking.words = inbox::request_words(&view.items);
                }
            }
            // The words stand while it asks.
            News::Ended(Some(why)) if why.tag == STALLED => {}
            News::Ended(why) => {
                asking.number = None;
                self.ended_with(why.as_ref(), |main| {
                    main.request_words
                        .followed
                        .retain(|_, one| one.number.is_some());
                });
            }
        }
    }
}

impl App {
    /// Follows what the rows of the short list ask for, on each row's own server; none while there
    /// is no such list.
    fn follow_all_asks(&mut self, on: bool, now: Millis) {
        let before = self.short_kept().unread_before();
        let Some(main) = self.main() else { return };
        let wanted: Vec<(String, BTreeSet<String>)> = { self.every_screen(main) }
            .map(|(server, screen)| {
                let shown = on && !main.hides(server);
                let asks = shown.then(|| screen.asks_in_rows(before, now));
                (server.to_owned(), asks.unwrap_or_default())
            })
            .filter(|(server, asks)| {
                let followed =
                    { self.server_screen(server) }.map(|one| &one.request_words.followed);
                followed.is_some_and(|followed| !followed.keys().eq(asks.iter()))
            })
            .collect();
        for (server, asks) in wanted {
            if let Some(screen) = self.server_mut(&server) {
                screen.follow_asks(&asks);
            }
        }
    }

    /// What the short list needs done at each turn of the app.
    pub(super) fn tend_short_list(&mut self, visible: bool, now: Millis) -> bool {
        let on = self.main().is_some_and(short_list::on);
        self.follow_all_asks(on, now);
        super::tidy::follow_deletion_in_short(self);
        // The menu of the last searches goes with the row it hangs on.
        let row = on && self.main().is_some_and(|main| !main.sidebar_hidden);
        let closed = !row && self.close_search_menu();
        if !on {
            return closed;
        }
        self.keep_first_pinned_groups();
        self.note_use(visible, now) || closed
    }
}
