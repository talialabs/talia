//! The questions of the agents that write their forms their own way
//! (`droidAcp.ts`, `ompAcp.ts`, `opencodeAcp.ts`). A form that is not wholly
//! one of theirs is read as any other.

use std::collections::HashSet;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};
use talia_acp::flavor::Form;
use talia_acp::js::Object;
use talia_prims::js::trim;

use crate::settings::Instance;

/// The form of an elicitation, if the agent has a way of its own and the form
/// is of it.
pub fn native(instance: &Instance, params: &Object) -> Option<Form> {
    if params.get("mode").and_then(Value::as_str) != Some("form") {
        return None;
    }
    let schema = params.get("requestedSchema")?.as_object()?;
    let properties = schema.get("properties")?.as_object()?;
    if instance.is_droid() {
        droid(properties, schema.get("required")?)
    } else if instance.is_omp() {
        omp(properties)
    } else if instance.is_opencode() {
        opencode(properties)
    } else {
        None
    }
}

fn text<'a>(field: &'a Value, key: &str) -> Option<&'a str> {
    field.get(key)?.as_str()
}

/// What passes for a `TrimmedNonEmptyString` here: text that is not blank, as
/// it is (upstream only checks it, and trims nothing).
fn named<'a>(field: &'a Value, key: &str) -> Option<&'a str> {
    text(field, key).filter(|it| !trim(it).is_empty())
}

fn is_string_field(field: Option<&Value>) -> bool {
    field.is_some_and(|field| field["type"] == "string")
}

/// A `description` that may be left out, and is text where it is not.
fn description(field: &Value) -> Option<Option<&str>> {
    match field.get("description") {
        None => Some(None),
        Some(value) => value.as_str().map(Some),
    }
}

fn option(label: &str, description: &str, value: &str) -> Value {
    json!({"label": label, "description": description, "value": value})
}

/// `id` is `prefix` and a number.
fn numbered(id: &str, prefix: &str) -> Option<bool> {
    let digits = id.strip_prefix(prefix)?;
    let all = !digits.is_empty() && digits.bytes().all(|it| it.is_ascii_digit());
    all.then(|| !digits.starts_with('0'))
}

fn has_value(question: &Value, value: &str) -> bool {
    let options = question["options"].as_array();
    options.is_some_and(|all| all.iter().any(|it| it["value"] == value))
}

fn label_of<'a>(question: &'a Value, value: &str) -> Option<&'a str> {
    let options = question["options"].as_array()?;
    let found = options.iter().find(|it| it["value"] == value)?;
    found["label"].as_str()
}

/// An answer the server put a note of attached files after.
fn attached(answer: &str) -> Option<(&str, &str)> {
    static NOTE: LazyLock<Option<Regex>> = LazyLock::new(|| {
        Regex::new(r#"^\n\nAttached (?:image|file) "(?:\\.|[^"\\\r\n])*": ""#).ok()
    });
    let (before, note) = answer.split_at(answer.find("\n\n")?);
    let note_of_files = NOTE.as_ref()?.is_match(note);
    note_of_files.then_some((before, note))
}

fn id_of(question: &Value) -> &str {
    question["id"].as_str().unwrap_or("")
}

fn cancel() -> Value {
    json!({"action": "cancel"})
}

fn accept(content: Object) -> Value {
    json!({"action": "accept", "content": content})
}

fn form(
    questions: Vec<Value>,
    content: impl Fn(&[Value], &Object) -> Value + Send + 'static,
) -> Form {
    let asked = questions.clone();
    let respond = move |answers: Option<&Object>| match answers {
        Some(answers) => content(&asked, answers),
        None => cancel(),
    };
    Form {
        questions,
        respond: Box::new(respond),
    }
}

/// Droid pairs each choice `question_<n>` with a text field `…_other`.
fn droid(properties: &Object, required: &Value) -> Option<Form> {
    let required = required.as_array()?;
    let required: Option<HashSet<&str>> = required.iter().map(Value::as_str).collect();
    let required = required?;
    let mut questions = Vec::new();
    for (id, field) in properties {
        if numbered(id, "question_") != Some(true) {
            continue;
        }
        if !is_string_field(properties.get(&format!("{id}_other"))) || field["type"] != "string" {
            return None;
        }
        let (title, asked) = (named(field, "title")?, named(field, "description")?);
        let mut options = Vec::new();
        let mut other = false;
        for choice in field.get("oneOf")?.as_array()? {
            let value = text(choice, "const")?;
            let label = named(choice, "title")?;
            if value == "other" {
                other = true;
            } else if numbered(value, "option_").is_some() {
                options.push(option(label, label, value));
            } else {
                return None;
            }
        }
        if options.is_empty() || !other {
            return None;
        }
        questions.push(json!({"id": id, "header": title, "question": asked, "options": options}));
    }
    let complete = !questions.is_empty()
        && properties.len() == questions.len() * 2
        && required.len() == questions.len()
        && questions.iter().all(|it| required.contains(id_of(it)));
    complete.then(|| {
        form(questions, |questions, answers| {
            let mut content = Object::new();
            for question in questions {
                let id = id_of(question);
                let answer = answers.get(id).and_then(Value::as_str);
                let Some(answer) = answer.filter(|it| !trim(it).is_empty()) else {
                    return cancel();
                };
                if has_value(question, answer) {
                    content.insert(id.to_owned(), json!(answer));
                    continue;
                }
                let chosen = attached(answer).and_then(|(value, note)| {
                    label_of(question, value).map(|label| format!("{label}{note}"))
                });
                content.insert(id.to_owned(), json!("other"));
                let typed = chosen.unwrap_or_else(|| answer.to_owned());
                content.insert(format!("{id}_other"), json!(typed));
            }
            accept(content)
        })
    })
}

/// OMP pairs a choice `q<n>` with `q<n>__other`; the question is in the title.
fn omp(properties: &Object) -> Option<Form> {
    let mut questions: Vec<Value> = Vec::new();
    for (id, field) in properties {
        if numbered(id, "q").is_none() {
            continue;
        }
        let other = properties.get(&format!("{id}__other"));
        let free = is_string_field(other)
            && other.is_some_and(|it| it["title"] == "Other (type your own)");
        if !free || field["type"] != "string" {
            return None;
        }
        let title = named(field, "title")?;
        let header = description(field)?.map(trim).filter(|it| !it.is_empty());
        let header = header.map_or_else(
            || format!("Question {}", questions.len() + 1),
            str::to_owned,
        );
        let choices = field.get("oneOf")?.as_array()?;
        let options = choices.iter().map(|choice| {
            let (value, label) = (named(choice, "const")?, named(choice, "title")?);
            let about = description(choice)?.map(trim).filter(|it| !it.is_empty());
            Some(option(label, about.unwrap_or(label), value))
        });
        let options: Option<Vec<Value>> = options.collect();
        let options = options.filter(|it| !it.is_empty())?;
        questions.push(json!({"id": id, "header": header, "question": title, "options": options}));
    }
    let complete = !questions.is_empty() && properties.len() == questions.len() * 2;
    complete.then(|| {
        form(questions, |questions, answers| {
            let mut content = Object::new();
            for question in questions {
                let id = id_of(question);
                let Some(answer) = answers.get(id) else {
                    continue;
                };
                let Some(answer) = answer.as_str().filter(|it| !trim(it).is_empty()) else {
                    return cancel();
                };
                let field = match has_value(question, answer) {
                    true => id.to_owned(),
                    false => format!("{id}__other"),
                };
                content.insert(field, json!(answer));
            }
            accept(content)
        })
    })
}

/// OpenCode pairs a field `q<n>` with `q<n>_custom` for an answer of one's own.
fn opencode(properties: &Object) -> Option<Form> {
    let mut questions = Vec::new();
    let mut with_companion = HashSet::new();
    let mut choices = 0;
    for (id, field) in properties {
        if numbered(id, "q").is_none() {
            let owner = id.strip_suffix("_custom")?;
            numbered(owner, "q")?;
            properties.get(owner)?;
            continue;
        }
        let companion = properties.get(&format!("{id}_custom"));
        if let Some(companion) = companion {
            let words = ["Type your own answer", "Add your own answer"];
            let about = text(companion, "description");
            if companion["type"] != "string" || !about.is_some_and(|it| words.contains(&it)) {
                return None;
            }
        }
        if field["type"] != "string" {
            return None;
        }
        let title = named(field, "title")?;
        let about = description(field)?.map(trim).filter(|it| !it.is_empty());
        let one_of = field.get("oneOf").and_then(Value::as_array);
        let options: Option<Vec<Value>> = one_of.and_then(|all| {
            let options = all.iter().map(|choice| {
                let (value, label) = (text(choice, "const")?, named(choice, "title")?);
                let about = description(choice)?.map(trim).filter(|it| !it.is_empty());
                Some(option(label, about.unwrap_or(label), value))
            });
            options.collect()
        });
        // Other kinds of choice are read as any form's.
        let other_choice = ["enum", "oneOf", "anyOf", "items"];
        if options.is_none() && other_choice.iter().any(|key| field.get(key).is_some()) {
            return None;
        }
        let options = options.unwrap_or_default();
        choices += usize::from(!options.is_empty());
        if companion.is_some() {
            with_companion.insert(id.clone());
        }
        let custom = companion.is_some() || options.is_empty();
        questions.push(json!({
            "id": id,
            "header": title,
            "question": about.unwrap_or(title),
            "options": options,
            "allowCustomAnswer": custom,
        }));
    }
    (choices > 0).then(|| {
        form(questions, move |questions, answers| {
            let mut content = Object::new();
            for question in questions {
                let id = id_of(question);
                let Some(answer) = answers.get(id) else {
                    continue;
                };
                let Some(answer) = answer.as_str() else {
                    return cancel();
                };
                if has_value(question, answer) {
                    content.insert(id.to_owned(), json!(answer));
                    continue;
                }
                if trim(answer).is_empty() {
                    return cancel();
                }
                if with_companion.contains(id) {
                    let companion = format!("{id}_custom");
                    let chosen = attached(answer).and_then(|(value, note)| {
                        label_of(question, value).map(|it| (value, it, note))
                    });
                    match chosen {
                        Some((value, label, note)) => {
                            content.insert(id.to_owned(), json!(value));
                            content.insert(companion, json!(format!("{label}{note}")));
                        }
                        None => {
                            content.insert(companion, json!(answer));
                        }
                    }
                } else if question["options"].as_array().is_some_and(Vec::is_empty) {
                    content.insert(id.to_owned(), json!(answer));
                } else {
                    return cancel();
                }
            }
            accept(content)
        })
    })
}
