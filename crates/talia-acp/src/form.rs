//! A form an agent or one of its MCP servers asks for, as questions to the
//! user (`elicitationForm.ts`).

use std::collections::{HashMap, HashSet};

use indexmap::{IndexMap, IndexSet};
use serde_json::{Number, Value, json};
use talia_prims::js::{is_js_whitespace, trim};

use crate::flavor::Form;
use crate::js::{Object, object, text as text_of, trimmed};

#[derive(Debug, Clone)]
enum Field {
    Text {
        allows_empty: bool,
    },
    Number {
        integer: bool,
    },
    Boolean,
    Choice(HashSet<String>),
    Several {
        values: HashSet<String>,
        min: usize,
        max: usize,
    },
}

fn quoted(text: &str) -> String {
    talia_json::to_string(&json!(text)).unwrap_or_default()
}

fn option(label: &str, description: &str, value: &str) -> Value {
    json!({"label": label, "description": description, "value": value})
}

fn label(option: &Value) -> &str {
    option["label"].as_str().unwrap_or("")
}

fn value_of(option: &Value) -> String {
    option["value"]
        .as_str()
        .unwrap_or_else(|| label(option))
        .to_owned()
}

fn distinct(options: &[Value]) -> bool {
    options.iter().map(label).collect::<HashSet<_>>().len() == options.len()
}

/// Labels that collide show their quoted values.
fn distinct_labels(options: Vec<Value>) -> Vec<Value> {
    if distinct(&options) {
        return options;
    }
    let requote = |option: &Value| {
        let quoted = quoted(option["value"].as_str().unwrap_or(""));
        let same = option["description"] == option["label"];
        let mut option = option.clone();
        if same {
            option["description"] = json!(quoted);
        }
        option["label"] = json!(quoted);
        option
    };
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for option in &options {
        *counts.entry(label(option)).or_default() += 1;
    }
    let some: Vec<Value> = options
        .iter()
        .map(|option| {
            if counts[label(option)] == 1 {
                option.clone()
            } else {
                requote(option)
            }
        })
        .collect();
    if distinct(&some) {
        some
    } else {
        options.iter().map(requote).collect()
    }
}

fn enum_options(entries: Option<&Value>) -> Option<Vec<Value>> {
    let entries = entries?.as_array().filter(|entries| !entries.is_empty())?;
    let entries: Vec<&str> = entries.iter().map(Value::as_str).collect::<Option<_>>()?;
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for entry in &entries {
        *counts.entry(trim(entry)).or_default() += 1;
    }
    let options: Vec<Value> = entries
        .iter()
        .map(|value| {
            let plain = trim(value);
            let unique = !plain.is_empty() && counts[plain] == 1;
            let label = if unique {
                plain.to_owned()
            } else {
                quoted(value)
            };
            option(&label, &label, value)
        })
        .collect();
    if distinct(&options) {
        return Some(options);
    }
    let quote = |value: &&str| option(&quoted(value), &quoted(value), value);
    Some(entries.iter().map(quote).collect())
}

/// Entries with a title for their `const`.
fn titled_options(entries: Option<&Value>) -> Option<Vec<Value>> {
    let entries = entries?.as_array().filter(|entries| !entries.is_empty())?;
    let titled = entries.iter().map(|entry| {
        let value = entry["const"].as_str()?;
        let label = trimmed(entry.get("title")).or(trimmed(entry.get("const")));
        let label = label.map_or_else(|| quoted(value), str::to_owned);
        let description = trimmed(entry.get("description")).unwrap_or(&label);
        Some(option(&label, description, value))
    });
    titled.collect::<Option<Vec<_>>>().map(distinct_labels)
}

fn count(value: Option<&Value>) -> Option<usize> {
    value
        .and_then(Value::as_u64)
        .and_then(|count| usize::try_from(count).ok())
}

fn field(property: &Object) -> Option<(Field, Vec<Value>)> {
    let set = |key: &str| property.get(key).filter(|value| !value.is_null());
    match text_of(property, "type")? {
        "string" => {
            if set("enum").or(set("oneOf")).is_none() {
                let needs = property.get("minLength").and_then(Value::as_f64) > Some(0.0);
                return Some((
                    Field::Text {
                        allows_empty: !needs,
                    },
                    Vec::new(),
                ));
            }
            let options = match property.get("oneOf") {
                Some(one_of @ Value::Array(_)) => titled_options(Some(one_of)),
                _ => enum_options(property.get("enum")),
            }?;
            Some((
                Field::Choice(options.iter().map(value_of).collect()),
                options,
            ))
        }
        "array" => {
            let items = object(property.get("items"))?;
            let options = match items.get("type") {
                Some(kind) if kind == "string" => enum_options(items.get("enum")),
                None => titled_options(items.get("anyOf")),
                Some(_) => None,
            }?;
            let values: HashSet<String> = options.iter().map(value_of).collect();
            let min = count(property.get("minItems")).unwrap_or(0);
            let max = count(property.get("maxItems")).unwrap_or(usize::MAX);
            if max == 0 || min > max || min > values.len() {
                return None;
            }
            Some((Field::Several { values, min, max }, options))
        }
        "boolean" => Some((
            Field::Boolean,
            vec![
                option("true", "Yes", "true"),
                option("false", "No", "false"),
            ],
        )),
        kind @ ("number" | "integer") => Some((
            Field::Number {
                integer: kind == "integer",
            },
            Vec::new(),
        )),
        _ => None,
    }
}

/// The digits and the power of ten of a decimal literal, in a form that equal
/// values share (`exactDecimal`).
fn exact(literal: &str) -> Option<(bool, String, i64)> {
    let (negative, digits) = match literal.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, literal.strip_prefix('+').unwrap_or(literal)),
    };
    let (mantissa, exponent) = match digits.find(['e', 'E']) {
        Some(at) => (&digits[..at], digits[at + 1..].parse::<i64>().ok()?),
        None => (digits, 0),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = format!("{whole}{fraction}");
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let kept = digits.trim_start_matches('0');
    if kept.is_empty() {
        return Some((false, String::new(), 0));
    }
    let short = kept.trim_end_matches('0');
    let length = |text: &str| i64::try_from(text.len()).unwrap_or(i64::MAX);
    let scale = exponent - length(fraction) + length(kept) - length(short);
    Some((negative, short.to_owned(), scale))
}

fn number(answer: &Value, integer: bool) -> Option<Value> {
    let literal = answer.as_str().map(trim);
    let parsed = match literal {
        Some(literal) => {
            let radix = |prefix: [&str; 2], radix| {
                let digits = prefix
                    .iter()
                    .find_map(|prefix| literal.strip_prefix(prefix))?;
                i64::from_str_radix(digits, radix).ok()
            };
            let whole = radix(["0x", "0X"], 16)
                .or_else(|| radix(["0o", "0O"], 8))
                .or_else(|| radix(["0b", "0B"], 2));
            if let Some(whole) = whole {
                return Some(json!(whole));
            }
            let plain = literal
                .bytes()
                .all(|byte| byte.is_ascii_digit() || b"+-.eE".contains(&byte));
            literal.parse::<f64>().ok().filter(|_| plain)?
        }
        None => answer.as_f64()?,
    };
    if !parsed.is_finite() || (integer && parsed.fract() != 0.0) {
        return None;
    }
    #[allow(clippy::cast_possible_truncation)]
    let value = if parsed.fract() == 0.0 && parsed.abs() < 9e15 {
        json!(parsed as i64)
    } else {
        Value::Number(Number::from_f64(parsed)?)
    };
    let same = || {
        let written = talia_json::to_string(&value).ok()?;
        Some(exact(literal?)? == exact(&written)?)
    };
    // A double rounds large integers; the agent must get what was typed.
    (!integer || literal.is_none() || same() == Some(true)).then_some(value)
}

fn typed(field: &Field, answer: &Value) -> Option<Value> {
    match field {
        Field::Text { allows_empty } => {
            let fits = answer
                .as_str()
                .is_some_and(|text| *allows_empty || !text.is_empty());
            fits.then(|| answer.clone())
        }
        Field::Boolean => match answer {
            Value::Bool(_) => Some(answer.clone()),
            Value::String(text) if text == "true" => Some(json!(true)),
            Value::String(text) if text == "false" => Some(json!(false)),
            _ => None,
        },
        Field::Number { integer } => number(answer, *integer),
        Field::Choice(values) => answer
            .as_str()
            .is_some_and(|text| values.contains(text))
            .then(|| answer.clone()),
        Field::Several { values, min, max } => {
            let given = answer.as_array()?;
            let known = given
                .iter()
                .filter_map(Value::as_str)
                .filter(|one| values.contains(*one));
            let known: IndexSet<&str> = known.collect();
            if known.is_empty() && !given.is_empty() {
                return None;
            }
            (known.len() >= *min && known.len() <= *max).then(|| json!(known))
        }
    }
}

fn required(schema: &Value) -> HashSet<String> {
    let names = schema["required"].as_array().map_or(&[][..], Vec::as_slice);
    names
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// Lets a choice be skipped that the schema does not require
/// (`withOptionalChoices`).
#[must_use]
pub fn with_optional_choices(form: Form, schema: &Value) -> Form {
    let required = required(schema);
    let properties = object(schema.get("properties"))
        .cloned()
        .unwrap_or_default();
    let Form {
        mut questions,
        respond,
    } = form;
    let ids: Vec<String> = questions
        .iter()
        .filter_map(|question| question["id"].as_str().map(str::to_owned))
        .collect();
    for question in &mut questions {
        let id = question["id"].as_str().unwrap_or("").to_owned();
        let single = question["multiSelect"] != true
            && question["options"]
                .as_array()
                .is_some_and(|options| !options.is_empty());
        if question.get("required").is_none()
            && single
            && properties.contains_key(&id)
            && !required.contains(&id)
        {
            question["required"] = json!(false);
        }
    }
    let respond = move |answers: Option<&Object>| match answers {
        Some(answers)
            if ids
                .iter()
                .any(|id| required.contains(id) && !answers.contains_key(id)) =>
        {
            json!({"action": "cancel"})
        }
        answers => respond(answers),
    };
    Form {
        questions,
        respond: Box::new(respond),
    }
}

/// Reads the form a schema describes. `None` when some of it cannot be asked
/// (`parseElicitationForm`).
#[must_use]
pub fn general(schema: &Value, params: &Object) -> Option<Form> {
    let allow_other = params
        .get("_meta")
        .is_some_and(|meta| meta["cognition.ai/allowOther"] == true);
    let message = text_of(params, "message").unwrap_or("");
    let required = required(schema);
    let mut fields: IndexMap<String, Field> = IndexMap::new();
    let mut asked = Vec::new();
    let empty = Object::new();
    for (id, property) in object(schema.get("properties")).unwrap_or(&empty) {
        let property = property.as_object()?;
        let (field, options) = field(property)?;
        // The contract trims ids, and the answer has to find its field.
        if id.is_empty() || id.starts_with(is_js_whitespace) || id.ends_with(is_js_whitespace) {
            return None;
        }
        fields.insert(id.clone(), field);
        asked.push((id.clone(), property, options));
    }
    // `<id>_other` is the free text for the choice `<id>`: one question.
    let mut companions: HashMap<String, String> = HashMap::new();
    for (id, field) in &fields {
        if !matches!(field, Field::Choice(_)) || required.contains(id) {
            continue;
        }
        let names = [format!("{id}__other"), format!("{id}_other")];
        let companion = names.into_iter().find(|name| {
            matches!(fields.get(name), Some(Field::Text { .. })) && !required.contains(name)
        });
        companions.extend(companion.map(|name| (id.clone(), name)));
    }
    let folded: HashSet<String> = companions.values().cloned().collect();
    let mut questions = Vec::new();
    for (id, property, options) in asked {
        if folded.contains(&id) {
            continue;
        }
        let header = trimmed(property.get("title")).map(str::to_owned);
        let mut question = json!({
            "id": id,
            "header": header.unwrap_or_else(|| format!("Question {}", questions.len() + 1)),
            "question": trimmed(property.get("description")).unwrap_or(message),
            "options": options,
        });
        let field = &fields[&id];
        let free = match field {
            Field::Text { .. } | Field::Number { .. } => true,
            Field::Choice(_) => allow_other || companions.contains_key(&id),
            Field::Boolean | Field::Several { .. } => false,
        };
        if !free {
            question["allowCustomAnswer"] = json!(false);
        }
        if let Field::Several { min, .. } = field {
            question["multiSelect"] = json!(true);
            if *min > 1 {
                question["minSelections"] = json!(min);
            }
            if *min > 0 && required.contains(&id) {
                question["required"] = json!(true);
            }
        } else if !required.contains(&id) {
            question["required"] = json!(false);
        }
        questions.push(question);
    }
    let content = move |answers: &Object| {
        let mut content = Object::new();
        for (id, field) in &fields {
            if folded.contains(id) {
                continue;
            }
            let answer = answers.get(id);
            let companion = companions.get(id);
            if let Some(typed) = answer.and_then(|answer| typed(field, answer)) {
                content.insert(id.clone(), typed);
            } else if let Some(companion) = companion {
                let text = answer.and_then(|answer| typed(&fields[companion], answer));
                content.extend(text.map(|text| (companion.clone(), text)));
            } else if allow_other
                && matches!(field, Field::Choice(_))
                && let Some(answer) = answer.filter(|answer| trimmed(Some(answer)).is_some())
            {
                content.insert(id.clone(), answer.clone());
            } else if required.contains(id) {
                return None;
            }
        }
        Some(content)
    };
    let respond = move |answers: Option<&Object>| match answers.and_then(&content) {
        Some(content) => json!({"action": "accept", "content": content}),
        None => json!({"action": "cancel"}),
    };
    Some(Form {
        questions,
        respond: Box::new(respond),
    })
}
