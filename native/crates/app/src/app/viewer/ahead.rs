//! The pictures of the rows above and below the screen, got before somebody scrolls there.
//!
//! By the rows of the thread and not by what is drawn: the list makes its rows half a window ahead
//! only, which at a wheel's speed is no time at all on a slow line.

use std::ops::Range;

use talia_native_client::attached;
use talia_native_client::connection::State as Connection;
use talia_native_client::thread::Kind;
use talia_native_client::timeline::Row;

use super::{Answer, Origin, attached_key, kept, named_by, pictured, tool_key};
use crate::app::conversation::Loaded;
use crate::app::{Entry, Main};
use crate::rows::heads;

/// So many pictures each way.
const AHEAD: usize = 8;
/// And no further than this many rows.
const ROWS: usize = 40;
/// How many are on their way at a time: who scrolls meanwhile waits for these at most.
const BESIDE: usize = 2;

#[derive(Clone)]
enum Next {
    /// Of a message, by its attachment.
    Sent(String),
    /// Of an answer or a step, by what it is kept under.
    Named(String, Origin),
}

impl Next {
    fn name(&self) -> String {
        match self {
            Self::Sent(id) => attached_key(id),
            Self::Named(key, _) => key.clone(),
        }
    }
}

impl Main {
    /// Goes on with them, in all panes, while nothing that is seen is on its way: a slow line
    /// belongs to what is looked at.
    pub(in crate::app) fn get_pictures_ahead(&mut self) {
        let (mut ahead, mut seen) = (0, 0);
        self.every_pane(|main| {
            main.seen.looked = main.navigate.seen.clone();
            for name in main.pictures_under_way() {
                if main.seen.ahead.contains(&name) {
                    ahead += 1;
                } else {
                    seen += 1;
                }
            }
        });
        if seen > 0 {
            return;
        }
        self.every_pane(|main| {
            while ahead < BESIDE
                && let Some(next) = main.next_ahead()
            {
                let name = next.name();
                match next {
                    Next::Sent(id) => main.load_picture(id),
                    Next::Named(key, origin) => main.want_picture(None, key, origin),
                }
                main.seen.ahead.insert(name);
                ahead += 1;
            }
        });
    }

    /// The rows that the list says are on the screen are those of this moment.
    pub(crate) fn rows_are_placed(&mut self) {
        let seen = self.navigate.seen.clone();
        // What stands over the first message stays there, or goes, when others come before it.
        let is_head = |at: &usize| {
            let down_to = self.rows.get(..=*at).unwrap_or_default();
            heads(down_to.iter().map(|entry| &entry.row))
        };
        let over = seen.clone().take_while(is_head).count();
        let first = self.rows.get(seen.start + over);
        self.seen.first = first.map(|entry| (entry.row.key().to_owned(), over));
    }

    /// Somebody has scrolled on since it was last looked for what is ahead.
    pub(crate) fn sees_other_rows(&self) -> bool {
        self.seen.looked != self.navigate.seen
    }

    /// The rows on the screen, also when others came before them since the list told of them.
    pub(in crate::app) fn rows_on_screen(&self) -> Option<Range<usize>> {
        let (seen, (first, over)) = (&self.navigate.seen, self.seen.first.as_ref()?);
        let is_first = |entry: &Entry| entry.row.key() == *first;
        let start = if self.rows.get(seen.start + over).is_some_and(is_first) {
            seen.start
        } else {
            self.rows.iter().position(is_first)?.saturating_sub(*over)
        };
        Some(start..(start + seen.len()).min(self.rows.len()))
    }

    fn pictures_under_way(&self) -> Vec<String> {
        let sent = { self.sent_pictures().iter() }
            .filter(|(_, one)| matches!(one, Loaded::Loading))
            .map(|(id, _)| attached_key(id));
        let named = { self.seen.answers.iter() }
            .filter(|(_, one)| matches!(one, Answer::Loading))
            .map(|(key, _)| key.clone());
        sent.chain(named).collect()
    }

    /// The nearest that nobody asked for, above or below. What lies behind was mostly seen.
    fn next_ahead(&self) -> Option<Next> {
        if !matches!(self.view.connection, Connection::Connected { .. }) {
            return None;
        }
        let seen = self.rows_on_screen()?;
        let cwd = self.folder_of(None);
        let of = |entry: &Entry| pictures_of(&entry.row, cwd.as_deref());
        let up = |entry: &Entry| of(entry).into_iter().rev();
        let (before, below) = self.rows.split_at(seen.end);
        let (above, shown) = before.split_at(seen.start);
        let above: Vec<Next> = { above.iter().rev().take(ROWS) }
            .flat_map(up)
            .take(AHEAD)
            .collect();
        let below: Vec<Next> = below.iter().take(ROWS).flat_map(of).take(AHEAD).collect();
        // A row can be on the screen with its words only.
        { shown.iter().rev().flat_map(up) }
            .chain((0..AHEAD).flat_map(|at| {
                let both = [above.get(at), below.get(at)];
                both.into_iter().flatten().cloned()
            }))
            .find(|next| self.is_unasked(next))
    }

    /// Once is enough: one that was lost with the connection is asked for again when it is seen.
    fn is_unasked(&self, next: &Next) -> bool {
        !self.seen.ahead.contains(&next.name())
            && match next {
                Next::Sent(id) => matches!(self.sent_pictures().get(id), Some(Loaded::Waiting)),
                Next::Named(key, _) => !self.seen.answers.contains_key(key),
            }
    }
}

/// What a row shows, from its top. Not what an opened step shows: that is got when it is seen.
fn pictures_of(row: &Row, cwd: Option<&str>) -> Vec<Next> {
    let item = match row {
        Row::Item(item) | Row::Answer(item) | Row::Member(item) => item,
        Row::Viewed { pictures, .. } => {
            let there = pictures.iter().filter(|picture| !picture.pending);
            let named = there.map(|picture| {
                let origin = Origin::Viewed {
                    item: picture.item.clone(),
                    path: picture.path.clone(),
                };
                Next::Named(kept(None, &tool_key(&origin)), origin)
            });
            return named.collect();
        }
        _ => return Vec::new(),
    };
    let (sent, words) = match &item.kind {
        Kind::User {
            attachments, text, ..
        } => (attached::attached(attachments), text.as_str()),
        Kind::Question(asked) => (attached::attached(&asked.files), ""),
        Kind::Assistant {
            text,
            streaming: false,
        }
        | Kind::Plan {
            text,
            streaming: false,
        }
        | Kind::SentMessage(text) => (Vec::new(), text.as_str()),
        _ => return Vec::new(),
    };
    let named = if words.contains("![") {
        named_by(words)
    } else {
        Vec::new()
    };
    let sent = sent.into_iter().filter(|one| one.picture);
    let named = named.into_iter().filter(|source| pictured(source, cwd));
    sent.map(|one| Next::Sent(one.id))
        .chain(named.map(|source| {
            let origin = Origin::Named {
                item: String::new(),
                source: source.clone(),
            };
            Next::Named(kept(None, &source), origin)
        }))
        .collect()
}
