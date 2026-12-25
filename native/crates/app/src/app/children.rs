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

    /// The one of them that is shown: the first, or the one that was turned to.
    pub(super) fn child_question(&self) -> Option<(&str, &Asked)> {
        let asked = self.child_questions();
        asked.get(self.child_turned_to(&asked)).copied()
    }

    fn child_turned_to(&self, asked: &[(&str, &Asked)]) -> usize {
        let turned = self.asking_child.as_deref();
        let at = { asked.iter() }.position(|(thread, _)| Some(*thread) == turned);
        at.unwrap_or(0)
    }

    /// Whose question the pill shows, which one it is of how many; none for the thread's own.
    #[must_use]
    pub fn asks_for_child(&self) -> Option<(ChildAsk, usize, usize)> {
        if self.question().is_some() {
            return None;
        }
        let asked = self.child_questions();
        let at = self.child_turned_to(&asked);
        let (thread, _) = asked.get(at)?;
        Some((self.child_named(thread), at, asked.len()))
    }

    /// To the question of the thread after this one, or `back` to that before it, going round.
    pub fn turn_to_child(&mut self, back: bool) {
        let asked = self.child_questions();
        let count = asked.len();
        let at = self.child_turned_to(&asked) + if back { count.max(1) - 1 } else { 1 };
        let next = asked.get(at % count.max(1));
        self.asking_child = next.map(|(thread, _)| (*thread).to_owned());
        self.settle_requests();
    }

    /// Whether `thread` still asks this. True where nothing is known of it any more.
    pub(super) fn child_may_ask(&self, thread: &str, request: &str) -> bool {
        let child = self.children.followed.get(thread);
        let Some(view) = child.and_then(|child| child.view.as_ref()) else {
            return true;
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

    fn child_named(&self, thread: &str) -> ChildAsk {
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
        let Some(child) = self.children.followed.get_mut(thread) else {
            return;
        };
        if !child.steps.contains_key(&item) {
            child
                .steps
                .insert(item.clone(), Arc::new(Detail::loading()));
        }
        let payload = json!({"threadId": thread, "itemId": item});
        let of = thread.to_owned();
        let call = Call::read("orchestration.getTurnItem", payload);
        self.call(call, move |main, answer| {
            let Some(child) = main.children.followed.get_mut(&of) else {
                return;
            };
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
