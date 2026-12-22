//! Forking a thread, and quoting a selection into a reply: the state, and what changes it.

use std::collections::{HashMap, HashSet};

use talia_native_client::Call;
use talia_native_client::forks::quote::{self, Part, Quote};
use talia_native_client::forks::{self, Point};
use talia_native_client::thread::{Item, Kind};

use super::*;

#[derive(Default)]
pub struct State {
    /// The answers whose fork the server is making.
    under_way: HashSet<String>,
    /// A fork the server has made: the thread it was asked for in, and the new one, which the list
    /// does not have yet.
    arriving: Option<(String, String)>,
    /// The id of the server, which a quote names.
    pub environment: String,
    /// What "Cite" would quote: the selected part of an answer of the open thread.
    cited: Option<Quote>,
    /// The quotes that go with the next message, by thread.
    quotes: HashMap<String, Vec<Quote>>,
    /// Those of the message sent last, with what stood before its words, should it not arrive.
    sent: HashMap<String, (String, Vec<Quote>)>,
}

impl Main {
    /// Where "Fork from this response" would start, if it is offered under this answer.
    fn fork_point(&self, item: &Item) -> Option<Point> {
        forks::point(self.thread()?, item)
    }

    /// Whether an answer has the button, and whether its fork is under way.
    pub(super) fn fork_button(&self, item: &Item) -> Option<bool> {
        self.fork_point(item)?;
        Some(self.forks.under_way.contains(&item.id))
    }

    /// "Fork from this response": a new thread that goes on from that turn, which is opened when
    /// the list has it (`useTimelineRewind`).
    pub fn fork(&mut self, item: &str) {
        if self.forks.under_way.contains(item) {
            return;
        }
        let found = self.thread().and_then(|thread| {
            let found = thread.items.iter().find(|known| known.id == item)?;
            Some((thread.id.clone(), Arc::clone(found)))
        });
        let Some((source, answer)) = found else {
            return;
        };
        let Some(point) = self.fork_point(&answer) else {
            return;
        };
        let Some(title) = self.thread_row().map(|row| row.title.trim().to_owned()) else {
            return;
        };
        let (command, target) = (self.new_id("command"), self.new_id("thread"));
        let payload = forks::fork(&command, &point, &target, &format!("{title} fork"));
        self.forks.under_way.insert(item.to_owned());
        self.refold();
        let item = item.to_owned();
        self.call(Call::command(payload), move |main, answer| {
            main.forks.under_way.remove(&item);
            match answer {
                Err(refusal) if refusal.text.is_empty() => {
                    main.notice = Some("Failed to fork this response.".to_owned());
                }
                Err(refusal) => main.notice = Some(refusal.text),
                // Unless the user has gone elsewhere since.
                Ok(_) if main.thread_id() == Some(&source) => {
                    main.forks.arriving = Some((source, target));
                    main.open_fork();
                }
                Ok(_) => {}
            }
            main.refold();
        });
    }

    /// Goes to the new fork once it is listed.
    pub(super) fn open_fork(&mut self) {
        let Some((source, target)) = &self.forks.arriving else {
            return;
        };
        if self.thread_id() != Some(source) {
            self.forks.arriving = None;
        } else if self.view.shell.thread(target).is_some() {
            let target = target.clone();
            self.forks.arriving = None;
            self.open_thread(&target);
        }
    }

    /// The text selection changed: `parts` of the texts keyed in `paths`, or none while nothing is
    /// selected or the selection is still being dragged.
    pub(crate) fn selected(&mut self, parts: &[(&str, Part)]) {
        self.forks.cited = self.quoted(parts);
    }

    /// A quote of what is selected, if it is all of one answer.
    fn quoted(&self, parts: &[(&str, Part)]) -> Option<Quote> {
        let thread = self.thread()?;
        let (first, _) = parts.first()?;
        // The texts of an answer are keyed after its item.
        let of = |path: &str, item: &Item| {
            path.split('/').any(|step| {
                let rest = step.strip_prefix("text:").and_then(|key| {
                    let rest = key.strip_prefix(item.id.as_str())?;
                    (rest.is_empty() || rest.starts_with(':')).then_some(())
                });
                rest.is_some()
            })
        };
        let item = thread.items.iter().find(|item| of(first, item))?;
        let Kind::Assistant { text, .. } = &item.kind else {
            return None;
        };
        if !parts.iter().all(|(path, _)| of(path, item)) {
            return None;
        }
        let parts: Vec<Part> = parts.iter().map(|(_, part)| *part).collect();
        Some(Quote {
            environment: self.forks.environment.clone(),
            thread: thread.id.clone(),
            message: item.message.clone()?,
            selector: quote::selected(text, &parts)?,
        })
    }

    /// What "Cite" would quote now.
    #[must_use]
    pub fn citable(&self) -> Option<&Quote> {
        let quote = self.forks.cited.as_ref()?;
        (Some(quote.thread.as_str()) == self.thread_id()).then_some(quote)
    }

    /// "Cite selection in composer".
    pub fn cite(&mut self) {
        let Some(quote) = self.citable().filter(|quote| !quote.too_long()).cloned() else {
            return;
        };
        self.forks.cited = None;
        self.forks.quotes.entry(quote.thread.clone()).or_default().push(quote);
    }

    /// The quotes that go with the next message of the open thread.
    #[must_use]
    pub fn quotes(&self) -> &[Quote] {
        let quotes = self.thread_id().and_then(|id| self.forks.quotes.get(id));
        quotes.map_or(&[], Vec::as_slice)
    }

    pub fn unquote(&mut self, index: usize) {
        let Some(id) = self.thread_id().map(str::to_owned) else {
            return;
        };
        if let Some(quotes) = self.forks.quotes.get_mut(&id)
            && index < quotes.len()
        {
            quotes.remove(index);
        }
    }

    /// The message with the thread's quotes as it is sent. They are gone from the field then.
    pub(super) fn take_quotes(&mut self, thread: &str, written: String) -> String {
        let Some(quotes) = self.forks.quotes.remove(thread).filter(|all| !all.is_empty()) else {
            return written;
        };
        let message = quote::message(&quotes, &written);
        let before = quote::message(&quotes, "");
        self.forks.sent.insert(thread.to_owned(), (before, quotes));
        message
    }

    /// A message that did not arrive: its quotes go back above the field, and its words are
    /// returned for the field.
    pub(super) fn give_quotes_back(&mut self, thread: &str, message: String) -> String {
        let Some((before, quotes)) = self.forks.sent.get(thread) else {
            return message;
        };
        let Some(words) = message.strip_prefix(before.as_str()) else {
            return message;
        };
        let words = words.trim_start().to_owned();
        let mut quotes = quotes.clone();
        self.forks.sent.remove(thread);
        let here = self.forks.quotes.entry(thread.to_owned()).or_default();
        quotes.append(here);
        *here = quotes;
        words
    }
}
