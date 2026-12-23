//! The values that are taken out of a record wherever they are, also where
//! nothing names them: a tool that prints one. Keys are never replaced, so a
//! record keeps its shape.

use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;
use serde_json::Value;

use crate::redact::{REMOVED, distinct, secrets};

/// Of the values that only records named; the oldest go.
const MAX_LEARNT: usize = 2_000;
/// What one record may add to them, so that it cannot push the others out.
const MAX_PER_RECORD: usize = 64;

/// A secret as a string may hold it: as it is, and as JSON writes it once and
/// twice in a string. Each with how it looks in the record that is written out.
type Forms = Vec<(String, String)>;

/// Stands for a known value while the patterns run. It looks like one, so that
/// a pattern takes what is around it too: the password in `user:password@`,
/// when the user's name is known.
pub(crate) const MARK: &str = "known0value0taken0out";

fn escaped(text: &str) -> String {
    let quoted = talia_json::stringify(&Value::String(text.to_owned()));
    quoted[1..quoted.len() - 1].to_owned()
}

fn forms(secret: &str) -> Forms {
    let once = escaped(secret);
    let twice = escaped(&once);
    let mut forms = vec![secret.to_owned(), once, twice];
    forms.dedup();
    let written = |form: String| {
        let written = escaped(&form);
        (form, written)
    };
    forms.into_iter().map(written).collect()
}

#[derive(Default)]
pub(crate) struct Known {
    /// Of the environment, the settings and what is secret for certain: these
    /// stay.
    given: HashMap<String, Forms>,
    /// Named by records, the oldest first.
    learnt: IndexMap<String, Forms>,
    /// The questions whose answers are secret.
    questions: HashSet<String>,
}

/// What a record has for [`Known`], found before any lock is taken.
#[derive(Default)]
pub(crate) struct Heard {
    given: Vec<String>,
    learnt: Vec<String>,
    questions: Vec<String>,
    /// Those that are marked as not secret: an id may come again.
    open_questions: Vec<String>,
}

impl Heard {
    /// Of the environment or the settings: `value` names what is secret.
    pub(crate) fn given(value: &Value) -> Self {
        Self {
            given: secrets(value),
            ..Self::default()
        }
    }

    /// Of a record, which names less surely.
    pub(crate) fn record(record: &Value) -> Self {
        let mut learnt = secrets(record);
        learnt.retain(|secret| distinct(secret));
        let mut heard = Self {
            learnt,
            ..Self::default()
        };
        heard.marked_questions(record);
        heard
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.given.is_empty()
            && self.learnt.is_empty()
            && self.questions.is_empty()
            && self.open_questions.is_empty()
    }

    /// The ids of the questions that Codex marks `isSecret`, true or false.
    fn marked_questions(&mut self, value: &Value) {
        match value {
            Value::Array(items) => items.iter().for_each(|item| self.marked_questions(item)),
            Value::Object(map) => {
                for (key, nested) in map {
                    if let Some(questions) = nested.as_array().filter(|_| key == "questions") {
                        for (index, question) in questions.iter().enumerate() {
                            let into = match question["isSecret"].as_bool() {
                                Some(true) => &mut self.questions,
                                Some(false) => &mut self.open_questions,
                                None => continue,
                            };
                            match question["id"].as_str() {
                                Some(id) => into.extend([id.to_owned(), id.trim().to_owned()]),
                                // As the server names one that has no name.
                                None => into.push(format!("question-{}", index + 1)),
                            }
                        }
                    }
                    self.marked_questions(nested);
                }
            }
            _ => {}
        }
    }
}

fn strings(value: &Value, into: &mut Vec<String>) {
    match value {
        Value::String(text) => into.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| strings(item, into)),
        Value::Object(map) => map.values().for_each(|nested| strings(nested, into)),
        _ => {}
    }
}

fn without(value: &Value, found: &[&str], mark: &str) -> Value {
    match value {
        Value::String(text) => {
            let mut text = text.clone();
            for secret in found {
                if text.contains(secret) {
                    text = text.replace(secret, mark);
                }
            }
            text.into()
        }
        Value::Array(items) => items
            .iter()
            .map(|item| without(item, found, mark))
            .collect(),
        Value::Object(map) => {
            let cleaned = map
                .iter()
                .map(|(key, nested)| (key.clone(), without(nested, found, mark)));
            Value::Object(cleaned.collect())
        }
        _ => value.clone(),
    }
}

impl Known {
    pub(crate) fn add(&mut self, heard: Heard) {
        for question in heard.open_questions {
            self.questions.remove(&question);
        }
        self.questions.extend(heard.questions);
        for secret in heard.given {
            self.give(secret);
        }
        self.learn(heard.learnt, MAX_PER_RECORD);
    }

    fn learn(&mut self, secrets: Vec<String>, most: usize) {
        let new: Vec<String> = secrets
            .into_iter()
            .filter(|it| !self.given.contains_key(it) && !self.learnt.contains_key(it))
            .take(most)
            .collect();
        for secret in new {
            let forms = forms(&secret);
            self.learnt.insert(secret, forms);
        }
        let over = self.learnt.len().saturating_sub(MAX_LEARNT);
        self.learnt.drain(..over);
    }

    fn give(&mut self, secret: String) {
        self.learnt.shift_remove(&secret);
        self.given
            .entry(secret)
            .or_insert_with_key(|secret| forms(secret));
    }

    /// All that `other` heard.
    pub(crate) fn adopt(&mut self, other: Self) {
        self.questions.extend(other.questions);
        for secret in other.given.into_keys() {
            self.give(secret);
        }
        self.learn(other.learnt.into_keys().collect(), MAX_LEARNT);
    }

    /// What answers a secret question in `record`.
    pub(crate) fn answered(&self, record: &Value) -> Vec<String> {
        if self.questions.is_empty() {
            return Vec::new();
        }
        self.remove_answers(&mut record.clone())
    }

    /// Takes each of `answers` out wherever it turns up from now on; what is
    /// too short to be looked for goes only where it answers.
    pub(crate) fn keep(&mut self, answers: Vec<String>) {
        for answer in answers {
            for secret in secrets(&serde_json::json!({ "secret": answer })) {
                self.give(secret);
            }
        }
    }

    /// Takes the answers to the secret questions out of `answers`, and says
    /// what they were.
    pub(crate) fn remove_answers(&self, value: &mut Value) -> Vec<String> {
        let mut taken = Vec::new();
        if !self.questions.is_empty() {
            self.answers_in(value, &mut taken);
        }
        taken
    }

    fn answers_in(&self, value: &mut Value, taken: &mut Vec<String>) {
        match value {
            Value::Array(items) => {
                for item in items {
                    self.answers_in(item, taken);
                }
            }
            Value::Object(map) => {
                for (key, nested) in map {
                    if let Some(answers) = nested.as_object_mut().filter(|_| key == "answers") {
                        for (question, answer) in answers {
                            if self.questions.contains(question) {
                                strings(answer, taken);
                                *answer = REMOVED.into();
                            }
                        }
                    }
                    self.answers_in(nested, taken);
                }
            }
            _ => {}
        }
    }

    /// `record` with `mark` in the place of what is known.
    pub(crate) fn remove<'a>(&self, record: &'a Value, mark: &str) -> Cow<'a, Value> {
        let written = talia_json::stringify(record);
        let mut found: Vec<&str> = self
            .given
            .values()
            .chain(self.learnt.values())
            .flatten()
            .filter(|(_, shown)| written.contains(shown.as_str()))
            .map(|(form, _)| form.as_str())
            .collect();
        if found.is_empty() {
            return Cow::Borrowed(record);
        }
        // One that holds another goes first.
        found.sort_by_key(|secret| Reverse(secret.len()));
        Cow::Owned(without(record, &found, mark))
    }
}
