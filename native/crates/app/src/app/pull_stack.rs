//! Merging, arming and rebasing a whole stack from the page of one of its pull requests
//! (`PullRequestStackMenu`).
//!
//! What is sent is what the question named: the stack, the head of every layer it touches and the
//! method. After the yes the pull request and the stack are read once more; where either differs
//! the question is asked again and nothing goes out. The request is sent once, and what became of
//! each layer is said from the stack as it is read afterwards.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::{Value, json};
use talia_native_client::commits::pulls::{self, Detail};
use talia_native_client::commits::refusal_words;
use talia_native_client::pull_stack::{self, Act, Blocker, Outcome, Sent, Stack};
use talia_native_client::time::Millis;
use talia_native_client::{Call, pull_review};

use super::Main;
use super::commits::pulls::{Shown, Stack as Membership};
use super::notices::Notice;
use super::right::Surface;

/// The server waits five minutes for a merge that GitHub runs, and a rebase pushes each layer.
const ACT_WITHIN: Duration = Duration::from_secs(330);
/// The reads between the yes and the request.
const READ_WITHIN: Duration = Duration::from_secs(15);

#[derive(Default)]
pub struct State {
    /// By page: the stack as it was last read.
    seen: HashMap<String, Stack>,
    question: Option<Question>,
    /// By page: the number of that try, and what is being done.
    running: HashMap<String, (u64, Sent)>,
    tries: u64,
    reports: HashMap<String, Report>,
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
    /// The stack changed after it was asked.
    pub changed: bool,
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
}

impl State {
    /// True when a request was on its way: its answer is not heard any more.
    pub(super) fn take_over(&mut self, old: Self) -> bool {
        let lost = !old.running.is_empty();
        let answered = old.reports.into_iter().map(|(page, mut report)| {
            report.after = 0;
            (page, report)
        });
        self.reports.extend(answered);
        for (page, (_, sent)) in old.running {
            let report = Report {
                sent,
                outcome: Outcome::Unsure,
                after: 0,
                now: None,
            };
            self.reports.insert(page, report);
        }
        lost
    }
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
    if !may.stack_actions {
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

    /// What is being done to the stack of the shown page.
    #[must_use]
    pub fn pull_stack_running(&self) -> Option<Act> {
        let key = self.shown_pull()?.key;
        self.pull_stack.running.get(&key).map(|(_, sent)| sent.act)
    }

    pub(super) fn pull_stack_busy(&self, page: &str) -> bool {
        self.pull_stack.running.contains_key(page)
    }

    #[must_use]
    pub fn pull_stack_report(&self) -> Option<&Report> {
        let key = self.shown_pull()?.key;
        self.pull_stack.reports.get(&key)
    }

    /// The person has looked at it.
    pub fn dismiss_stack_report(&mut self, page: &str) {
        self.pull_stack.reports.remove(page);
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
        let unsure = { self.pull_stack.reports.get(&shown.key) }
            .is_some_and(|report| report.outcome == Outcome::Unsure);
        if unsure {
            let words = "Look at the layers and dismiss the result before asking again.";
            return Some(Some(words.to_owned()));
        }
        let waits = !page.fresh
            || page.reading
            || page.merging
            || page.stack != Membership::Stacked
            || self.pull_stack_busy(&shown.key)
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
        let head = self.pull_page().and_then(|page| page.seen_head());
        self.pull_stack.question = Some(Question {
            act,
            number: drawn.number,
            stack: drawn.stack.clone(),
            method: drawn.method_of(act).to_owned(),
            head: head.map(str::to_owned),
            page: shown.key,
            changed: false,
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
        if current.stack != asked.stack
            || current.method != asked.method
            || current.head != asked.head
        {
            self.pull_stack.question = Some(Question {
                changed: true,
                shown: None,
                ..current
            });
            return;
        }
        self.drop_stack_question();
        self.pull_stack.tries += 1;
        let number = self.pull_stack.tries;
        let sent = Sent::new(&asked.stack, asked.act, asked.number);
        self.pull_stack
            .running
            .insert(shown.key.clone(), (number, sent));
        self.pull_stack.reports.remove(&shown.key);
        self.read_before_stack(shown, asked, number, now);
    }

    fn stack_try(&self, page: &str, number: u64) -> bool {
        let held = self.pull_stack.running.get(page);
        held.is_some_and(|(held, _)| *held == number)
    }

    /// The try ends with nothing sent.
    fn stack_unsent(&mut self, shown: &Shown, act: Act, words: &str) {
        self.pull_stack.running.remove(&shown.key);
        let title = pull_stack::failed_words(act);
        let which = shown.number;
        self.notify(Notice::error(title).text(format!("#{which}: {words} Nothing was sent.")));
    }

    /// The pull request and its stack, past what the server keeps.
    fn read_before_stack(&mut self, shown: Shown, asked: Question, number: u64, at: Millis) {
        let payload = json!({ "reference": shown.payload });
        let call = Call::change(pulls::INVALIDATE, payload).within(READ_WITHIN);
        self.call(call, move |main, answer| {
            if !main.stack_try(&shown.key, number) {
                return;
            }
            if let Err(refusal) = answer {
                return main.stack_unsent(&shown, asked.act, &refusal_words(&refusal));
            }
            let mut payload = shown.payload.clone();
            payload["allowStale"] = false.into();
            let call = Call::change(pulls::DETAIL, payload).within(READ_WITHIN);
            main.call(call, move |main, answer| {
                if !main.stack_try(&shown.key, number) {
                    return;
                }
                let read = answer
                    .map_err(|refusal| refusal_words(&refusal))
                    .and_then(|value| {
                        serde_json::from_value::<Detail>(value).map_err(|error| error.to_string())
                    });
                let detail = match read {
                    Ok(detail) => detail,
                    Err(words) => return main.stack_unsent(&shown, asked.act, &words),
                };
                let call = Call::change(pulls::STACK, shown.payload.clone()).within(READ_WITHIN);
                main.call(call, move |main, answer| {
                    if !main.stack_try(&shown.key, number) {
                        return;
                    }
                    match answer {
                        Ok(answer) => main.judge_stack(shown, asked, number, at, &detail, &answer),
                        Err(refusal) => {
                            main.stack_unsent(&shown, asked.act, &refusal_words(&refusal));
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
        if self.pressed_too_long_ago(at) {
            let words = "Reading it again took more than 15 seconds.";
            return self.stack_unsent(&shown, asked.act, words);
        }
        let stack = Stack::read(answer);
        let holds = |stack: &Stack| {
            offers(detail, asked.act)
                && held_back(stack, asked.act, asked.number).is_none()
                && detail.head_sha == asked.head
                && (asked.act == Act::Rebase
                    || detail.merge_methods().contains(&asked.method.as_str()))
        };
        if stack.as_ref() == Some(&asked.stack) && holds(&asked.stack) {
            return self.send_stack(shown, asked, number, at, &detail.provider);
        }
        self.pull_stack.running.remove(&shown.key);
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
                    changed: true,
                    shown: None,
                    ..asked
                });
            }
            None => {
                let words = "The pull request or its stack has changed. Look at it again.";
                self.stack_unsent(&shown, asked.act, words);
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
        let Some((_, sent)) = self.pull_stack.running.get(&shown.key) else {
            return;
        };
        let sent = sent.clone();
        let act = asked.act;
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
            if !main.stack_try(&shown.key, number) {
                return;
            }
            main.pull_stack.running.remove(&shown.key);
            let which = format!("#{}", shown.number);
            let outcome = match answer {
                Ok(_) => {
                    let (title, words) = pull_stack::done_words(act, shown.number, host);
                    let notice = Notice::success(title);
                    main.notify(notice.text(words.unwrap_or(which)));
                    Some(Outcome::Taken)
                }
                Err(refusal) => {
                    let words = refusal_words(&refusal);
                    let title = pull_stack::failed_words(act);
                    let under_way = pull_stack::may_be_under_way(&words);
                    let (notice, outcome) = if refusal.never_sent() {
                        let words = format!("{which}: {words} Nothing was sent.");
                        (Notice::error(title).text(words), None)
                    } else if under_way {
                        let notice = Notice::warning("It may still be done").text(words);
                        (notice, Some(Outcome::Unsure))
                    } else if pull_review::unsure(&refusal) {
                        let words = format!("{which}: look at the layers before trying again.");
                        let notice =
                            Notice::error("No answer came; it may have been done").text(words);
                        (notice, Some(Outcome::Unsure))
                    } else {
                        let why =
                            pull_review::readable_failure(&words, pull_stack::hint_words(act));
                        let notice = Notice::error(title).text(format!("{which}: {why}"));
                        (notice, Some(Outcome::Refused))
                    };
                    main.notify(notice);
                    outcome
                }
            };
            if let Some(outcome) = outcome {
                let report = Report {
                    sent,
                    outcome,
                    after: main.pull_reads(),
                    now: None,
                };
                main.pull_stack.reports.insert(shown.key.clone(), report);
            }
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
        let Some(answer) = answer else {
            return;
        };
        let stack = Stack::read(answer);
        if let Some(report) = self.pull_stack.reports.get_mut(page)
            && report.after < read
        {
            report.now = stack.clone();
        }
        match stack {
            Some(stack) => self.pull_stack.seen.insert(page.to_owned(), stack),
            None => self.pull_stack.seen.remove(page),
        };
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
