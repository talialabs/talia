//! "Fix" on a remark of a pull request: its words and chips into the thread beside the page, else
//! into a new one on the request's own checkout. Nothing is sent: the person reads it over first.

use talia_native_client::pull_comment::{self, Finding};
use talia_native_client::pull_talk::{Item, Remark, Talk, Thread};

use super::Main;

fn thread_of<'a>(talk: &'a Talk, id: &str) -> Option<&'a Thread> {
    talk.items.iter().find_map(|item| match item {
        Item::Thread(one) if one.id == id => Some(one),
        _ => None,
    })
}

fn remark_of<'a>(talk: &'a Talk, id: &str) -> Option<&'a Remark> {
    { talk.items.iter() }
        .flat_map(|item| match item {
            Item::Comment(one) => std::slice::from_ref(one),
            Item::Thread(thread) => &thread.comments,
        })
        .find(|one| one.id == id)
}

impl Main {
    /// "Fix" on the remark `id`, of the thread named: one on a line goes as a whole.
    pub fn fix_pull_finding(&mut self, page: &str, thread: Option<&str>, id: &str) {
        let Some(shown) = self.shown_pull().filter(|shown| shown.key == page) else {
            return;
        };
        let here = self.hands_off();
        let Some(page) = self.pull_page() else { return };
        let (Some(detail), Some(talk)) = (page.detail.as_ref(), page.talk.as_ref()) else {
            return;
        };
        let on_line = { thread.and_then(|thread| thread_of(talk, thread)) }
            .filter(|thread| thread.path.is_some());
        let finding = match on_line {
            Some(thread) => Finding::Thread(thread),
            None => match remark_of(talk, id) {
                Some(one) => Finding::Remark(one),
                None => return,
            },
        };
        let Some((prompt, records)) = pull_comment::fix(detail, shown.number, finding, here) else {
            return;
        };
        if !here {
            let url = detail.url.clone();
            self.hand_to_checkout(&shown, &url, prompt, records);
        } else if let Some(into) = self.thread_id().map(str::to_owned) {
            self.write_for_thread(
                &into,
                &prompt,
                records,
                "Added to the composer",
                "The task is in the composer. Read it over, then send.",
            );
        }
    }
}
