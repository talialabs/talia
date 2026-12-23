//! Merging, arming and rebasing a whole stack from the page of one of its pull requests
//! (`PullRequestStackMenu`).
//!
//! What is sent is what the question named: the stack, the head of every layer it touches and the
//! method. After the yes the pull request and the stack are read once more; where either differs
//! the question is asked again and nothing goes out. The request is sent once, and what became of
//! each layer is said from the stack as it is read afterwards.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use serde_json::{Value, json};
use talia_native_client::commits::pulls::{self, Detail};
use talia_native_client::commits::refusal_words;
use talia_native_client::pull_stack::{self, Act, Blocker, Outcome, Sent, Stack};
use talia_native_client::time::Millis;
use talia_native_client::{Call, Store, pull_review};

use super::Main;
use super::commits::pulls::{Shown, Stack as Membership};
use super::notices::Notice;
use super::right::Surface;

/// Whether the app offers to merge, arm and rebase a whole stack at all. The one place that
/// says so: off, the card only lists the layers, and switching auto-merge off stays.
pub const OFFERED: bool = true;

/// The server waits five minutes for a merge that GitHub runs, and a rebase pushes each layer.
const ACT_WITHIN: Duration = Duration::from_secs(330);
/// The reads between the yes and the request.
const READ_WITHIN: Duration = Duration::from_secs(15);

#[derive(Default)]
pub struct State {
    /// By page: the stack as it was last read.
    seen: HashMap<String, Stack>,
    question: Option<Question>,
    /// By the stack's address, whichever page and project it was pressed from: the number of
    /// that try, and what is being done.
    running: HashMap<String, (u64, Sent)>,
    tries: u64,
    /// By the stack's address.
    reports: HashMap<String, Report>,
    /// By the stack's address: the head of each layer that was in front of the person.
    heads: HashMap<String, HashMap<u64, String>>,
    /// By the stack's address: layers a rebase of the person's own pushed, with the head from
    /// before, until a read shows another.
    moved: HashMap<String, HashMap<u64, String>>,
    /// By page: when its stack was last read.
    synced: HashMap<String, Millis>,
    /// Where what was sent and not settled is kept over a quit.
    store: Option<Store>,
    environment: String,
    kept: BTreeMap<String, Sent>,
}

/// What the question names, which is what a yes sends.
#[derive(Clone)]
pub struct Question {
    page: String,
    pub act: Act,
    /// The pull request of the page, which a merge lands through.
    pub number: u64,
    pub stack: Stack,
    /// Empty for a rebase.
    pub method: String,
    /// Of the page's pull request: the head that was seen.
    head: Option<String>,
    /// The checks of the page's pull request that had not passed, by name and status.
    troubled: Vec<(String, String)>,
    /// How often what was asked about changed after it was asked.
    pub changed: u32,
    /// The last such change was in the checks alone.
    pub checks_changed: bool,
    /// The clock when it came up.
    shown: Option<f64>,
}

/// What became of the last request from a page.
pub struct Report {
    pub sent: Sent,
    pub outcome: Outcome,
    /// Only a read begun after this one says anything of it.
    after: u64,
    /// The stack as read since, where it could be read.
    pub now: Option<Stack>,
    /// Reading it again did not work.
    pub failed: bool,
    /// What the server said it stopped for.
    pub why: Option<String>,
    /// The page it was sent from.
    page: String,
}

impl Report {
    fn new(sent: Sent, outcome: Outcome, after: u64, page: String) -> Self {
        Self {
            sent,
            outcome,
            after,
            now: None,
            failed: false,
            why: None,
            page,
        }
    }

    /// Whether it is not known how the request ended, which keeps the whole stack out of reach.
    fn unknown(&self) -> bool {
        self.outcome == Outcome::Unsure
            && !self.now.as_ref().is_some_and(|now| self.sent.done_in(now))
    }
}

impl State {
    /// True when a request was on its way: its answer is not heard any more.
    pub(super) fn take_over(&mut self, old: Self) -> bool {
        let lost = !old.running.is_empty();
        let answered = old.reports.into_iter().map(|(stack, mut report)| {
            report.after = 0;
            (stack, report)
        });
        self.reports.extend(answered);
        for (stack, (_, sent)) in old.running {
            let report = Report::new(sent, Outcome::Unsure, 0, String::new());
            self.reports.insert(stack, report);
        }
        lost
    }

    /// These layers' next heads are of the person's own rebase.
    fn moves_own(&mut self, stack: &str, sent: &Sent, numbers: &[u64]) {
        let moved = self.moved.entry(stack.to_owned()).or_default();
        for (number, head, _) in &sent.layers {
            if numbers.contains(number) {
                moved.insert(*number, head.clone());
            }
        }
    }

    /// Keeps on disk what was sent and may have been done.
    fn keep(&mut self) {
        let running = { self.running.iter() }.map(|(stack, (_, sent))| (stack, sent));
        let unknown = { self.reports.iter() }
            .filter(|(_, report)| report.unknown())
            .map(|(stack, report)| (stack, &report.sent));
        let kept: BTreeMap<String, Sent> = running
            .chain(unknown)
            .map(|(stack, sent)| (stack.clone(), sent.clone()))
            .collect();
        if kept == self.kept {
            return;
        }
        let Some(store) = &self.store else {
            return;
        };
        match store.keep_stacks_sent(&self.environment, &kept) {
            Ok(()) => self.kept = kept,
            // Held in memory either way; only a quit would lose it.
            Err(error) => eprintln!("talia: a stack's request could not be kept: {error}"),
        }
    }
}

/// The repository and host of a page's pull request.
fn place(shown: &Shown) -> (Option<&str>, &str) {
    let text = |key: &str| shown.payload[key].as_str();
    (text("host"), text("repository").unwrap_or_default())
}

/// Whether the page kept under this key is of a pull request of that stack.
fn is_of(page: &str, sent: &Sent) -> bool {
    let page = page.to_lowercase();
    { sent.members.iter() }
        .any(|number| page.ends_with(&format!("/{}#{number}", sent.repository).to_lowercase()))
}

/// The checks that had not passed (`merge_question`), by name and status.
fn troubled(detail: &Detail) -> Vec<(String, String)> {
    let stands = ["failure", "cancelled", "pending", "action-required"];
    { detail.checks.iter() }
        .filter(|check| stands.contains(&check.status.as_str()))
        .map(|check| (check.name.clone(), check.status.clone()))
        .collect()
}

/// Whether nothing stands in the way now that did not when it was asked.
fn no_new_trouble(asked: &[(String, String)], now: &Detail) -> bool {
    let mut seen: Vec<&(String, String)> = asked.iter().collect();
    let now = troubled(now);
    now.iter().all(|one| {
        let had = seen.iter().position(|seen| *seen == one);
        had.map(|at| seen.swap_remove(at)).is_some()
    })
}

/// What a button of the card was drawn for.
#[derive(Clone)]
pub struct Drawn {
    pub page: String,
    pub stack: Stack,
    pub number: u64,
    pub method: String,
}

impl Drawn {
    fn method_of(&self, act: Act) -> &str {
        if act == Act::Rebase { "" } else { &self.method }
    }
}

/// Whether the person may do `act` to a stack from this pull request at all.
fn offers(detail: &Detail, act: Act) -> bool {
    let may = &detail.capabilities;
    let queued = detail.merge_queue.is_some();
    if !OFFERED || !may.stack_actions {
        return false;
    }
    match act {
        Act::Merge => {
            let armed = may.stack_auto_merge && detail.auto_merge_enabled == Some(true);
            !queued && !armed && pull_review::can_perform(detail, "merge")
        }
        Act::Arm => {
            !queued && may.stack_auto_merge && pull_review::can_perform(detail, "enable-auto-merge")
        }
        Act::Rebase => detail.viewer_permissions.stack_rebase,
    }
}

/// Why the stack as it is does not let `act` through `number`.
fn held_back(stack: &Stack, act: Act, number: u64) -> Option<String> {
    let blocker = stack.blocker(act, number)?;
    let words = match blocker {
        Blocker::MissingRevisions => "The host did not say the commit of every layer.",
        _ if act == Act::Rebase => "Every layer above the merged ones must be open.",
        _ => "Every layer being merged must be open and ready for review.",
    };
    Some(words.to_owned())
}

/// The head of the page's pull request as the stack names it.
fn head_in(stack: &Stack, number: u64) -> Option<&str> {
    let layer = stack.layers.iter().find(|layer| layer.number == number)?;
    layer.head_sha.as_deref()
}

impl Main {
    /// The stack of the shown page, as it was last read.
    #[must_use]
    pub fn pull_stack(&self) -> Option<&Stack> {
        let key = self.shown_pull()?.key;
        self.pull_stack.seen.get(&key)
    }

    /// What was last read after a restart: what may have been done is not forgotten by a quit.
    pub(crate) fn load_stacks_sent(&mut self, store: Store, environment: String) {
        self.pull_stack.kept = store.stacks_sent(&environment);
        for (stack, sent) in &self.pull_stack.kept {
            let report = Report::new(sent.clone(), Outcome::Unsure, 0, String::new());
            let reports = &mut self.pull_stack.reports;
            reports.entry(stack.clone()).or_insert(report);
        }
        self.pull_stack.store = Some(store);
        self.pull_stack.environment = environment;
    }

    /// The stack of this pull request that something is under way for, or not known to have
    /// ended: by the stack's address where the page's is read, else by the pull requests that
    /// were in it.
    fn stack_held(&self, page: &str, host: Option<&str>, repository: &str, number: u64) -> bool {
        let State {
            seen,
            running,
            reports,
            ..
        } = &self.pull_stack;
        let by_address = seen.get(page).is_some_and(|stack| {
            running.contains_key(&stack.url) || reports.get(&stack.url).is_some_and(Report::unknown)
        });
        by_address
            || { running.values() }.any(|(_, sent)| sent.covers(host, repository, number))
            || { reports.values() }
                .any(|report| report.unknown() && report.sent.covers(host, repository, number))
    }

    /// Whether nothing may be written to the shown pull request: its stack is being worked on,
    /// or it is not known what became of that.
    #[must_use]
    pub fn pull_stack_held(&self) -> bool {
        self.shown_pull().is_some_and(|shown| {
            let (host, repository) = place(&shown);
            self.stack_held(&shown.key, host, repository, shown.number)
        })
    }

    pub(super) fn pull_stack_holds(&self, shown: &Shown) -> bool {
        let (host, repository) = place(shown);
        self.stack_held(&shown.key, host, repository, shown.number)
    }

    /// The same for one of the list's rows.
    pub(super) fn pull_stack_holds_one(&self, host: &str, repository: &str, number: u64) -> bool {
        self.stack_held("", Some(host), repository, number)
    }

    /// What is being done to the stack of the shown page's pull request.
    #[must_use]
    pub fn pull_stack_running(&self) -> Option<Act> {
        let shown = self.shown_pull()?;
        let (host, repository) = place(&shown);
        let running = &self.pull_stack.running;
        let seen = self.pull_stack.seen.get(&shown.key);
        let found = seen.and_then(|stack| running.get(&stack.url)).or_else(|| {
            let mut all = running.values();
            all.find(|(_, sent)| sent.covers(host, repository, shown.number))
        });
        found.map(|(_, sent)| sent.act)
    }

    /// What became of the last request to the stack of the shown page's pull request, with its
    /// stack's address.
    #[must_use]
    pub fn pull_stack_report(&self) -> Option<(&str, &Report)> {
        let shown = self.shown_pull()?;
        let (host, repository) = place(&shown);
        let reports = &self.pull_stack.reports;
        let seen = self.pull_stack.seen.get(&shown.key);
        let found = seen
            .and_then(|stack| reports.get_key_value(&stack.url))
            .or_else(|| {
                let mut all = reports.iter();
                all.find(|(_, report)| report.sent.covers(host, repository, shown.number))
            });
        found.map(|(stack, report)| (stack.as_str(), report))
    }

    /// The person has looked at it.
    pub fn dismiss_stack_report(&mut self, stack: &str) {
        self.pull_stack.reports.remove(stack);
        self.pull_stack.keep();
    }

    /// Whether this layer has a head that was not in front of the person before.
    #[must_use]
    pub fn pull_stack_newer(&self, stack: &Stack, number: u64) -> bool {
        let seen = self.pull_stack.heads.get(&stack.url);
        let seen = seen.and_then(|heads| heads.get(&number));
        let now = { stack.layers.iter() }.find(|layer| layer.number == number);
        let now = now.and_then(|layer| layer.head_sha.as_ref());
        seen.zip(now).is_some_and(|(seen, now)| seen != now)
    }

    /// When the shown page's stack was last read, and the time now.
    #[must_use]
    pub fn pull_stack_synced(&self) -> Option<(Millis, Millis)> {
        let shown = self.shown_pull()?;
        let read = *self.pull_stack.synced.get(&shown.key)?;
        (read > 0).then(|| (read, self.time_noted()))
    }

    /// The question in front of the person, while its page is shown.
    #[must_use]
    pub fn pull_stack_question(&self) -> Option<&Question> {
        let question = self.pull_stack.question.as_ref()?;
        let shown = self.shown_pull()?;
        (shown.key == question.page).then_some(question)
    }

    pub(super) fn drop_stack_question(&mut self) -> bool {
        self.pull_stack.question.take().is_some()
    }

    /// No answers the question.
    pub fn keep_stack(&mut self) {
        self.drop_stack_question();
    }

    pub fn stack_question_shown(&mut self, clock: f64) {
        if let Some(question) = &mut self.pull_stack.question {
            question.shown = Some(clock);
        }
    }

    /// Not until a double click would be over.
    #[must_use]
    pub fn stack_takes_answer(&self, clock: f64, double_click: f64) -> bool {
        let shown = { self.pull_stack.question.as_ref() }.and_then(|question| question.shown);
        shown.is_some_and(|shown| clock - shown >= double_click.max(0.5))
    }

    /// Whether the button for `act` is there, and why it cannot be pressed: `Some(None)` where
    /// it can, `Some(Some(_))` where it is dimmed, with the words why where there are any.
    #[must_use]
    pub fn pull_stack_offer(&self, act: Act) -> Option<Option<String>> {
        let shown = self.shown_pull()?;
        let page = self.pull_page()?;
        let detail = page.detail.as_ref()?;
        let stack = self.pull_stack.seen.get(&shown.key)?;
        if !self.pull_may_write() || !offers(detail, act) {
            return None;
        }
        if let Some(why) = held_back(stack, act, shown.number) {
            return Some(Some(why));
        }
        let unseen = page.seen_head() != head_in(stack, shown.number);
        if unseen && page.fresh {
            let words = "There are commits you have not seen; load them first.";
            return Some(Some(words.to_owned()));
        }
        if self.pull_stack_running().is_some() {
            return Some(Some(String::new()));
        }
        if self.pull_stack_holds(&shown) {
            let words = "Look at the layers and dismiss the result before asking again.";
            return Some(Some(words.to_owned()));
        }
        let waits = !page.fresh
            || page.reading
            || page.merging
            || page.stack != Membership::Stacked
            || self.pull_branch_running().is_some()
            || act != Act::Rebase && self.merge_method().is_none();
        Some(waits.then(String::new))
    }

    /// Whether the stack's auto-merge is on from this layer and may be taken back.
    #[must_use]
    pub fn pull_stack_armed(&self) -> bool {
        let detail = self.pull_page().and_then(|page| page.detail.as_ref());
        detail.is_some_and(|detail| {
            self.pull_may_write()
                && detail.merge_queue.is_none()
                && detail.capabilities.stack_auto_merge
                && pull_review::can_perform(detail, "disable-auto-merge")
        })
    }

    /// A button of the card: asks.
    pub fn ask_stack_action(&mut self, drawn: &Drawn, act: Act) {
        let Some(shown) = self.shown_pull().filter(|shown| shown.key == drawn.page) else {
            return;
        };
        let method = self.merge_method().unwrap_or_default();
        let same = self.pull_stack.seen.get(&shown.key) == Some(&drawn.stack)
            && (act == Act::Rebase || method == drawn.method)
            && drawn.number == shown.number;
        if !same || self.pull_stack_offer(act) != Some(None) {
            return;
        }
        self.disarm_pulls();
        let page = self.pull_page();
        let head = page.and_then(|page| page.seen_head());
        let detail = page.and_then(|page| page.detail.as_ref());
        self.pull_stack.question = Some(Question {
            troubled: detail.map(troubled).unwrap_or_default(),
            act,
            number: drawn.number,
            stack: drawn.stack.clone(),
            method: drawn.method_of(act).to_owned(),
            head: head.map(str::to_owned),
            page: shown.key,
            changed: 0,
            checks_changed: false,
            shown: None,
        });
    }

    /// What the question would be if it were asked now.
    fn stack_question_now(&self, asked: &Question) -> Option<Question> {
        let stack = self.pull_stack.seen.get(&asked.page)?.clone();
        let page = self.pull_page()?;
        let method = if asked.act == Act::Rebase {
            String::new()
        } else {
            self.merge_method()?
        };
        Some(Question {
            stack,
            method,
            head: page.seen_head().map(str::to_owned),
            troubled: page.detail.as_ref().map(troubled)?,
            ..asked.clone()
        })
    }

    /// The yes of the question.
    pub fn confirm_stack_action(&mut self, now: Millis) {
        self.note_time(now);
        let Some(asked) = self.pull_stack_question().cloned() else {
            return;
        };
        let Some(shown) = self.shown_pull() else {
            return;
        };
        // Its yes is dimmed while the page is read.
        if self.pull_page().is_some_and(|page| page.reading) {
            return;
        }
        let offered = self.pull_stack_offer(asked.act) == Some(None);
        let current = self.stack_question_now(&asked).filter(|_| offered);
        let Some(current) = current else {
            self.drop_stack_question();
            let title = pull_stack::failed_words(asked.act);
            let words = "The pull request or its stack has changed. Nothing was sent.";
            self.notify(Notice::error(title).text(words));
            return;
        };
        let detail = self.pull_page().and_then(|page| page.detail.as_ref());
        let other = current.stack != asked.stack
            || current.method != asked.method
            || current.head != asked.head;
        // A rebase does not wait for checks.
        let troubled = asked.act != Act::Rebase
            && !detail.is_some_and(|detail| no_new_trouble(&asked.troubled, detail));
        if other || troubled {
            self.pull_stack.question = Some(Question {
                changed: asked.changed + 1,
                checks_changed: !other,
                shown: None,
                ..current
            });
            return;
        }
        self.drop_stack_question();
        self.pull_stack.tries += 1;
        let number = self.pull_stack.tries;
        let (host, repository) = place(&shown);
        let host = host.unwrap_or_default();
        let sent = Sent::new(&asked.stack, asked.act, asked.number, host, repository);
        let stack = asked.stack.url.clone();
        self.pull_stack
            .running
            .insert(stack.clone(), (number, sent));
        self.pull_stack.reports.remove(&stack);
        // Seen in the question that was answered.
        let layers = asked.stack.layers.iter();
        let heads = layers.filter_map(|layer| Some((layer.number, layer.head_sha.clone()?)));
        self.pull_stack.heads.insert(stack, heads.collect());
        self.read_before_stack(shown, asked, number, now);
    }

    fn stack_try(&self, stack: &str, number: u64) -> bool {
        let held = self.pull_stack.running.get(stack);
        held.is_some_and(|(held, _)| *held == number)
    }

    /// The try ends with nothing sent.
    fn stack_unsent(&mut self, shown: &Shown, stack: &str, act: Act, words: &str) {
        self.pull_stack.running.remove(stack);
        self.pull_stack.keep();
        let title = pull_stack::failed_words(act);
        let which = shown.number;
        self.notify(Notice::error(title).text(format!("#{which}: {words} Nothing was sent.")));
    }

    /// The pull request and its stack, past what the server keeps.
    fn read_before_stack(&mut self, shown: Shown, asked: Question, number: u64, at: Millis) {
        let payload = json!({ "reference": shown.payload });
        let call = Call::change(pulls::INVALIDATE, payload).within(READ_WITHIN);
        self.call(call, move |main, answer| {
            let stack = asked.stack.url.clone();
            if !main.stack_try(&stack, number) {
                return;
            }
            if let Err(refusal) = answer {
                let words = refusal_words(&refusal);
                return main.stack_unsent(&shown, &stack, asked.act, &words);
            }
            let mut payload = shown.payload.clone();
            payload["allowStale"] = false.into();
            let call = Call::change(pulls::DETAIL, payload).within(READ_WITHIN);
            main.call(call, move |main, answer| {
                if !main.stack_try(&stack, number) {
                    return;
                }
                let read = answer
                    .map_err(|refusal| refusal_words(&refusal))
                    .and_then(|value| {
                        serde_json::from_value::<Detail>(value).map_err(|error| error.to_string())
                    });
                let detail = match read {
                    Ok(detail) => detail,
                    Err(words) => return main.stack_unsent(&shown, &stack, asked.act, &words),
                };
                let call = Call::change(pulls::STACK, shown.payload.clone()).within(READ_WITHIN);
                main.call(call, move |main, answer| {
                    if !main.stack_try(&stack, number) {
                        return;
                    }
                    match answer {
                        Ok(answer) => main.judge_stack(shown, asked, number, at, &detail, &answer),
                        Err(refusal) => {
                            let words = refusal_words(&refusal);
                            main.stack_unsent(&shown, &stack, asked.act, &words);
                        }
                    }
                });
            });
        });
    }

    /// Sends it where what was read is what the question named.
    fn judge_stack(
        &mut self,
        shown: Shown,
        asked: Question,
        number: u64,
        at: Millis,
        detail: &Detail,
        answer: &Value,
    ) {
        let url = asked.stack.url.clone();
        if self.pressed_too_long_ago(at) {
            let words = "Reading it again took more than 15 seconds.";
            return self.stack_unsent(&shown, &url, asked.act, words);
        }
        let stack = Stack::read(answer);
        let holds = |stack: &Stack| {
            offers(detail, asked.act)
                && held_back(stack, asked.act, asked.number).is_none()
                && detail.head_sha == asked.head
                && (asked.act == Act::Rebase || no_new_trouble(&asked.troubled, detail))
                && (asked.act == Act::Rebase
                    || detail.merge_methods().contains(&asked.method.as_str()))
        };
        if stack.as_ref() == Some(&asked.stack) && holds(&asked.stack) {
            return self.send_stack(shown, asked, number, at, &detail.provider);
        }
        self.pull_stack.running.remove(&url);
        self.pull_stack.keep();
        // The stack changed, and the pull request of the page did not: asked again.
        let again = stack.as_ref().is_some_and(|stack| {
            *stack != asked.stack
                && holds(stack)
                && head_in(stack, asked.number) == asked.head.as_deref()
        });
        match &stack {
            Some(stack) => self
                .pull_stack
                .seen
                .insert(shown.key.clone(), stack.clone()),
            None => self.pull_stack.seen.remove(&shown.key),
        };
        let shows = self.shown_pull().is_some_and(|one| one.key == shown.key);
        match stack.filter(|_| again && shows) {
            Some(stack) => {
                self.pull_stack.question = Some(Question {
                    stack,
                    changed: asked.changed + 1,
                    checks_changed: false,
                    shown: None,
                    ..asked
                });
            }
            None => {
                let words = "The pull request or its stack has changed. Look at it again.";
                self.stack_unsent(&shown, &url, asked.act, words);
            }
        }
        self.doubt_pull_page(&shown.key);
        self.reread_pull(shown);
    }

    fn send_stack(
        &mut self,
        shown: Shown,
        asked: Question,
        number: u64,
        at: Millis,
        provider: &str,
    ) {
        let url = asked.stack.url.clone();
        let Some((_, sent)) = self.pull_stack.running.get(&url) else {
            return;
        };
        let sent = sent.clone();
        let act = asked.act;
        // On disk before it goes: a quit while it is under way forgets nothing.
        self.pull_stack.keep();
        let method = Some(asked.method.as_str()).filter(|method| !method.is_empty());
        let payload = pull_stack::payload(
            shown.payload.clone(),
            &asked.stack,
            act,
            method,
            asked.head.as_deref(),
        );
        let host = pull_stack::host_words(provider);
        let call = Call::change(pulls::RUN_ACTION, payload)
            .within(ACT_WITHIN)
            .since(at);
        self.call(call, move |main, answer| {
            if !main.stack_try(&url, number) {
                return;
            }
            main.pull_stack.running.remove(&url);
            let which = format!("#{}", shown.number);
            let mut why = None;
            let outcome = match answer {
                Ok(_) => {
                    let (title, words) = pull_stack::done_words(act, shown.number, host);
                    let notice = Notice::success(title);
                    main.notify(notice.text(words.unwrap_or(which)));
                    if act == Act::Rebase {
                        let all = sent.layers.iter().map(|layer| layer.0).collect::<Vec<_>>();
                        main.pull_stack.moves_own(&url, &sent, &all);
                    }
                    Some(Outcome::Taken)
                }
                Err(refusal) => {
                    let words = refusal_words(&refusal);
                    let title = pull_stack::failed_words(act);
                    let under_way = pull_stack::may_be_under_way(&words);
                    if act == Act::Rebase {
                        let pushed = pull_stack::pushed(&words);
                        main.pull_stack.moves_own(&url, &sent, &pushed);
                    }
                    let (notice, outcome) = if refusal.never_sent() {
                        let words = format!("{which}: {words} Nothing was sent.");
                        (Notice::error(title).text(words), None)
                    } else if under_way {
                        why = Some(words.clone());
                        let notice = Notice::warning("It may still be done").text(words);
                        (notice, Some(Outcome::Unsure))
                    } else if pull_review::unsure(&refusal) {
                        let words = format!("{which}: look at the layers before trying again.");
                        let notice =
                            Notice::error("No answer came; it may have been done").text(words);
                        (notice, Some(Outcome::Unsure))
                    } else {
                        let said =
                            pull_review::readable_failure(&words, pull_stack::hint_words(act));
                        let notice = Notice::error(title).text(format!("{which}: {said}"));
                        why = Some(said);
                        (notice, Some(Outcome::Refused))
                    };
                    main.notify(notice);
                    outcome
                }
            };
            if let Some(outcome) = outcome {
                let repository = sent.repository.clone();
                let members = sent.members.clone();
                let after = main.pull_reads();
                let mut report = Report::new(sent, outcome, after, shown.key.clone());
                report.why = why;
                main.pull_stack.reports.insert(url.clone(), report);
                // What was read of the other layers is from before it too.
                main.forget_pull_pages_of(&repository, &members, &shown.key);
            }
            main.pull_stack.keep();
            // Whatever was answered, what is on the page is from before it.
            main.doubt_pull_page(&shown.key);
            if main.page() == Some(super::pages::Page::Pulls) {
                main.refresh_pulls();
            }
            main.reread_pull(shown);
        });
    }

    /// Read `read` of a page answered about its stack: null where it is in none, nothing where it
    /// could not be read.
    pub(super) fn heard_stack(&mut self, page: &str, read: u64, answer: Option<&Value>) {
        let Some(stack) = answer.and_then(Stack::read) else {
            // No stack in the answer: the host has none. No answer: what was seen stays.
            if answer.is_some() {
                self.pull_stack.seen.remove(page);
            }
            for report in self.pull_stack.reports.values_mut() {
                let its =
                    report.page == page || report.page.is_empty() && is_of(page, &report.sent);
                report.failed |= its && report.after < read;
            }
            return;
        };
        // Auto-merge that the page no longer shows as on has nothing to report.
        let off = self.pull_page_of(page).is_some_and(|page| {
            page.detail.as_ref().is_some_and(|detail| {
                detail.state == "open"
                    && detail.merge_queue.is_none()
                    && detail.auto_merge_enabled != Some(true)
            })
        });
        if let Some(report) = self.pull_stack.reports.get_mut(&stack.url)
            && report.after < read
        {
            report.now = Some(stack.clone());
            report.failed = false;
            if off
                && report.page == page
                && report.sent.act == Act::Arm
                && report.outcome == Outcome::Taken
            {
                self.pull_stack.reports.remove(&stack.url);
            }
        }
        // Of the layer on screen only what its page shows: commits that wait behind "Load new
        // commits" have not been seen.
        let shown = self.shown_pull().filter(|shown| shown.key == page);
        let here = shown.and_then(|shown| {
            let head = self.pull_page_of(page)?.seen_head()?;
            Some((shown.number, head.to_owned()))
        });
        let moved = self.pull_stack.moved.entry(stack.url.clone()).or_default();
        let heads = self.pull_stack.heads.entry(stack.url.clone()).or_default();
        if let Some((number, head)) = here {
            heads.insert(number, head);
        }
        for layer in &stack.layers {
            if let Some(head) = &layer.head_sha {
                if moved.get(&layer.number).is_some_and(|old| old != head) {
                    moved.remove(&layer.number);
                    heads.insert(layer.number, head.clone());
                }
                heads.entry(layer.number).or_insert_with(|| head.clone());
            }
        }
        self.pull_stack.seen.insert(page.to_owned(), stack);
        let now = self.time_noted();
        self.pull_stack.synced.insert(page.to_owned(), now);
        self.pull_stack.keep();
    }

    /// Auto-merge is being taken back: what was said of switching it on no longer counts.
    fn forget_armed_report(&mut self) {
        let stack = { self.pull_stack_report() }
            .filter(|(_, report)| report.sent.act == Act::Arm)
            .map(|(stack, _)| stack.to_owned());
        if let Some(stack) = stack {
            self.pull_stack.reports.remove(&stack);
            self.pull_stack.keep();
        }
    }

    /// Takes the stack's auto-merge back.
    pub fn disarm_stack(&mut self, drawn: &super::pull_branch::Drawn) {
        if self.pull_stack_held() {
            return;
        }
        self.forget_armed_report();
        self.disable_pull_auto_merge(drawn);
    }

    /// Opens the page of another layer in the panel.
    pub fn open_stack_layer(&mut self, number: u64) {
        if self.page().is_some() {
            return;
        }
        let Some(Surface::PullRequest {
            project,
            host,
            repository,
            ..
        }) = self.surface()
        else {
            return;
        };
        let surface = Surface::PullRequest {
            project: project.clone(),
            host: host.clone(),
            repository: repository.clone(),
            number,
        };
        self.open_surface(surface);
    }
}
