//! What a person does with a run: resumes a paused one, cancels one after saying so, and answers
//! the questions it asks.

use std::collections::{HashMap, HashSet};

use rune::TextEdit;
use serde_json::Value;
use talia_native_client::Call;
use talia_native_client::time::Millis;
use talia_native_client::workflows;
use talia_native_client::workflows::list::{self, Choice, Row};
use talia_native_client::workflows::{Question, Snapshot};

use super::{Scope, UNANSWERED, unanswered};
use crate::app::Main;
use crate::app::notices::Notice;
use crate::app::pages::Page;
use crate::steady::SHOWN_FOR;

#[derive(Default)]
pub struct State {
    /// Runs a resume or cancel is under way for.
    busy: HashSet<String>,
    /// The run whose cancelling is asked about: its id and title.
    cancelling: Option<(String, String)>,
    /// Why the last resume or cancel was not done, and for which run.
    problem: Option<(String, String)>,
    /// By question: the reason being written for it.
    pub reasons: HashMap<String, TextEdit>,
    /// The choice being sent.
    sending: HashMap<String, String>,
    /// Why an answer was not taken.
    refused: HashMap<String, String>,
    /// The questions answered here, as they were listed, with the choice; they keep their place
    /// under "Needs you".
    answered: HashMap<String, (Row, String)>,
    /// The choice picked but not yet sent.
    armed: Option<Armed>,
    /// Answers that got no answer: they may have been taken.
    unanswered: HashSet<String>,
    /// The picked question as it was last listed: closed somewhere else, it keeps its place.
    held: Option<Row>,
    /// The questions whose choices are on screen, and when each was asked.
    offered: Vec<(String, Millis)>,
    /// When a question that a person did not ask for came into place.
    fresh: HashMap<String, Millis>,
}

struct Armed {
    question: String,
    choice: String,
    require_reason: bool,
}

/// How far the answer of one question is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deciding<'a> {
    Open,
    /// A number picked this choice; Return sends it.
    Armed(&'a str),
    /// This choice needs a reason first.
    NeedsReason(&'a str),
    /// No answer came: it may have been taken.
    Unanswered,
    /// The question was closed somewhere else.
    Closed,
    /// Closed after an answer that got no reply, which may be what closed it.
    ClosedUnanswered,
    Sending(&'a str),
    Refused(&'a str),
    Answered(&'a str),
}

impl State {
    pub(super) fn answered_rows(&self) -> impl Iterator<Item = &Row> {
        let held = self.held.as_ref();
        (self.answered.values().map(|(row, _)| row))
            .chain(held.filter(|row| !self.answered.contains_key(&row.key)))
    }

    /// The page is left: what was only said on it is forgotten.
    pub(super) fn leave(&mut self) {
        self.cancelling = None;
        self.problem = None;
        self.refused.clear();
        self.answered.clear();
        self.armed = None;
        self.unanswered.clear();
        self.held = None;
    }

    /// Another list is shown: what was held in place in the last one is let go.
    pub(super) fn let_go(&mut self) {
        self.held = None;
    }

    /// A run may ask a question of the same name again: that one is open.
    pub(super) fn follow(&mut self, snapshot: &Snapshot) {
        self.answered.retain(|key, (row, _)| {
            let asked = row.ask.as_ref().map(|ask| ask.asked);
            (snapshot.questions.iter())
                .all(|question| question.key() != *key || Some(question.asked) == asked)
        });
    }

    fn is_open(&self, key: &str) -> bool {
        !self.answered.contains_key(key)
    }
}

impl Main {
    #[must_use]
    pub fn run_is_busy(&self, run_id: &str) -> bool {
        self.workflows.doing.busy.contains(run_id)
    }

    /// Why the last resume or cancel of this run was not done.
    #[must_use]
    pub fn run_problem(&self, run_id: &str) -> Option<&str> {
        let (run, problem) = self.workflows.doing.problem.as_ref()?;
        (run == run_id).then_some(problem.as_str())
    }

    pub fn resume_run(&mut self, run_id: &str) {
        self.change_run(
            run_id,
            workflows::RESUME,
            workflows::run(run_id),
            "Could not resume the run",
        );
    }

    /// Asks before a run is cancelled.
    pub fn ask_cancel_run(&mut self, run_id: &str, title: &str) {
        if !self.run_is_busy(run_id) {
            self.workflows.doing.cancelling = Some((run_id.to_owned(), title.to_owned()));
        }
    }

    /// The id and title of the run whose cancelling is asked about, while the page is in front.
    #[must_use]
    pub fn cancelling_run(&self) -> Option<(&str, &str)> {
        if self.page() != Some(Page::Workflows) {
            return None;
        }
        let (run, title) = self.workflows.doing.cancelling.as_ref()?;
        Some((run, title))
    }

    pub fn answer_cancel_run(&mut self, yes: bool) {
        let Some((run_id, _)) = self.workflows.doing.cancelling.take() else {
            return;
        };
        if yes {
            self.change_run(
                &run_id,
                workflows::CANCEL,
                workflows::run(&run_id),
                "Could not cancel the run",
            );
        }
    }

    fn change_run(
        &mut self,
        run_id: &str,
        method: &'static str,
        payload: Value,
        failed: &'static str,
    ) {
        if !self.workflows.doing.busy.insert(run_id.to_owned()) {
            return;
        }
        self.workflows.doing.problem = None;
        let run_id = run_id.to_owned();
        self.call(Call::change(method, payload), move |main, answer| {
            main.workflows.doing.busy.remove(&run_id);
            match answer {
                // What changed comes over the stream.
                Ok(_) => main.read_run(),
                Err(refusal) => {
                    let (title, problem) = if unanswered(&refusal) {
                        main.read_run();
                        (format!("No answer about {run_id}"), UNANSWERED.to_owned())
                    } else {
                        (
                            format!("{failed} {run_id}"),
                            format!("{failed}: {}", refusal.text),
                        )
                    };
                    if !main.run_in_view(&run_id) {
                        main.notify(Notice::error(title).text(problem.clone()));
                    }
                    main.workflows.doing.problem = Some((run_id, problem));
                }
            }
        });
    }

    /// The held question is no longer among the open ones.
    fn closed_elsewhere(&self, key: &str) -> bool {
        self.workflows_scope() == Scope::NeedsYou
            && (self.workflows.doing.held.as_ref()).is_some_and(|row| row.key == key)
            && (self.workflows())
                .is_some_and(|all| all.questions.iter().all(|question| question.key() != key))
    }

    /// Holds the place of the picked question, if a question is what is picked.
    pub(super) fn hold_question(&mut self) {
        let held = (self.workflows_scope() == Scope::NeedsYou)
            .then(|| self.picked_workflow_row())
            .flatten()
            .filter(|row| row.ask.as_ref().is_some_and(|ask| ask.key() == row.key));
        self.workflows.doing.held = held;
    }

    /// Takes note of the questions whose choices are on screen now. One that the person did not
    /// ask for is not answered at once.
    pub(super) fn offer_questions(&mut self, unasked: bool) {
        let asks = |ask: &Question| (ask.key(), ask.asked);
        let picked = self.picked_workflow_row().and_then(|row| row.ask);
        let offered: Vec<_> = match picked {
            Some(ask) if !self.workflow_run_open() => vec![asks(&ask)],
            _ => {
                let shown = self.shown_workflow_run().unwrap_or_default();
                (self.workflows().into_iter())
                    .flat_map(|all| &all.questions)
                    .filter(|ask| ask.run_id == shown)
                    .map(|ask| asks(ask))
                    .collect()
            }
        };
        if unasked {
            let now = self.time_noted();
            let doing = &mut self.workflows.doing;
            for one in &offered {
                if !doing.offered.contains(one) {
                    doing.fresh.insert(one.0.clone(), now);
                    doing.armed = None;
                }
            }
        }
        self.workflows.doing.offered = offered;
    }

    /// The question takes no choice yet, or none any more.
    fn takes_no_choice(&self, key: &str) -> bool {
        let doing = &self.workflows.doing;
        let now = self.time_noted();
        doing.sending.contains_key(key)
            || doing.answered.contains_key(key)
            || self.closed_elsewhere(key)
            // No choice is taken this soon after a question came into place by itself: a press
            // meant for what was there before is not an answer to it.
            || (doing.fresh.get(key)).is_some_and(|since| (0..SHOWN_FOR).contains(&(now - since)))
    }

    #[must_use]
    pub fn deciding(&self, key: &str) -> Deciding<'_> {
        let doing = &self.workflows.doing;
        if let Some((_, choice)) = doing.answered.get(key) {
            Deciding::Answered(choice)
        } else if let Some(choice) = doing.sending.get(key) {
            Deciding::Sending(choice)
        } else if self.closed_elsewhere(key) {
            if doing.unanswered.contains(key) {
                Deciding::ClosedUnanswered
            } else {
                Deciding::Closed
            }
        } else if doing.unanswered.contains(key) {
            Deciding::Unanswered
        } else if let Some(problem) = doing.refused.get(key) {
            Deciding::Refused(problem)
        } else if let Some(armed) = &doing.armed
            && armed.question == key
        {
            let written =
                (doing.reasons.get(key)).is_some_and(|field| !field.text.trim().is_empty());
            if armed.require_reason && !written {
                Deciding::NeedsReason(&armed.choice)
            } else {
                Deciding::Armed(&armed.choice)
            }
        } else {
            Deciding::Open
        }
    }

    /// Takes back a choice that waits for its reason.
    pub fn disarm(&mut self) {
        self.workflows.doing.armed = None;
    }

    /// The reason a person has written for a question.
    #[must_use]
    pub fn reason(&self, key: &str) -> Option<&TextEdit> {
        self.workflows.doing.reasons.get(key)
    }

    pub(crate) fn reason_mut(&mut self, key: &str) -> &mut TextEdit {
        let reasons = &mut self.workflows.doing.reasons;
        reasons
            .entry(key.to_owned())
            .or_insert_with(|| TextEdit::new(""))
    }

    /// Opens the reason of a question, to be written.
    pub fn add_reason(&mut self, key: &str) {
        self.reason_mut(key);
    }

    /// Picks a choice without sending it, so that a stray key never answers.
    pub fn arm_choice(&mut self, question: &Question, choice: &Choice) {
        let key = question.key();
        if self.takes_no_choice(&key) {
            return;
        }
        let doing = &mut self.workflows.doing;
        doing.refused.remove(&key);
        doing.unanswered.remove(&key);
        doing.armed = Some(Armed {
            question: key,
            choice: choice.value.clone(),
            require_reason: choice.require_reason,
        });
    }

    /// Return: sends the choice picked for this question.
    pub fn send_armed(&mut self, question: &Question) {
        let key = question.key();
        let Some(armed) =
            (self.workflows.doing.armed.as_ref()).filter(|armed| armed.question == key)
        else {
            return;
        };
        let choice =
            (list::asked(question).choices.into_iter()).find(|choice| choice.value == armed.choice);
        if let Some(choice) = choice {
            self.answer_workflow_question(question, &choice);
        }
    }

    /// Answers a question with one of its choices. One that needs a reason waits for it.
    pub fn answer_workflow_question(&mut self, question: &Question, choice: &Choice) {
        let key = question.key();
        if self.takes_no_choice(&key) {
            return;
        }
        let doing = &mut self.workflows.doing;
        let reason = doing
            .reasons
            .get(&key)
            .map(|field| field.text.trim().to_owned())
            .unwrap_or_default();
        doing.refused.remove(&key);
        doing.unanswered.remove(&key);
        if choice.require_reason && reason.is_empty() {
            self.arm_choice(question, choice);
            return;
        }
        // What was picked and written stays for when it can be sent.
        if self.no_answer_now().is_some() {
            self.say_no_answer();
            return;
        }
        let doing = &mut self.workflows.doing;
        doing.armed = None;
        doing.sending.insert(key.clone(), choice.value.clone());
        let payload = workflows::answer(&question.run_id, &question.name, &choice.value, &reason);
        let chosen = choice.value.clone();
        // As it is listed, before the server drops it from the list.
        let row = self.workflow_question_row(&key);
        let (name, run) = (question.name.clone(), question.run_id.clone());
        self.call(
            Call::change(workflows::ANSWER, payload),
            move |main, answer| {
                main.workflows.doing.sending.remove(&key);
                match answer {
                    Ok(_) => {
                        main.workflows.doing.reasons.remove(&key);
                        if let Some(row) = row {
                            main.workflows
                                .doing
                                .answered
                                .insert(key.clone(), (row, chosen));
                        }
                        main.move_on(&key);
                        main.read_run();
                    }
                    Err(refusal) => {
                        let in_view = main.run_in_view(&run);
                        let why = if unanswered(&refusal) {
                            main.workflows.doing.unanswered.insert(key);
                            main.read_run();
                            UNANSWERED.to_owned()
                        } else {
                            main.workflows
                                .doing
                                .refused
                                .insert(key, refusal.text.clone());
                            refusal.text
                        };
                        if !in_view {
                            let title = format!("The answer to {name} may not have been taken");
                            main.notify(Notice::error(title).text(why));
                        }
                    }
                }
            },
        );
    }

    /// The run is the one in front of the user.
    fn run_in_view(&self, run_id: &str) -> bool {
        self.shows_page(Page::Workflows)
            && !self.definitions_shown()
            && self.shown_workflow_run().as_deref() == Some(run_id)
    }

    /// Under "Needs you", which is worked through, the next open question after an answered one.
    fn move_on(&mut self, from: &str) {
        if self.workflows_scope() != Scope::NeedsYou
            || self
                .picked_workflow_row()
                .is_none_or(|picked| picked.key != from)
        {
            return;
        }
        let rows = self.question_queue("");
        let doing = &self.workflows.doing;
        let at = rows.iter().position(|row| row.key == from);
        let open = |row: &&Row| row.key != from && doing.is_open(&row.key);
        let next = at.and_then(|at| {
            rows[at + 1..]
                .iter()
                .find(open)
                .or_else(|| rows[..at].iter().rev().find(open))
        });
        if let Some(next) = next {
            let (key, run) = (next.key.clone(), next.run_id.clone());
            self.pick_workflow_row(&key, &run);
            // The person pressed for the last one, not for this.
            let now = self.time_noted();
            self.workflows.doing.fresh.insert(key, now);
        }
    }
}
