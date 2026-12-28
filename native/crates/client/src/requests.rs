//! What the agent waits for: approvals and questions, the words the web app has for them, and its
//! rules for answering (upstream's `client-runtime/state/pendingUserInput.ts` and the approval card).

use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::time::Millis;
use crate::wire::{ApprovalOption, Choice, Question};

/// How a request can still be answered.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Reply {
    /// The agent is waiting.
    #[default]
    Live,
    /// And takes a text with a refusal.
    LiveFeedback,
    /// An answer also reaches the agent after its turn.
    Message,
    /// The process that asked is gone.
    Lost,
}

/// Where the request of an approval or a question stands.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Waiting {
    pub pending: bool,
    pub reply: Reply,
    pub since: Option<Millis>,
    pub decision: Option<Decision>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    Accept,
    AcceptForSession,
    AcceptAlways,
    Decline,
    Cancel,
}

impl Decision {
    #[must_use]
    pub fn read(wire: &str) -> Option<Self> {
        Some(match wire {
            "accept" => Self::Accept,
            "acceptForSession" => Self::AcceptForSession,
            "acceptAlways" => Self::AcceptAlways,
            "decline" => Self::Decline,
            "cancel" => Self::Cancel,
            _ => return None,
        })
    }

    #[must_use]
    pub fn wire(self) -> &'static str {
        match self {
            Self::Accept => "accept",
            Self::AcceptForSession => "acceptForSession",
            Self::AcceptAlways => "acceptAlways",
            Self::Decline => "decline",
            Self::Cancel => "cancel",
        }
    }
}

/// A file that an approval is about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct File {
    /// The item of the change, to ask for its diff with.
    pub item: String,
    pub path: String,
    pub operation: String,
    pub added: Option<i64>,
    pub removed: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Approval {
    pub request: String,
    /// `command`, `file-change`, `file-read`, `permission` or `mcp-elicitation`.
    pub what: String,
    pub prompt: String,
    pub reason: String,
    pub app: String,
    /// Why it asks where nothing is to be asked, if it says: `ask_rule` or `safety_check`.
    pub still_asks: Option<String>,
    /// What the provider offers, if it says.
    pub options: Option<Vec<ApprovalOption>>,
    pub files: Vec<File>,
    pub waiting: Waiting,
}

/// A button of an approval card.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choose {
    pub decision: Decision,
    pub label: String,
    pub warning: Option<String>,
}

/// The buttons of an approval card, as the web app sorts them.
#[derive(Clone, Debug, Default)]
pub struct Buttons {
    /// In the menu beside the two.
    pub more: Vec<Choose>,
    pub decline: Option<Choose>,
    pub primary: Option<Choose>,
}

impl Approval {
    /// The head of the card.
    #[must_use]
    pub fn title(&self) -> &'static str {
        match self.what.as_str() {
            "command" => "Command approval",
            "file-change" => "File change approval",
            "file-read" => "File read approval",
            "mcp-elicitation" => "App access approval",
            _ => "App permission approval",
        }
    }

    /// What the text in the card is.
    #[must_use]
    pub fn detail_label(&self) -> &'static str {
        match self.what.as_str() {
            "command" => "Command",
            "file-change" => "File change",
            "file-read" => "File to read",
            "mcp-elicitation" => "App access request",
            _ => "Permission request",
        }
    }

    /// Why it is asked under full access, which asks nothing (refurnish's
    /// `fullAccessOverrideExplanation`).
    #[must_use]
    pub fn why(&self) -> Option<&'static str> {
        Some(match self.still_asks.as_deref()? {
            "ask_rule" => {
                "Full access skips approvals, but an ask rule in the agent's own settings matches \
                 this action, so it still asks. Remove or narrow that rule to stop these prompts."
            }
            _ => {
                "Full access skips approvals, but the agent still stops for a few safety checks of \
                 its own that no setting can skip, such as a delete whose path it can't verify. \
                 These can't be turned off from here, so check the request and approve it if it's \
                 what you expect."
            }
        })
    }

    #[must_use]
    pub fn buttons(&self) -> Buttons {
        let choose = |decision, label: &str, warning: Option<&String>| Choose {
            decision,
            label: label.to_owned(),
            warning: warning.cloned(),
        };
        let defaults = || {
            [
                (Decision::Cancel, "Cancel"),
                (Decision::Decline, "Deny"),
                (Decision::AcceptForSession, "Always allow this session"),
                (Decision::Accept, "Allow"),
            ]
            .map(|(decision, label)| choose(decision, label, None))
            .to_vec()
        };
        let offered = self.options.as_ref().map_or_else(defaults, |options| {
            options
                .iter()
                .filter_map(|option| {
                    let decision = Decision::read(&option.decision)?;
                    let label = if option.scope.as_deref() == Some("project") {
                        "Always allow in this project"
                    } else {
                        &option.label
                    };
                    Some(choose(decision, label, option.warning.as_ref()))
                })
                .collect()
        });
        let find = |decision| offered.iter().find(|one| one.decision == decision);
        let accept = find(Decision::Accept);
        let primary = accept
            .or_else(|| find(Decision::AcceptForSession))
            .or_else(|| find(Decision::AcceptAlways));
        let decline = find(Decision::Decline);
        let more = offered.iter().filter(|one| {
            let shown = [decline, primary];
            !shown.into_iter().flatten().any(|it| it == *one)
                && primary.is_none_or(|primary| primary.decision != one.decision)
        });
        // The card's own words for the two ordinary ones.
        let renamed = |one: Option<&Choose>, from: &str, to: &str| {
            one.cloned().map(|mut one| {
                if self.options.is_none() || one.label == from {
                    to.clone_into(&mut one.label);
                }
                one
            })
        };
        Buttons {
            more: more.cloned().collect(),
            decline: renamed(decline, "Deny", "Decline"),
            primary: renamed(primary, "Allow", "Approve"),
        }
    }
}

/// The word in front of an approval that was answered, and whether it was let through.
#[must_use]
pub fn verdict(decision: Option<Decision>, completed: bool) -> (&'static str, bool) {
    match decision {
        Some(Decision::AcceptForSession) => ("Approved for session", true),
        Some(Decision::AcceptAlways) => ("Always approved", true),
        Some(Decision::Accept) => ("Approved", true),
        Some(Decision::Decline) => ("Declined", false),
        Some(Decision::Cancel) => ("Cancelled", false),
        None if completed => ("Approved", true),
        None => ("Declined", false),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Asked {
    pub request: String,
    pub questions: Vec<Question>,
    /// The answer reaches the agent as a message, so the question can be dismissed.
    pub message: bool,
    /// Each question and what was said to it, once it was answered.
    pub given: Vec<(String, String)>,
    /// The pictures and files of the answers, as the server stores them.
    pub files: Vec<Value>,
    pub waiting: Waiting,
}

/// What has been chosen and typed for one question.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    pub selected: Vec<String>,
    pub custom: String,
}

/// What is answered for a choice.
#[must_use]
pub fn value_of(choice: &Choice) -> &str {
    choice
        .value
        .as_deref()
        .unwrap_or_else(|| choice.label.trim())
}

fn takes_custom(question: &Question) -> bool {
    question.allow_custom_answer != Some(false)
}

/// The text that stands for the answer, if one was typed.
fn custom<'a>(question: &Question, answer: &'a Answer) -> Option<&'a str> {
    if !takes_custom(question) {
        return None;
    }
    if question.initial_answer.is_some() {
        return Some(&answer.custom);
    }
    let text = answer.custom.trim();
    (!text.is_empty()).then_some(text)
}

/// The chosen ones that are among the choices, each once.
fn chosen<'a>(question: &Question, answer: &'a Answer) -> Vec<&'a str> {
    let offered = |value: &str| question.options.iter().any(|one| value_of(one) == value);
    let mut chosen: Vec<&str> = Vec::new();
    for value in &answer.selected {
        if offered(value) && !chosen.contains(&value.as_str()) {
            chosen.push(value);
        }
    }
    chosen
}

/// The answer to send for one question, or none while it has none.
#[must_use]
pub fn answer_of(question: &Question, answer: &Answer) -> Option<Value> {
    answer_with(question, answer, false)
}

/// [`answer_of`], when pictures or files may stand beside the answer: alone they are one too, with
/// no words.
#[must_use]
pub fn answer_with(question: &Question, answer: &Answer, attached: bool) -> Option<Value> {
    let multiple = question.multi_select == Some(true);
    // A typed text cannot stand for a number of choices that is asked for.
    let choices_required =
        multiple && question.required == Some(true) && question.min_selections.is_some();
    let typed = custom(question, answer);
    if let Some(typed) = typed
        && !typed.is_empty()
        && !choices_required
    {
        return Some(typed.into());
    }
    if question.required == Some(false) && question.options.is_empty() {
        return Some("".into());
    }
    let chosen = chosen(question, answer);
    let alone = (attached && takes_custom(question)).then_some("");
    let typed = typed.or(alone).map(Value::from);
    if multiple {
        // To choose nothing is an answer, unless one is asked for.
        if chosen.is_empty() {
            if choices_required {
                return None;
            }
            let none = || (question.required != Some(true)).then(|| Value::Array(Vec::new()));
            return typed.or_else(none);
        }
        let enough = chosen.len() >= question.min_selections.unwrap_or(1);
        return enough.then(|| chosen.into());
    }
    chosen.first().map(|one| (*one).into()).or(typed)
}

#[must_use]
pub fn is_selected(question: &Question, answer: &Answer, value: &str) -> bool {
    let typed = takes_custom(question) && !answer.custom.trim().is_empty();
    !typed && chosen(question, answer).contains(&value)
}

/// A click on a choice.
pub fn toggle(question: &Question, answer: &mut Answer, value: &str) {
    if !question.options.iter().any(|one| value_of(one) == value) {
        return;
    }
    let mut selected: Vec<String> = chosen(question, answer)
        .into_iter()
        .map(str::to_owned)
        .collect();
    if question.multi_select != Some(true) {
        selected = vec![value.to_owned()];
    } else if let Some(at) = selected.iter().position(|one| one == value) {
        selected.remove(at);
    } else {
        selected.push(value.to_owned());
    }
    *answer = Answer {
        selected,
        custom: String::new(),
    };
}

/// What is typed into the field while the question is asked.
pub fn type_custom(question: &Question, answer: &mut Answer, text: &str) {
    if !takes_custom(question) {
        return;
    }
    text.clone_into(&mut answer.custom);
    if question.initial_answer.is_some() || !text.trim().is_empty() {
        answer.selected.clear();
    }
}

/// The answers of all questions, or none while one of them is missing.
#[must_use]
#[expect(clippy::implicit_hasher, reason = "the app has one map")]
pub fn answers(
    questions: &[Question],
    drafts: &HashMap<String, Answer>,
) -> Option<Map<String, Value>> {
    answers_with(questions, drafts, |_| false)
}

/// [`answers`], when pictures or files stand beside those of the questions that `attached` names.
#[must_use]
#[expect(clippy::implicit_hasher, reason = "the app has one map")]
pub fn answers_with(
    questions: &[Question],
    drafts: &HashMap<String, Answer>,
    attached: impl Fn(&str) -> bool,
) -> Option<Map<String, Value>> {
    let empty = Answer::default();
    let mut answers = Map::new();
    for question in questions {
        let draft = drafts.get(&question.id).unwrap_or(&empty);
        match answer_with(question, draft, attached(&question.id)) {
            Some(answer) => {
                answers.insert(question.id.clone(), answer);
            }
            None if question.required == Some(false) => {}
            None => return None,
        }
    }
    Some(answers)
}

/// The line under the choices.
#[must_use]
pub fn hint(question: &Question, answer: &Answer) -> &'static str {
    if answer_of(question, answer).is_some() {
        "Your answer is ready to submit."
    } else if question.multi_select == Some(true) {
        "Select one or more options."
    } else {
        "Select one option."
    }
}

/// The files of all answers of a `questionAnswer`.
pub(crate) fn files(payload: &Value) -> Vec<Value> {
    let by_question = payload["attachmentsByQuestionId"].as_object();
    let all = by_question.into_iter().flat_map(serde_json::Map::values);
    all.filter_map(Value::as_array).flatten().cloned().collect()
}

/// An answer without the lines that tell the agent where the server keeps its files
/// (`appendUserInputAttachmentPaths`): those stand under it by themselves.
fn without_paths(answer: String, files: &[Value]) -> String {
    let starts: Vec<String> = (files.iter())
        .filter_map(|file| {
            let kind = file["type"].as_str()?;
            Some(format!("Attached {kind} {}: \"", file["name"]))
        })
        .collect();
    if starts.is_empty() {
        return answer;
    }
    let tells = |line: &str| starts.iter().any(|start| line.starts_with(start.as_str()));
    let kept: Vec<&str> = answer.lines().filter(|line| !tells(line)).collect();
    kept.join("\n").trim().to_owned()
}

/// `question: answer` for each question of a `questionAnswer`.
pub(crate) fn given(questions: &[Question], payload: &Value) -> Vec<(String, String)> {
    let Some(answers) = payload["answers"].as_object() else {
        return Vec::new();
    };
    let said = |question: Option<&Question>, value: &Value| {
        let label = |value: &str| {
            let choice = question
                .iter()
                .flat_map(|question| &question.options)
                .find(|one| value_of(one) == value);
            choice.map_or_else(|| value.to_owned(), |choice| choice.label.clone())
        };
        match value {
            Value::Array(values) if values.is_empty() => "None selected".to_owned(),
            Value::Array(values) => values
                .iter()
                .filter_map(Value::as_str)
                .map(label)
                .collect::<Vec<_>>()
                .join(", "),
            value => value.as_str().map(label).unwrap_or_default(),
        }
    };
    let files = |id: &str| payload["attachmentsByQuestionId"][id].as_array();
    answers
        .iter()
        .map(|(id, value)| {
            let question = questions.iter().find(|question| question.id == *id);
            let asked = payload["questionTextById"][id].as_str();
            let asked = asked.or_else(|| question.map(|question| question.question.as_str()));
            let said = without_paths(said(question, value), files(id).map_or(&[], Vec::as_slice));
            (asked.unwrap_or_default().to_owned(), said)
        })
        .collect()
}

#[cfg(test)]
mod tests;
