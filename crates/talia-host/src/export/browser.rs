//! The web app's own spans as records of the trace file:
//! `decodeOtlpTraceRecords` and `isDroppableRoutineOtlpRecord` of
//! `shared/observability.ts`. A batch is what a client wrote, so it can be any
//! JSON; where upstream's reading of it throws, the batch records nothing.

use std::sync::Arc;

use serde_json::{Map, Value, json};

/// Of an attribute's text, in UTF-16 units as JavaScript counts.
const MOST: usize = 500;
const MOST_QUERY: usize = 200;
/// Lists and objects kept in one set of attributes.
const MOST_NODES: usize = 10_000;

fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64() != Some(0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// What a `for…of` over `value ?? []` visits, or nothing where it throws. The
/// characters of a text make no records worth mimicking.
fn each(value: &Value) -> Option<&[Value]> {
    match value {
        Value::Array(items) => Some(items),
        Value::Null | Value::String(_) => Some(&[]),
        _ => None,
    }
}

/// What `(value ?? []).map` visits: only an array has `map`.
fn mapped(value: &Value) -> Option<&[Value]> {
    match value {
        Value::Array(items) => Some(items),
        Value::Null => Some(&[]),
        _ => None,
    }
}

/// An item whose fields are read: reading one of `null` throws.
fn item(value: &Value) -> Option<&Value> {
    (!value.is_null()).then_some(value)
}

fn truncated(text: &str, most: usize) -> String {
    let mut units = 0;
    for (at, character) in text.char_indices() {
        units += character.len_utf16();
        if units > most {
            return format!("{}…[truncated]", &text[..at]);
        }
    }
    text.to_owned()
}

/// One list or object of the set, unless the set has too many already.
fn node(left: &mut usize) -> bool {
    let room = *left > 0;
    *left = left.saturating_sub(1);
    room
}

/// `compactTraceAttributes` and `truncateTraceAttributes` of a value the app
/// wrote where a plain one stands.
fn kept(value: &Value, left: &mut usize) -> Value {
    match value {
        Value::String(text) => Value::String(truncated(text, MOST)),
        Value::Array(_) | Value::Object(_) if !node(left) => json!("[Truncated]"),
        Value::Array(items) => items.iter().map(|item| kept(item, left)).collect(),
        Value::Object(fields) => Value::Object(
            fields
                .iter()
                .map(|(name, field)| (name.clone(), kept(field, left)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// `decodeValue`.
fn decoded(value: &Value, left: &mut usize) -> Option<Value> {
    let fields = match value {
        Value::Null => return Some(Value::Null),
        Value::Object(fields) => fields,
        Value::Array(_) => return Some(Value::Null),
        // `"stringValue" in input` throws for a plain value.
        _ => return None,
    };
    for plain in [
        "stringValue",
        "boolValue",
        "intValue",
        "doubleValue",
        "bytesValue",
    ] {
        if let Some(found) = fields.get(plain) {
            return Some(kept(found, left));
        }
    }
    if let Some(array) = fields.get("arrayValue").filter(|array| truthy(array)) {
        let values = mapped(&array["values"])?;
        if !node(left) {
            return Some(json!("[Truncated]"));
        }
        let values: Option<Vec<Value>> = values.iter().map(|value| decoded(value, left)).collect();
        return Some(Value::Array(values?));
    }
    if let Some(list) = fields.get("kvlistValue").filter(|list| truthy(list)) {
        let inner = attributes(&list["values"])?;
        return Some(if node(left) {
            inner
        } else {
            json!("[Truncated]")
        });
    }
    Some(Value::Null)
}

/// `decodeAttributes`: an object of a list of keys and values.
fn attributes(pairs: &Value) -> Option<Value> {
    let mut all = Map::new();
    let mut left = MOST_NODES;
    for pair in each(pairs)? {
        let pair = item(pair)?;
        // `entries[attribute.key]`: a key that is no text is written as one.
        let key = match &pair["key"] {
            Value::String(key) => key.clone(),
            Value::Null if pair.get("key").is_none() => "undefined".to_owned(),
            other => talia_json::stringify(other),
        };
        let mut value = decoded(&pair["value"], &mut left)?;
        if key == "db.query.text"
            && let Some(text) = pair["value"]["stringValue"].as_str()
        {
            value = json!(truncated(text, MOST_QUERY));
        }
        all.insert(key, value);
    }
    Some(Value::Object(all))
}

/// `parseBigInt`: zero for what is no whole number. A number is first the
/// nearest one JavaScript has, which nanoseconds since 1970 are too large to be
/// exactly.
fn nanos(value: &Value) -> i128 {
    match value {
        Value::String(text) => {
            let text = text.trim();
            let based =
                [("0x", 16), ("0o", 8), ("0b", 2)]
                    .into_iter()
                    .find_map(|(prefix, base)| {
                        let digits = text.get(..2)?.eq_ignore_ascii_case(prefix);
                        let digits = digits.then(|| &text[2..])?;
                        let digits =
                            Some(digits).filter(|digits| !digits.starts_with(['+', '-']))?;
                        i128::from_str_radix(digits, base).ok()
                    });
            based.or_else(|| text.parse().ok()).unwrap_or(0)
        }
        Value::Bool(flag) => i128::from(*flag),
        Value::Number(number) => number
            .as_f64()
            .filter(|number| number.fract() == 0.0)
            .map_or(0, |number| number as i128),
        _ => 0,
    }
}

fn copy(into: &mut Map<String, Value>, from: &Value, name: &str) {
    if let Some(value) = from.get(name) {
        into.insert(name.to_owned(), value.clone());
    }
}

fn events(value: &Value) -> Option<Vec<Value>> {
    mapped(value)?
        .iter()
        .map(|event| {
            let event = item(event)?;
            let mut one = Map::new();
            copy(&mut one, event, "name");
            copy(&mut one, event, "timeUnixNano");
            one.insert("attributes".to_owned(), attributes(&event["attributes"])?);
            Some(Value::Object(one))
        })
        .collect()
}

fn links(value: &Value) -> Option<Vec<Value>> {
    mapped(value)?
        .iter()
        .map(|link| {
            let link = item(link)?;
            let mut one = Map::new();
            copy(&mut one, link, "traceId");
            copy(&mut one, link, "spanId");
            one.insert("attributes".to_owned(), attributes(&link["attributes"])?);
            Some(Value::Object(one))
        })
        .collect()
}

fn status(value: &Value) -> Value {
    let mut all = Map::new();
    let code = match &value["code"] {
        Value::Null => "0".to_owned(),
        Value::String(text) => text.clone(),
        other => talia_json::stringify(other),
    };
    all.insert("code".to_owned(), json!(code));
    if truthy(&value["message"]) {
        copy(&mut all, value, "message");
    }
    Value::Object(all)
}

/// A record without what it shares with others: `resourceAttributes` and
/// `scope` are empty places.
fn record(span: &Value) -> Option<Map<String, Value>> {
    let mut all = Map::new();
    all.insert("type".to_owned(), json!("otlp-span"));
    for name in ["name", "traceId", "spanId"] {
        copy(&mut all, span, name);
    }
    if truthy(&span["parentSpanId"]) {
        copy(&mut all, span, "parentSpanId");
    }
    let kind = match &span["kind"] {
        Value::Number(number) => number.as_f64().map(|number| number.to_string()),
        Value::String(text) => Some(text.clone()),
        _ => None,
    };
    let kind = match kind.as_deref() {
        Some("2") => "server",
        Some("3") => "client",
        Some("4") => "producer",
        Some("5") => "consumer",
        _ => "internal",
    };
    all.insert("sampled".to_owned(), json!(true));
    all.insert("kind".to_owned(), json!(kind));
    copy(&mut all, span, "startTimeUnixNano");
    copy(&mut all, span, "endTimeUnixNano");
    let took = nanos(&span["endTimeUnixNano"]).wrapping_sub(nanos(&span["startTimeUnixNano"]));
    all.insert("durationMs".to_owned(), json!(took as f64 / 1e6));
    all.insert("attributes".to_owned(), attributes(&span["attributes"])?);
    all.insert("resourceAttributes".to_owned(), Value::Null);
    all.insert("scope".to_owned(), Value::Null);
    all.insert("events".to_owned(), Value::Array(events(&span["events"])?));
    all.insert("links".to_owned(), Value::Array(links(&span["links"])?));
    all.insert("status".to_owned(), status(&span["status"]));
    Some(all)
}

fn scope(value: &Value) -> Option<Value> {
    // `"attributes" in scope` throws for a plain value.
    if !matches!(value, Value::Null | Value::Object(_) | Value::Array(_)) {
        return None;
    }
    let mut all = Map::new();
    if truthy(&value["name"]) {
        copy(&mut all, value, "name");
    }
    if value["version"]
        .as_str()
        .is_some_and(|text| !text.is_empty())
    {
        copy(&mut all, value, "version");
    }
    let own = &value["attributes"];
    let own = if own.is_array() { own } else { &Value::Null };
    all.insert("attributes".to_owned(), attributes(own)?);
    Some(Value::Object(all))
}

/// Fast, successful bookkeeping, of which one in 256 is kept.
fn droppable(record: &Map<String, Value>) -> bool {
    let field = |name: &str| record.get(name).unwrap_or(&Value::Null);
    field("attributes")["t3.trace.routine"] == true
        && field("status")["code"] == "0"
        && field("attributes")["effect.fiber.interrupted"] != true
        && field("events").as_array().is_some_and(Vec::is_empty)
        && field("durationMs").as_f64().is_some_and(|took| took < 10.0)
        && !field("spanId")
            .as_str()
            .is_some_and(|id| id.ends_with("00"))
}

/// A span that is still to be read, with what it shares with its neighbours.
struct Pending {
    span: Value,
    resource: Arc<Value>,
    scope: Arc<Value>,
}

/// The records a batch adds to the trace file. Each is read from its span only
/// when it is asked for and nothing keeps it: a record takes hundreds of times
/// the bytes of an empty span, and carries the whole of what its resource and
/// scope say.
pub struct BrowserRecords(std::vec::IntoIter<Pending>);

impl Iterator for BrowserRecords {
    type Item = Value;

    fn next(&mut self) -> Option<Value> {
        loop {
            let pending = self.0.next()?;
            // Every span was read once before the first: none fails here.
            let Some(mut record) = record(&pending.span) else {
                continue;
            };
            if droppable(&record) {
                continue;
            }
            for (name, shared) in [
                ("resourceAttributes", &pending.resource),
                ("scope", &pending.scope),
            ] {
                if let Some(place) = record.get_mut(name) {
                    *place = (**shared).clone();
                }
            }
            return Some(Value::Object(record));
        }
    }
}

/// A member taken out of an object, `null` where there is none.
fn taken(value: &mut Value, name: &str) -> Value {
    value.get_mut(name).map(Value::take).unwrap_or_default()
}

/// What a `for…of` visits ([`each`]), taken out.
fn owned(value: Value) -> Option<Vec<Value>> {
    each(&value)?;
    match value {
        Value::Array(items) => Some(items),
        _ => Some(Vec::new()),
    }
}

/// The spans of a batch, or nothing where upstream's reading of it throws.
/// Upstream records nothing of such a batch, so each span is read here and what
/// came of it dropped at once.
fn read(mut batch: Value) -> Option<Vec<Pending>> {
    item(&batch)?;
    let mut all = Vec::new();
    for mut resource_spans in owned(taken(&mut batch, "resourceSpans"))? {
        item(&resource_spans)?;
        let resource = Arc::new(attributes(&resource_spans["resource"]["attributes"])?);
        for mut scope_spans in owned(taken(&mut resource_spans, "scopeSpans"))? {
            item(&scope_spans)?;
            let scope = Arc::new(scope(&scope_spans["scope"])?);
            for span in owned(taken(&mut scope_spans, "spans"))? {
                record(item(&span)?)?;
                all.push(Pending {
                    span,
                    resource: Arc::clone(&resource),
                    scope: Arc::clone(&scope),
                });
            }
        }
    }
    Some(all)
}

pub(crate) fn records(batch: Value) -> BrowserRecords {
    BrowserRecords(read(batch).unwrap_or_default().into_iter())
}
