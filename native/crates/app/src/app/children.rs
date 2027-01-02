//! Approvals and questions of the threads under a pane's thread, its subagents and side chats,
//! answered in it (the web app's `childThreadApprovalsAtom` and `TimelineChildApprovalCard`,
//! refurnish's `useChildThreadQuestion`). Each thread that asks has its stream followed while a
//! pane shows a thread above it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use serde_json::{Value, json};
use talia_native_client::output::Detail;
use talia_native_client::requests::Asked;
use talia_native_client::thread::{Item, Kind, ThreadFold, ThreadView};
use talia_native_client::timeline::Row;
use talia_native_client::wire::ThreadItem;
use talia_native_client::{Call, Follow, News, STALLED};

use crate::app::Main;

#[derive(Default)]
pub struct State {
    /// By the thread that asks.
    followed: BTreeMap<String, Child>,
}

struct Child {
    /// The stream's, until it ends.
    number: Option<u64>,
    fold: ThreadFold,
    view: Option<ThreadView>,
    /// The diffs a card shows, by item.
    steps: HashMap<String, Arc<Detail>>,
}

/// Whose an approval card or a question is, where that is another thread than the pane's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildAsk {
    pub thread: String,
    pub title: String,
}

impl Child {
    fn approvals(&self) -> impl Iterator<Item = &Arc<Item>> {
        let items = self.view.iter().flat_map(|view| view.items.iter());
        items.filter(|item| matches!(&item.kind, Kind::Approval(one) if one.waiting.pending))
    }

    /// The question that waits in it, the first if there are several.
    fn question(&self) -> Option<&Asked> {
        let items = self.view.iter().flat_map(|view| view.items.iter());
        items
            .filter_map(|item| match &item.kind {
                Kind::Question(asked) if asked.waiting.pending => Some(asked),
                _ => None,
            })
            .min_by_key(|asked| asked.waiting.since)
    }

    fn approval(&self, request: &str) -> Option<&Arc<Item>> {
        self.approvals()
            .find(|item| matches!(&item.kind, Kind::Approval(one) if one.request == request))
    }
}

impl Main {
    /// The threads under this pane's whose approvals are answered here, the longest waiting first.
    fn asking_below(&self) -> &[String] {
        let under = { self.thread_id() }.and_then(|id| self.view.shell.approving.get(id));
        under.map_or(&[], Vec::as_slice)
    }

    /// What those threads ask: the thread and the approval's item.
    pub(super) fn child_approvals(&self) -> Vec<(&str, &Arc<Item>)> {
        let below = self.asking_below().iter();
        let asked = below.filter_map(|thread| {
            let child = self.children.followed.get(thread)?;
            Some(child.approvals().map(move |item| (thread.as_str(), item)))
        });
        asked.flatten().collect()
    }

    /// The questions of the threads under this pane's, one of each, the longest waiting first.
    pub(super) fn child_questions(&self) -> Vec<(&str, &Asked)> {
        let under = self.thread_id();
        let under = under.and_then(|id| self.view.shell.questioning.get(id));
        let asked = under.into_iter().flatten().filter_map(|thread| {
            let child = self.children.followed.get(thread)?;
            Some((thread.as_str(), child.question()?))
        });
        asked.collect()
    }

    /// Whether a panel shows `thread` as a side chat, where what it asks is answered. One without
    /// a field of its own is answered in the pill.
    pub(super) fn is_answered_beside(&self, thread: &str) -> bool {
        let row = self.view.shell.thread(thread);
        row.is_some_and(|row| row.runs_under.is_none()) && self.shows_side(thread)
    }

    /// Whether another pane is where a question of `thread`, which is under this pane's, is
    /// answered: it is open there, or an earlier pane asks it. Two fields for one answer would
    /// each know only half of it.
    pub(super) fn is_asked_elsewhere(&self, thread: &str) -> bool {
        if self.is_answered_beside(thread) {
            return true;
        }
        let (own, mut before) = (self.pane(), true);
        let others = self.of_panes(|main| {
            if main.pane() == own {
                before = false;
                return false;
            }
            let open = main.thread_id();
            let asks = |open| {
                let below = main.view.shell.questioning.get(open);
                below.is_some_and(|below| below.iter().any(|one| one == thread))
            };
            main.has_pill() && (open == Some(thread) || before && open.is_some_and(asks))
        });
        others.into_iter().any(|one| one)
    }

    /// What is in the threads under this one that are read.
    pub(super) fn child_items(&self) -> impl Iterator<Item = &Arc<Item>> {
        let views = self.children.followed.values();
        let views = views.filter_map(|child| child.view.as_ref());
        views.flat_map(|view| view.items.iter())
    }

    /// Whether what `thread` asks belongs to this pane: it is under its thread, and open in none.
    pub(super) fn is_asked_here(&self, thread: &str) -> bool {
        let open = self.of_all_panes(|main| main.thread_id() == Some(thread));
        if open.into_iter().any(|one| one) {
            return false;
        }
        let shell = &self.view.shell;
        let mut next = shell.thread(thread).and_then(|row| row.kin.parent.clone());
        // As many steps as there are threads: a ring of parents ends.
        for _ in 0..shell.threads.len() {
            let Some(above) = next else { return false };
            if self.thread_id() == Some(above.as_str()) {
                return true;
            }
            next = shell.thread(&above).and_then(|row| row.kin.parent.clone());
        }
        false
    }

    /// Whether `thread` still asks this. Where it is not followed the list says whether it asks
    /// anything; true where that knows nothing either.
    pub(super) fn child_may_ask(&self, thread: &str, request: &str) -> bool {
        let child = self.children.followed.get(thread);
        let Some(view) = child.and_then(|child| child.view.as_ref()) else {
            let shell = &self.view.shell;
            let asks = |by: &HashMap<String, Vec<String>>| {
                by.values()
                    .any(|below| below.iter().any(|one| one == thread))
            };
            return !shell.loaded
                || shell.copied
                || asks(&shell.questioning)
                || asks(&shell.approving);
        };
        view.items.iter().any(|item| {
            matches!(&item.kind, Kind::Question(asked)
                if asked.waiting.pending && asked.request == request)
        })
    }

    /// The requests of the cards this pane shows for other threads.
    pub(super) fn child_requests(&self) -> impl Iterator<Item = String> {
        let asked = self.child_approvals().into_iter();
        let request = |(_, item): (&str, &Arc<Item>)| match &item.kind {
            Kind::Approval(approval) => Some(approval.request.clone()),
            _ => None,
        };
        asked.filter_map(request).collect::<Vec<_>>().into_iter()
    }

    /// The thread under another that asks for this approval.
    pub(super) fn child_asking(&self, request: &str) -> Option<String> {
        let mut followed = self.children.followed.iter();
        let asks = followed.find(|(_, child)| child.approval(request).is_some());
        asks.map(|(thread, _)| thread.clone())
    }

    /// Whose card the row of this item is, if it is another thread's.
    pub(super) fn child_of(&self, item: &str) -> Option<ChildAsk> {
        let asked = self.child_approvals();
        let (thread, _) = asked.into_iter().find(|(_, one)| one.id == item)?;
        Some(self.child_named(thread))
    }

    pub(super) fn child_named(&self, thread: &str) -> ChildAsk {
        let row = self.view.shell.thread(thread);
        ChildAsk {
            thread: thread.to_owned(),
            title: row.map_or_else(String::new, |row| row.title.clone()),
        }
    }

    /// Puts the cards into the rows: under the subagent's row where there is one, else at the end.
    pub(super) fn add_child_cards(&self, rows: &mut Vec<Row>) {
        for (thread, item) in self.child_approvals() {
            let row_of = |row: &Row| match row {
                Row::Item(item) | Row::Member(item) | Row::Live { item, .. } => {
                    matches!(&item.kind, Kind::Agent(agent) if agent.thread.as_deref() == Some(thread))
                }
                _ => false,
            };
            let mut at = rows.iter().position(row_of).map_or(rows.len(), |at| at + 1);
            // After those of the same thread that are there.
            let card = |row: &Row| {
                matches!(row, Row::Item(card) if self.child_of(&card.id)
                    .is_some_and(|child| child.thread == thread))
            };
            while rows.get(at).is_some_and(card) {
                at += 1;
            }
            rows.insert(at, Row::Item(Arc::clone(item)));
        }
    }

    /// What is known of a change a card asks about.
    pub(super) fn child_step(&self, thread: &str, item: &str) -> Option<Arc<Detail>> {
        self.children.followed.get(thread)?.steps.get(item).cloned()
    }

    /// The items whose changes this approval is for.
    pub(super) fn child_files(&self, thread: &str, request: &str) -> Vec<String> {
        let child = self.children.followed.get(thread);
        match child
            .and_then(|child| child.approval(request))
            .map(|item| &item.kind)
        {
            Some(Kind::Approval(approval)) => approval
                .files
                .iter()
                .map(|file| file.item.clone())
                .collect(),
            _ => Vec::new(),
        }
    }

    pub(super) fn ask_child_step(&mut self, thread: &str, item: String) {
        self.get_child_step(thread, item, true);
    }

    /// "Retry" of the diff on a card.
    pub(crate) fn retry_child_step(&mut self, thread: &str, item: &str) {
        let detail = self.child_step(thread, item);
        if detail.is_some_and(|detail| detail.has_failed() && !detail.again) {
            self.get_child_step(thread, item.to_owned(), true);
            self.each_pane(Main::refold);
        }
    }

    /// As [`Main::offers_retry`], for the diff on a card.
    pub(crate) fn offers_child_retry(&self, thread: &str, item: &str) -> bool {
        let detail = self.child_step(thread, item);
        !self.is_away() && detail.is_some_and(|detail| detail.has_failed())
    }

    /// See [`Main::steps_reconnected`].
    pub(super) fn child_steps_reconnected(&mut self) {
        let mut failed = Vec::new();
        for (thread, child) in &self.children.followed {
            let steps = { child.steps.iter() }.filter(|(_, step)| step.has_failed() && !step.again);
            failed.extend(steps.map(|(item, _)| (thread.clone(), item.clone())));
        }
        for (thread, item) in failed {
            self.get_child_step(&thread, item, true);
        }
    }

    /// `once_more` as in `Main::ask_side_step`.
    fn get_child_step(&mut self, thread: &str, item: String, once_more: bool) {
        let Some(child) = self.children.followed.get_mut(thread) else {
            return;
        };
        let waiting = Detail::asking(child.steps.get(&item));
        child.steps.insert(item.clone(), waiting);
        let payload = json!({"threadId": thread, "itemId": item});
        let of = thread.to_owned();
        let call = Call::read("orchestration.getTurnItem", payload);
        self.call(call, move |main, answer| {
            let lost = once_more && main.lost_before_this_connection(&answer);
            let Some(child) = main.children.followed.get_mut(&of) else {
                return;
            };
            if lost {
                main.get_child_step(&of, item, false);
                return;
            }
            let detail = match answer {
                Ok(answer) => Detail::answered(answer),
                Err(refusal) => Detail::failed(refusal.text),
            };
            child.steps.insert(item, Arc::new(detail));
            main.each_pane(Main::refold);
        });
    }

    /// Follows the streams of the threads that ask under a pane's thread, and drops the others.
    pub(super) fn follow_children(&mut self) {
        let under = |main: &Main| {
            let questions = { main.thread_id() }
                .and_then(|id| main.view.shell.questioning.get(id))
                .filter(|_| main.has_pill());
            let approvals = main.asking_below().iter();
            approvals
                .chain(questions.into_iter().flatten())
                .cloned()
                .collect::<Vec<_>>()
        };
        let wanted: BTreeSet<String> = self.of_panes(under).into_iter().flatten().collect();
        let mut gone = Vec::new();
        self.children.followed.retain(|thread, child| {
            let kept = wanted.contains(thread);
            if !kept {
                gone.extend(child.number);
            }
            kept
        });
        for number in gone {
            self.unfollow(number);
        }
        for thread in wanted {
            if self.children.followed.contains_key(&thread) {
                continue;
            }
            let payload = json!({
                "threadId": thread, "requestCompletionMarker": true, "acceptTextDeltas": true,
            });
            let follow = Follow::retrying("orchestration.subscribeThread", payload);
            let heard = thread.clone();
            let number = self.follow(follow, move |main, news| main.child_news(&heard, news));
            let child = Child {
                number: Some(number),
                fold: ThreadFold::new(thread.as_str()),
                view: None,
                steps: HashMap::new(),
            };
            self.children.followed.insert(thread, child);
        }
    }

    fn child_news(&mut self, thread: &str, news: News) {
        let Some(child) = self.children.followed.get_mut(thread) else {
            return;
        };
        match news {
            News::Again => {
                child.fold = ThreadFold::new(thread);
                return;
            }
            News::Values(values) => {
                if !apply(&mut child.fold, values) {
                    // Something is missing: ask again from the start.
                    if let Some(number) = child.number {
                        self.unfollow(number);
                    }
                    self.children.followed.remove(thread);
                    self.follow_children();
                    return;
                }
                let view = child.fold.view();
                if !view.loaded {
                    return;
                }
                child.view = Some(view);
            }
            // Its card stands until it is read again.
            News::Ended(Some(why)) if why.tag == STALLED => return,
            // Nothing can be answered in it from here any more.
            News::Ended(_) => (child.number, child.view) = (None, None),
        }
        self.each_pane(|main| {
            main.settle_requests();
            main.refold();
        });
    }
}

/// False when the stream has a gap that a new one mends.
pub(super) fn apply(fold: &mut ThreadFold, values: Vec<Value>) -> bool {
    for value in values {
        let Ok(item) = serde_json::from_value::<ThreadItem>(value) else {
            return fold.sequence().is_none();
        };
        if fold.apply(item).is_err() {
            return fold.sequence().is_none();
        }
    }
    true
}
