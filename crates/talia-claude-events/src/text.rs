//! Streamed text: buffered, and sent whole at most every 50 ms
//! (`ProviderTextDeltaCoalescer.ts`).

use indexmap::IndexMap;
use talia_model::Timestamp;

const FLUSH_MS: i64 = 50;

/// One item's text, to be sent.
pub(crate) struct Update {
    pub item: String,
    pub text: String,
    pub completed: bool,
}

struct Buffered {
    text: String,
    dirty: bool,
}

/// The texts of one kind that are being written. Only one turn runs at a time
/// and its end empties the buffer, so items need no turn.
#[derive(Default)]
pub(crate) struct Coalescer {
    items: IndexMap<String, Buffered>,
    due: Option<i64>,
}

impl Coalescer {
    pub fn append(&mut self, item: &str, delta: &str, now: Timestamp) {
        if delta.is_empty() {
            return;
        }
        match self.items.get_mut(item) {
            Some(buffered) => {
                buffered.text.push_str(delta);
                buffered.dirty = true;
            }
            None => {
                let text = delta.to_owned();
                self.items
                    .insert(item.to_owned(), Buffered { text, dirty: true });
            }
        }
        self.due.get_or_insert(now.epoch_millis() + FLUSH_MS);
    }

    pub fn due(&self) -> Option<i64> {
        self.due
    }

    /// What changed since the last flush.
    pub fn flush(&mut self) -> Vec<Update> {
        self.due = None;
        self.items
            .iter_mut()
            .filter_map(|(item, buffered)| {
                std::mem::take(&mut buffered.dirty).then(|| Update {
                    item: item.clone(),
                    text: buffered.text.clone(),
                    completed: false,
                })
            })
            .collect()
    }

    /// Ends one item. Returns its text and, unless empty, the update.
    pub fn complete(&mut self, item: &str, final_text: Option<&str>) -> (String, Option<Update>) {
        let buffered = self.items.shift_remove(item);
        let text = match final_text {
            Some(text) => text.to_owned(),
            None => buffered.map(|buffered| buffered.text).unwrap_or_default(),
        };
        let update = (!text.is_empty()).then(|| Update {
            item: item.to_owned(),
            text: text.clone(),
            completed: true,
        });
        (text, update)
    }

    /// Ends every item.
    pub fn finish(&mut self) -> Vec<Update> {
        self.items
            .drain(..)
            .map(|(item, buffered)| Update {
                item,
                text: buffered.text,
                completed: true,
            })
            .collect()
    }
}
