//! What waits for an answer in the pill: the approvals and questions of the open thread and of
//! those under it, and what the user has to do for what runs ([`super::to_do`]). One is shown at a
//! time, their order does not change, and the shown one stays until it is answered or the arrows go
//! to another. After an answer the pill says so for a moment before the next one comes.

use std::sync::Arc;

use talia_native_client::requests::{Answer, Approval, Reply, verdict};
use talia_native_client::thread::{Item, Kind};
use talia_native_client::time::Millis;
use talia_native_client::{link_request, secret};

use super::pasted::Place;
use super::pill::{About, Face};
use super::{ChildAsk, Main};

/// How long the answer that was given is said.
const SAID_FOR: Millis = 1_200;

#[derive(Default)]
pub struct State {
    /// The request that is shown.
    shown: Option<String>,
    /// The person went to it, past these requests, which waited then.
    by_hand: Option<Vec<String>>,
    /// What was just answered.
    said: Option<Said>,
}

struct Said {
    words: &'static str,
    until: Millis,
}

/// One request that waits.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Waits {
    /// [`About::Approval`], [`About::Asked`], [`About::Card`] or [`About::ForUser`].
    pub about: About,
    /// For a card, its item.
    pub request: String,
    /// The thread under the open one that asks, where it is not that itself.
    pub child: Option<String>,
    /// Nobody hears an answer any more.
    lost: bool,
}

/// The one that is shown, and which it is of how many.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shown {
    pub waits: Waits,
    pub at: usize,
    pub count: usize,
}

impl Main {
    /// All that wait: what the thread itself asks, then what those under it ask, approvals first,
    /// and last what is to be done, for which no agent stands still.
    fn pill_waits(&self) -> Vec<Waits> {
        if !self.has_pill() {
            return Vec::new();
        }
        let one = |about, request: &str, child: Option<&str>, reply| Waits {
            about,
            request: request.to_owned(),
            child: child.map(str::to_owned),
            lost: reply == Reply::Lost,
        };
        let approval = |approval: &Approval, child| {
            let reply = approval.waiting.reply;
            one(About::Approval, &approval.request, child, reply)
        };
        let mut all: Vec<Waits> = self.approvals().map(|of| approval(of, None)).collect();
        let own = self.question();
        all.extend(own.map(|of| one(About::Asked, &of.request, None, of.waiting.reply)));
        all.extend(self.open_cards().map(|item| Waits {
            about: About::Card,
            request: item.id.clone(),
            child: None,
            lost: false,
        }));
        // What the panel beside the thread asks is answered there.
        let below = { self.child_approvals().into_iter() }
            .filter(|(thread, _)| !self.is_answered_beside(thread));
        all.extend(below.filter_map(|(thread, item)| match &item.kind {
            Kind::Approval(of) => Some(approval(of, Some(thread))),
            _ => None,
        }));
        let below = { self.child_questions().into_iter() }
            .filter(|(thread, _)| !self.is_asked_elsewhere(thread));
        all.extend(
            below
                .map(|(thread, of)| one(About::Asked, &of.request, Some(thread), of.waiting.reply)),
        );
        all.extend(self.to_do().into_iter().map(|(request, _)| Waits {
            about: About::ForUser,
            request,
            child: None,
            lost: false,
        }));
        all
    }

    /// Whether the pill has this request among those that wait.
    pub(crate) fn waits_in_pill(&self, request: &str) -> bool {
        self.pill_waits().iter().any(|one| one.request == request)
    }

    /// The thread's own cards that ask for a secret or a link.
    fn open_cards(&self) -> impl Iterator<Item = &Arc<Item>> {
        let items = self
            .thread()
            .into_iter()
            .flat_map(|thread| thread.items.iter());
        items.filter(|item| match &item.kind {
            Kind::Secret(asked) => asked.open(),
            Kind::Link(asked) => asked.state == link_request::State::Pending,
            _ => false,
        })
    }

    /// The card in the pill, in its item.
    #[must_use]
    pub fn pill_card(&self) -> Option<&Arc<Item>> {
        let shown = self
            .pill_ask()
            .filter(|one| one.waits.about == About::Card)?;
        self.open_cards()
            .find(|item| item.id == shown.waits.request)
    }

    /// The request in the pill, none while it says what was just answered.
    #[must_use]
    pub fn pill_ask(&self) -> Option<Shown> {
        let asks = &self.pill.asks;
        let shown = asks.shown.as_ref().filter(|_| asks.said.is_none())?;
        let mut all = self.pill_waits();
        let count = all.len();
        let at = all.iter().position(|one| one.request == *shown)?;
        Some(Shown {
            waits: all.swap_remove(at),
            at,
            count,
        })
    }

    /// Whether the pill asks for this thread under the open one.
    #[must_use]
    pub fn pill_asks_of(&self, thread: &str) -> bool {
        let waits = self.pill_waits();
        waits.iter().any(|one| one.child.as_deref() == Some(thread))
    }

    /// Whose the shown request is, where it is another thread's.
    #[must_use]
    pub fn pill_ask_of(&self, shown: &Shown) -> Option<ChildAsk> {
        Some(self.child_named(shown.waits.child.as_deref()?))
    }

    /// The approval in the pill, in its item.
    #[must_use]
    pub fn pill_approval(&self) -> Option<(Shown, &Arc<Item>)> {
        let shown = { self.pill_ask() }.filter(|shown| shown.waits.about == About::Approval)?;
        let is = |item: &&Arc<Item>| matches!(&item.kind, Kind::Approval(one) if one.request == shown.waits.request);
        let item = match &shown.waits.child {
            Some(child) => { self.child_approvals().into_iter() }
                .filter_map(|(thread, item)| (thread == child).then_some(item))
                .find(is),
            None => self.thread()?.items.iter().find(is),
        };
        Some((shown, item?))
    }

    /// What the closed pill says of them, or of the answer that was just given.
    pub(super) fn pill_ask_face(&self) -> Option<Face> {
        let says = |about, words| Face {
            about,
            words,
            detail: None,
            beside: 0,
            since: None,
            rests: true,
        };
        if let Some(said) = &self.pill.asks.said {
            return Some(says(About::Answered, said.words.to_owned()));
        }
        let shown = self.pill_ask()?;
        if shown.waits.about == About::ForUser {
            return self.to_do_face();
        }
        let child = self.pill_ask_of(&shown);
        let words = match (shown.waits.about, child) {
            (About::Approval, Some(child)) => format!("Approval from {}", child.title),
            (About::Approval, None) => match &self.pill_approval()?.1.kind {
                Kind::Approval(approval) => approval.title().to_owned(),
                _ => return None,
            },
            (About::Card, _) => match &self.pill_card()?.kind {
                Kind::Secret(_) => "Secret needed".to_owned(),
                _ => "Link requested".to_owned(),
            },
            (_, Some(child)) => format!("Question from {}", child.title),
            _ if { self.asked_in_pill() }.is_some_and(|(_, asked)| asked.questions.len() > 1) => {
                "Questions waiting".to_owned()
            }
            _ => "Question waiting".to_owned(),
        };
        Some(says(shown.waits.about, words))
    }

    /// Looks at what waits now. The shown one stays, but a question that nobody has begun to
    /// answer makes way for an approval, and what is to be done for whatever an agent asks. Closed,
    /// that makes way whatever is written there: the agent stands still, and nobody would see why.
    /// Gone to by hand, it stays in front of what waited then, and not of what comes later.
    /// Closed over one thing to do, the pill goes to one that is new.
    pub(super) fn settle_pill_ask(&mut self) {
        let all = self.pill_waits();
        let place = |request: &String| all.iter().position(|one| one.request == *request);
        let at = self.pill.asks.shown.as_ref().and_then(place);
        if let Some(gone) = self.pill.asks.shown.take_if(|_| at.is_none()) {
            self.pill.asks.by_hand = None;
            if let Some(words) = self.answered_here(&gone) {
                let until = self.time_noted() + SAID_FOR;
                self.pill.asks.said = Some(Said { words, until });
            }
        }
        if self.pill.asks.said.is_some() {
            return;
        }
        let first = { all.iter() }.find(|one| !one.lost).or(all.first());
        let closed = |one: &Waits| {
            one.about == About::ForUser
                && (self.is_shut(&one.request) || !self.pill_is_open(About::ForUser))
        };
        let by_hand = self.pill.asks.by_hand.as_ref();
        let comes = |one: &&Waits| {
            let passed = by_hand.is_some_and(|passed| passed.contains(&one.request));
            one.about != About::ForUser && !one.lost && !passed
        };
        let next = match at.and_then(|at| all.get(at)) {
            Some(shown) if closed(shown) => match first {
                Some(first) if first.about != About::ForUser => Some(first),
                _ => Some(shown),
            },
            Some(shown) if shown.about == About::ForUser => match all.iter().find(comes) {
                Some(one) if !self.has_begun(shown) => Some(one),
                _ => Some(shown),
            },
            Some(shown) if shown.about == About::Approval || by_hand.is_some() => Some(shown),
            Some(shown) => match first {
                Some(first) if first.about == About::Approval && !self.has_begun(shown) => {
                    Some(first)
                }
                _ => Some(shown),
            },
            None => first,
        };
        let shut = |one: &&Waits| one.about == About::ForUser && self.is_shut(&one.request);
        let new = next.filter(shut).and_then(|_| self.new_to_do());
        let next = new.or_else(|| next.map(|one| one.request.clone()));
        if next != self.pill.asks.shown {
            let came = next.is_some();
            self.pill.answering = false;
            self.pill.asks.by_hand = None;
            self.pill.asks.shown = next;
            if came {
                self.pill_is_asked();
            }
        }
    }

    /// Whether the person is at the answer to this question.
    fn has_begun(&self, question: &Waits) -> bool {
        let has_key = |thread: &str| {
            let place = Place::answer(thread, &question.request);
            !self.keys_at(&place).is_empty()
        };
        if question.about == About::Card {
            // An approval does not take the place of a card that is being filled in.
            return self.secrets.begun(&question.request) || self.link_cards.dialog().is_some();
        }
        self.pill.answering || !self.answer_field.text.is_empty() || self.dictating_answer() || {
            self.asks.get(&question.request)
        }
        .is_some_and(|ask| {
            let given = |answer: &Answer| *answer != Answer::default();
            let written = ask.index > 0 || ask.answers.values().any(given);
            let files = self.answers_have_files(&ask.thread, &question.request);
            ask.responding || written || files || has_key(&ask.thread)
        })
    }

    /// What to say of a request that has gone, if it was answered here.
    fn answered_here(&self, request: &str) -> Option<&'static str> {
        let items = self
            .thread()
            .into_iter()
            .flat_map(|thread| thread.items.iter());
        for item in items.filter(|item| item.id == request) {
            match &item.kind {
                Kind::Secret(asked) => {
                    return match asked.state {
                        secret::State::Saved => Some("Saved"),
                        secret::State::Declined => Some("Declined"),
                        secret::State::Pending | secret::State::Ended => None,
                    };
                }
                Kind::Link(asked) => {
                    return match asked.state {
                        link_request::State::Linked { .. } => Some("Linked"),
                        link_request::State::Declined => Some("Declined"),
                        _ => None,
                    };
                }
                _ => {}
            }
        }
        if let Some(decision) = self.decided.get(request) {
            return Some(verdict(Some(*decision), true).0);
        }
        let ask = self.asks.get(request).filter(|ask| ask.responding)?;
        Some(match ask.dismissed {
            true => "Dismissed",
            false => "Answered",
        })
    }

    /// When what was just answered is said long enough.
    pub(super) fn pill_said_until(&self) -> Option<Millis> {
        self.pill.asks.said.as_ref().map(|said| said.until)
    }

    /// The next one, once the answer was said for long enough. True where that changed something.
    pub(super) fn say_no_more(&mut self, now: Millis) -> bool {
        let said = &mut self.pill.asks.said;
        let over = said.take_if(|said| said.until <= now).is_some();
        if over {
            self.settle_requests();
        }
        over
    }

    /// Opens the pill at this request.
    pub(crate) fn show_ask(&mut self, request: &str) {
        let waited = self.pill_waits().into_iter().map(|one| one.request);
        self.pill.asks = State {
            shown: Some(request.to_owned()),
            by_hand: Some(waited.collect()),
            said: None,
        };
        // Before it is looked at: from one that is closed the pill goes to one that is new.
        self.unshut(request);
        self.settle_requests();
        self.open_ask();
    }

    /// Opens the question of a row in the pill: of this thread, or for a subagent that takes no
    /// messages of the one above it, which asks in its place.
    pub(crate) fn go_to_ask(&mut self, request: &str) {
        if !self.has_pill() {
            let shell = &self.view.shell;
            let above = |id: &str| shell.thread(id).and_then(|row| row.runs_under.clone());
            let mut top = self.thread_id().and_then(above);
            // As many steps as there are threads: a ring ends.
            for _ in 0..shell.threads.len() {
                match top.as_deref().and_then(above) {
                    Some(next) => top = Some(next),
                    None => break,
                }
            }
            if let Some(top) = top {
                self.open_thread(&top);
            }
        }
        self.show_ask(request);
    }

    /// To the request after the shown one, or `back` to that before it, going round.
    pub fn turn_ask(&mut self, back: bool) {
        let Some(Shown { at, count, .. }) = self.pill_ask() else {
            return;
        };
        let to = (at + if back { count - 1 } else { 1 }) % count;
        if let Some(next) = self.pill_waits().get(to) {
            self.show_ask(&next.request);
        }
    }

    /// The approval that a row of the conversation stands for.
    pub(crate) fn show_approval_of(&mut self, row: &str) {
        let of_row = |item: &&Arc<Item>| item.id == row;
        let own = self
            .thread()
            .and_then(|thread| thread.items.iter().find(of_row));
        let request = own.and_then(|item| match &item.kind {
            Kind::Approval(approval) => Some(approval.request.clone()),
            _ => None,
        });
        if let Some(request) = request.filter(|_| self.has_pill()) {
            self.show_ask(&request);
        }
    }
}
