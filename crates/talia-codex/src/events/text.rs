//! Streamed text: buffered, and sent whole at most once per interval
//! (`ProviderTextDeltaCoalescer.ts`).

use indexmap::IndexMap;
use talia_model::Timestamp;

/// One item's text, to be sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Update {
    pub turn: String,
    pub item: String,
    pub text: String,
    pub completed: bool,
    /// A reply that a later one took the place of.
    pub discarded: bool,
}

struct Buffered {
    text: String,
    dirty: bool,
}

/// The texts of one kind that are being written, by turn and item.
pub(super) struct Coalescer {
    interval: i64,
    items: IndexMap<(String, String), Buffered>,
    due: Option<i64>,
}

impl Coalescer {
    pub fn new(interval: i64) -> Self {
        Self {
            interval,
            items: IndexMap::new(),
            due: None,
        }
    }

    pub fn append(&mut self, turn: &str, item: &str, delta: &str, now: Timestamp) {
        if delta.is_empty() {
            return;
        }
        let key = (turn.to_owned(), item.to_owned());
        let buffered = self.items.entry(key).or_insert(Buffered {
            text: String::new(),
            dirty: false,
        });
        buffered.text.push_str(delta);
        buffered.dirty = true;
        self.due.get_or_insert(now.epoch_millis() + self.interval);
    }

    pub fn due(&self) -> Option<i64> {
        self.due
    }

    /// What changed since the last flush, if one is due.
    pub fn flush(&mut self, now: Timestamp) -> Vec<Update> {
        if self.due.is_none_or(|due| due > now.epoch_millis()) {
            return Vec::new();
        }
        self.due = None;
        let changed = self.items.iter_mut().filter_map(|((turn, item), it)| {
            std::mem::take(&mut it.dirty).then(|| Update {
                turn: turn.clone(),
                item: item.clone(),
                text: it.text.clone(),
                completed: false,
                discarded: false,
            })
        });
        changed.collect()
    }

    /// Ends one item: its text is the final one, or what was streamed.
    pub fn complete(&mut self, turn: &str, item: &str, final_text: Option<&str>) -> Update {
        let key = (turn.to_owned(), item.to_owned());
        let streamed = self.items.shift_remove(&key);
        let text = match final_text {
            Some(text) => text.to_owned(),
            None => streamed.map(|it| it.text).unwrap_or_default(),
        };
        let (turn, item) = key;
        Update {
            turn,
            item,
            text,
            completed: true,
            discarded: false,
        }
    }

    /// Ends every item of a turn.
    pub fn finish(&mut self, turn: &str, discard: impl Fn(&str) -> bool) -> Vec<Update> {
        let mut ended = Vec::new();
        self.items.retain(|(of, item), it| {
            if of != turn {
                return true;
            }
            let discarded = discard(item);
            ended.push(Update {
                turn: of.clone(),
                item: item.clone(),
                text: if discarded {
                    String::new()
                } else {
                    std::mem::take(&mut it.text)
                },
                completed: true,
                discarded,
            });
            false
        });
        ended
    }
}
