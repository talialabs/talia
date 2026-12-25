//! Up in the empty message field brings the thread's earlier messages back into it, and Down goes
//! the other way (`navigatePromptHistory` in `composerCommandKey.ts`).

use talia_native_client::prompt_history::{self, Position, Step};
use talia_native_client::thread::Older;
use talia_native_client::timeline::Row;

use super::Main;

#[derive(Default)]
pub struct State {
    at: Option<At>,
    loading: Option<Loading>,
}

/// The message that stands in the field of a thread.
struct At {
    thread: String,
    position: Position,
    /// What the field says with it.
    words: String,
}

/// Up at the oldest message that is here: it goes on when the page before it is.
struct Loading {
    thread: String,
    words: String,
    caret: (usize, usize),
    /// The oldest row then.
    oldest: Option<String>,
    /// The client is at it: the page before this one had failed, and that is no answer to this.
    begun: bool,
}

impl Main {
    /// Up (`back`) or Down in the message field, with the caret in its first or last line. False
    /// when the key is the field's own.
    pub(crate) fn recall(&mut self, back: bool, repeated: bool) -> bool {
        let Some(thread) = self.thread_id().map(str::to_owned) else {
            return false;
        };
        let words = self.draft_words();
        // Over a selection the arrows are the field's.
        let (start, end) = self.draft.range();
        if start != end
            || !self.may_recall()
            || !words.is_empty() && self.recalled(&thread, &words).is_none()
        {
            return false;
        }
        let older = self.thread().map(|thread| thread.older);
        if !back {
            self.recall.loading = None;
        } else if { self.recall.loading.as_ref() }.is_some_and(|one| one.thread == thread)
            && (repeated || older == Some(Older::Loading))
        {
            return true;
        }
        if self.recall_step(back, &thread, &words) {
            return true;
        }
        // One page for each press: a page without a message of the user leaves the next press to
        // load the one before it.
        let more = matches!(older, Some(Older::More | Older::Failed | Older::Loading));
        if !back || !more {
            return false;
        }
        self.load_older();
        self.recall.loading = Some(Loading {
            thread,
            words,
            caret: self.draft.range(),
            oldest: self.oldest_row(),
            begun: older != Some(Older::Failed),
        });
        true
    }

    /// Something was typed: a message that was changed is a new one, and the page that Up asked for
    /// brings none back.
    pub(crate) fn recall_typed(&mut self) {
        if self.recall.at.is_none() && self.recall.loading.is_none() {
            return;
        }
        let words = self.draft_words();
        self.recall.at.take_if(|one| one.words != words);
        self.recall.loading.take_if(|one| one.words != words);
    }

    /// The thread's view changed: the page that Up asked for may be here. Nothing happens in a
    /// field that was left or changed since.
    pub(super) fn recall_loaded(&mut self) {
        let Some(loading) = &self.recall.loading else {
            return;
        };
        if self.thread_id() != Some(&loading.thread) {
            // Its field has lost the keyboard to this one.
            if self.is_front() {
                self.recall.loading = None;
            }
            return;
        }
        let older = self.thread().map(|thread| thread.older);
        let over = match older {
            Some(Older::None) => true,
            Some(Older::Failed) => loading.begun,
            _ => false,
        };
        if self.draft.focused && self.oldest_row() == loading.oldest && !over {
            if let Some(loading) = &mut self.recall.loading {
                loading.begun |= older == Some(Older::Loading);
            }
            return;
        }
        let same = self.draft.focused
            && self.draft.range() == loading.caret
            && self.draft_words() == loading.words;
        let Some(loading) = self.recall.loading.take() else {
            return;
        };
        if same && self.may_recall() {
            self.recall_step(true, &loading.thread, &loading.words);
        }
    }

    fn oldest_row(&self) -> Option<String> {
        let first = self.thread()?.items.first()?;
        Some(first.id.clone())
    }

    /// Not over a question's answer, nor while something goes with the message or words are
    /// dictated into it.
    fn may_recall(&self) -> bool {
        let coming = self.thread_id().map_or(0, |id| self.pictures_coming(id));
        self.question().is_none()
            && self.asking.is_none()
            && self.pictures().is_empty()
            && self.files().is_empty()
            && coming == 0
            && !self.dictation_under_way()
    }

    fn recalled(&self, thread: &str, words: &str) -> Option<&Position> {
        let at = self.recall.at.as_ref();
        let at = at.filter(|one| one.thread == thread && one.words == words);
        at.map(|one| &one.position)
    }

    fn recall_step(&mut self, back: bool, thread: &str, words: &str) -> bool {
        let Some(view) = self.thread() else {
            return false;
        };
        let sent: Vec<_> = { self.sent_rows(thread) }
            .filter_map(|row| match row {
                Row::Item(item) => Some(item),
                _ => None,
            })
            .collect();
        let entries = prompt_history::entries(view.items.iter().chain(&sent));
        let position = self.recalled(thread, words);
        let current = position.map_or(words, |one| &one.recalled);
        let Some(step) = prompt_history::step(back, &entries, position, current) else {
            return false;
        };
        let Step {
            position,
            prompt,
            records,
        } = step;
        self.keep_records(records);
        self.set_draft_words(&prompt);
        let end = self.draft.text.len();
        self.draft.set_caret(end);
        self.close_suggestions();
        self.recall.at = position.map(|position| At {
            thread: thread.to_owned(),
            position,
            words: self.draft_words(),
        });
        true
    }
}
