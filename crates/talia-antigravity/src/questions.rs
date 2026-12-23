//! Questions of `agy` to the user: `extractAntigravityUserInputQuestion` and
//! `extractAntigravityElicitationForm`.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};
use talia_acp::flavor::{Form, Respond};
use talia_acp::form::general;
use talia_acp::js::{Object, head, object, text, trimmed};
use talia_json::utf16::utf16_units;
use talia_prims::js::utf16_len;

const LABEL_LIMIT: usize = 512;
const QUESTION_LIMIT: usize = 8_000;
const WARNING_LIMIT: usize = 512;

/// Its questions come as permission requests, but the choices approve nothing.
fn is_question(request: &Object) -> bool {
    let call = object(request.get("toolCall"));
    call.and_then(|call| text(call, "toolCallId"))
        .is_some_and(|id| id.starts_with("interaction_"))
}

fn bounded(text: &str, limit: usize) -> String {
    if utf16_len(text) <= limit {
        return text.to_owned();
    }
    format!("{}...", head(text, limit - 3))
}

/// The words of a question and its choices (`boundQuestionText`): the cut does
/// not split a pair of surrogates.
fn bounded_words(text: &str, limit: usize) -> String {
    if utf16_len(text) <= limit {
        return text.to_owned();
    }
    let mut end = limit - 3;
    if matches!(utf16_units(text).nth(end - 1), Some(0xD800..=0xDBFF)) {
        end -= 1;
    }
    format!("{}...", head(text, end))
}

fn options(request: &Object) -> &[Value] {
    request
        .get("options")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn name_of(option: &Value) -> String {
    let id = option["optionId"].as_str().unwrap_or("");
    bounded_words(trimmed(option.get("name")).unwrap_or(id), LABEL_LIMIT)
}

fn cancelled() -> Value {
    json!({"outcome": {"outcome": "cancelled"}})
}

/// The question in a permission request.
#[must_use]
pub fn permission_question(request: &Object) -> Option<Form> {
    let options = options(request).to_vec();
    if !is_question(request) || options.is_empty() {
        return None;
    }
    let mut ids = HashSet::new();
    for option in &options {
        let id = trimmed(option.get("optionId")).and(option["optionId"].as_str())?;
        if !ids.insert(id) {
            return None;
        }
    }
    let call = object(request.get("toolCall"))?;
    let id = text(call, "toolCallId")?.to_owned();
    let shown: Vec<Value> = options
        .iter()
        .map(|option| {
            let name = name_of(option);
            json!({"value": option["optionId"], "label": name, "description": name})
        })
        .collect();
    let question = json!({
        "id": id,
        "header": "Question",
        "question": bounded_words(trimmed(call.get("title")).unwrap_or("Choose an option."), QUESTION_LIMIT),
        "multiSelect": false,
        "allowCustomAnswer": false,
        "options": shown,
    });
    let respond = move |answers: Option<&Object>| {
        let answer = answers.and_then(|answers| answers.get(&id));
        let answer = match answer {
            Some(Value::Array(one)) if one.len() == 1 => one[0].as_str(),
            answer => answer.and_then(Value::as_str),
        };
        let Some(answer) = answer else {
            return cancelled();
        };
        let exact = options.iter().find(|option| option["optionId"] == answer);
        let option = exact.or_else(|| {
            let mut named = options.iter().filter(|option| name_of(option) == answer);
            named.next().filter(|_| named.next().is_none())
        });
        option.map_or_else(
            cancelled,
            |option| json!({"outcome": {"outcome": "selected", "optionId": option["optionId"]}}),
        )
    };
    Some(Form {
        questions: vec![question],
        respond: Box::new(respond),
    })
}

/// The answers of a permission card (`antigravityApprovalOptions`).
#[must_use]
pub fn card_options(request: &Object) -> Vec<Value> {
    if is_question(request) {
        return Vec::new();
    }
    let of = |kind: &str| {
        let filled = |option: &&Value| trimmed(option.get("optionId")).is_some();
        options(request)
            .iter()
            .filter(|option| option["kind"] == kind)
            .find(filled)
    };
    let mut shown = Vec::new();
    if of("allow_once").is_some() {
        shown.push(json!({"decision": "accept", "label": "Allow once"}));
    }
    if let Some(always) = of("allow_always") {
        let mut option = json!({"decision": "acceptForSession", "label": "Allow for this thread"});
        let warning = &always["_meta"]["agy.security.warning"];
        if let Some(warning) = trimmed(warning.get("message")).or(trimmed(warning.get("title"))) {
            option["warning"] = json!(bounded(warning, WARNING_LIMIT));
        }
        shown.push(option);
    }
    if of("reject_once").is_some() {
        shown.push(json!({"decision": "decline", "label": "Deny"}));
    }
    shown.push(json!({"decision": "cancel", "label": "Cancel"}));
    shown
}

fn question_number(id: &str) -> Option<u64> {
    id.strip_prefix('q')?.parse().ok()
}

fn is_other(properties: &Object, id: &str) -> bool {
    let field = &properties.get(&format!("{id}_other"));
    field.is_some_and(|field| field["type"] == "string" && field["title"] == "Other")
}

/// The choices of a field, when they can be answered by their labels.
fn entries(property: &Value) -> Option<Vec<Value>> {
    if property.get("minItems").is_some() || property.get("maxItems").is_some() {
        return None;
    }
    let entries = match property["type"].as_str()? {
        "string" => &property["oneOf"],
        "array" => &property["items"]["anyOf"],
        _ => return None,
    };
    let entries = entries.as_array().filter(|entries| !entries.is_empty())?;
    let optional = |value: Option<&Value>| value.is_none_or(Value::is_string);
    let fits = |entry: &Value| {
        entry["const"].is_string()
            && optional(entry.get("title"))
            && optional(entry.get("description"))
    };
    entries.iter().all(fits).then(|| entries.clone())
}

type Labels = Vec<(String, String)>;

/// `buildAskQuestionOptions`: numbers labels that collide.
fn labelled(entries: &[Value]) -> (Vec<Value>, Labels) {
    let base: Vec<String> = entries
        .iter()
        .map(|entry| {
            let raw = entry["const"].as_str().unwrap_or("");
            let label = trimmed(entry.get("title")).or(trimmed(entry.get("const")));
            label.map_or_else(
                || talia_json::to_string(&json!(raw)).unwrap_or_default(),
                str::to_owned,
            )
        })
        .collect();
    let count = |label: &str| base.iter().filter(|other| *other == label).count();
    let mut used: HashSet<String> = base
        .iter()
        .filter(|label| count(label) == 1)
        .cloned()
        .collect();
    let mut options = Vec::new();
    let mut labels = Vec::new();
    for (index, (entry, base)) in entries.iter().zip(&base).enumerate() {
        let mut label = base.clone();
        if count(base) > 1 {
            let mut suffix = index + 1;
            label = format!("{base} ({suffix})");
            while used.contains(&label) {
                suffix += 1;
                label = format!("{base} ({suffix})");
            }
        }
        used.insert(label.clone());
        let description = trimmed(entry.get("description")).unwrap_or(&label);
        options.push(json!({"label": label, "description": description}));
        labels.push((label, entry["const"].as_str().unwrap_or("").to_owned()));
    }
    (options, labels)
}

talia_acp::regex!(
    REFERENCE,
    r#"^Attached (?:file|image) "(?:\\.|[^"\\])*": "(?:\\.|[^"\\])*"(?: \(text extracted to: "(?:\\.|[^"\\])*"\))?$"#
);

/// A choice with files added to it.
fn with_files<'a>(answer: &'a str, labels: &'a Labels) -> Option<(&'a str, &'a str)> {
    let mut best: Option<(&str, &str, &str)> = None;
    for (label, value) in labels {
        let rest = answer
            .strip_prefix(label.as_str())
            .and_then(|rest| rest.strip_prefix("\n\n"));
        let Some(rest) = rest.filter(|rest| rest.split('\n').all(|line| REFERENCE.is_match(line)))
        else {
            continue;
        };
        if best.is_none_or(|(best, ..)| utf16_len(label) > utf16_len(best)) {
            best = Some((label, value, rest));
        }
    }
    best.map(|(_, value, rest)| (value, rest))
}

/// `agy` sends each question as a choice `q<n>` with a text field `q<n>_other`
/// and the question in the field's title.
#[must_use]
pub fn form(params: &Object) -> Option<Form> {
    let schema = params
        .get("requestedSchema")
        .filter(|_| text(params, "mode") == Some("form"))?;
    let properties = object(schema.get("properties"))?.clone();
    let Form { questions, respond } = general(schema, params)?;
    let id_of = |question: &Value| question["id"].as_str().unwrap_or("").to_owned();
    let several: HashMap<String, HashSet<String>> = questions
        .iter()
        .filter(|question| {
            question["multiSelect"] == true && is_other(&properties, &id_of(question))
        })
        .map(|question| {
            let options = question["options"]
                .as_array()
                .map_or(&[][..], Vec::as_slice);
            let values = options.iter().filter_map(|option| {
                option
                    .get("value")
                    .unwrap_or(&option["label"])
                    .as_str()
                    .map(str::to_owned)
            });
            (id_of(question), values.collect())
        })
        .collect();
    let folded: HashSet<String> = several.keys().map(|id| format!("{id}_other")).collect();
    let mut visible: Vec<Value> = questions
        .into_iter()
        .filter(|question| !folded.contains(&id_of(question)))
        .collect();
    let numbered = visible
        .iter()
        .all(|question| question_number(&id_of(question)).is_some());
    let asks = !visible.is_empty()
        && numbered
        && visible.iter().all(|question| {
            question["options"]
                .as_array()
                .is_some_and(|options| !options.is_empty())
                && is_other(&properties, &id_of(question))
        });
    if numbered {
        visible.sort_by_key(|question| question_number(&id_of(question)));
    }
    // Labels and values must not be mixed in one form.
    let built: Option<Vec<_>> = visible
        .iter()
        .map(|question| {
            properties
                .get(&id_of(question))
                .and_then(entries)
                .map(|it| labelled(&it))
        })
        .collect();
    let built = built.filter(|_| asks);
    let mut labels: HashMap<String, Labels> = HashMap::new();
    for (index, question) in visible.iter_mut().enumerate() {
        let id = id_of(question);
        if several.contains_key(&id) {
            question["allowCustomAnswer"] = json!(true);
        }
        if let Some(built) = &built {
            question["options"] = json!(built[index].0);
            labels.insert(id.clone(), built[index].1.clone());
        }
        let field = properties.get(&id);
        let described = field.is_none_or(|field| trimmed(field.get("description")).is_some());
        if let Some(title) = field
            .and_then(|field| trimmed(field.get("title")))
            .filter(|_| !described)
        {
            question["header"] = json!(format!("Question {}", index + 1));
            question["question"] = json!(title);
        }
    }
    let respond: Respond = if built.is_some() {
        let required: HashSet<String> = schema["required"]
            .as_array()
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .filter_map(|id| id.as_str().map(str::to_owned))
            .collect();
        let asked: Vec<(String, bool)> = visible
            .iter()
            .map(|question| (id_of(question), question["multiSelect"] == true))
            .collect();
        Box::new(move |answers| match answers {
            Some(answers) => answer_by_label(answers, &asked, &labels, &required).map_or_else(
                || json!({"action": "cancel"}),
                |it| json!({"action": "accept", "content": it}),
            ),
            None => json!({"action": "cancel"}),
        })
    } else {
        Box::new(move |answers| {
            let Some(answers) = answers else {
                return respond(None);
            };
            let mut prepared = answers.clone();
            for (id, values) in &several {
                let list = match answers.get(id) {
                    Some(Value::String(one)) => vec![one.as_str()],
                    Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).collect(),
                    _ => continue,
                };
                let is_text = answers.get(id).is_some_and(Value::is_string);
                let (selected, extra): (Vec<&str>, Vec<&str>) = list
                    .into_iter()
                    .partition(|item| !is_text && values.contains(*item));
                if extra.is_empty() {
                    continue;
                }
                if selected.is_empty() {
                    prepared.shift_remove(id);
                } else {
                    prepared.insert(id.clone(), json!(selected));
                }
                prepared.insert(format!("{id}_other"), json!(extra.join("\n")));
            }
            respond(Some(&prepared))
        })
    };
    Some(Form {
        questions: visible,
        respond,
    })
}

fn answer_by_label(
    answers: &Object,
    asked: &[(String, bool)],
    labels: &HashMap<String, Labels>,
    required: &HashSet<String>,
) -> Option<Object> {
    let mut content = Object::new();
    for (id, several) in asked {
        let other = format!("{id}_other");
        let (needs, needs_other) = (required.contains(id), required.contains(&other));
        let (Some(answer), Some(labels)) = (answers.get(id), labels.get(id)) else {
            if needs || needs_other {
                return None;
            }
            continue;
        };
        let value_of = |label: &str| {
            labels
                .iter()
                .find(|(known, _)| known == label)
                .map(|(_, value)| value.as_str())
        };
        match answer {
            Value::String(text) if *several => {
                if !text.is_empty() {
                    content.insert(other.clone(), json!(text));
                }
            }
            Value::Array(items) if *several => {
                let mut selected: Vec<&str> = Vec::new();
                let mut extra = Vec::new();
                for item in items.iter().filter_map(Value::as_str) {
                    match value_of(item) {
                        Some(value) if !selected.contains(&value) => selected.push(value),
                        Some(_) => {}
                        None if !item.is_empty() => extra.push(item),
                        None => {}
                    }
                }
                if !selected.is_empty() || items.is_empty() {
                    content.insert(id.clone(), json!(selected));
                }
                if !extra.is_empty() {
                    content.insert(other.clone(), json!(extra.join("\n")));
                }
            }
            Value::String(text) => {
                if let Some(value) = value_of(text) {
                    content.insert(id.clone(), json!(value));
                } else if let Some((value, files)) = with_files(text, labels) {
                    content.insert(id.clone(), json!(value));
                    content.insert(other.clone(), json!(files));
                } else if !text.is_empty() {
                    content.insert(other.clone(), json!(text));
                }
            }
            _ => {}
        }
        let answered = content.contains_key(id) || (!several && content.contains_key(&other));
        if (needs && !answered) || (needs_other && !content.contains_key(&other)) {
            return None;
        }
    }
    Some(content)
}
