//! The walker: a value beside the part of the schema that describes it. The marks of
//! `tools/contracts-export/README.md` that change what may be written are read here.

use std::collections::HashSet;

use serde_json::{Map, Value};

use crate::Missing;

type Definitions = Map<String, Value>;

/// A keyword that limits a number, when it holds, and its words.
type Bound = (&'static str, fn(f64, f64) -> bool, &'static str);

pub(crate) fn faults(
    definitions: &Definitions,
    schema: &Value,
    value: &Value,
    missing: Missing,
) -> Vec<String> {
    let mut walk = Walk {
        definitions,
        missing,
        faults: Vec::new(),
    };
    walk.node(schema, value, "$");
    walk.faults
}

/// Every `_tag` that a value of this schema can carry.
pub(crate) fn tags<'a>(definitions: &'a Definitions, schema: &'a Value) -> Vec<&'a str> {
    let schema = resolve(definitions, schema);
    if let Some(members) = schema["anyOf"].as_array() {
        let members = members.iter();
        return members.flat_map(|one| tags(definitions, one)).collect();
    }
    let tag = &schema["properties"]["_tag"];
    let one = tag["const"].as_str().into_iter();
    let several = tag["enum"].as_array().into_iter().flatten();
    one.chain(several.filter_map(Value::as_str)).collect()
}

/// The definition a `$ref` names, however many lie between.
pub(crate) fn resolve<'a>(definitions: &'a Definitions, mut schema: &'a Value) -> &'a Value {
    while let Some(name) = schema["$ref"].as_str().and_then(|to| to.rsplit('/').next())
        && let Some(found) = definitions.get(name)
    {
        schema = found;
    }
    schema
}

/// The names of all definitions that `schema` leads to.
pub(crate) fn reached<'a>(
    definitions: &'a Definitions,
    schema: &'a Value,
    names: &mut HashSet<&'a str>,
) {
    let inside: Vec<&Value> = match schema {
        Value::Object(fields) => fields.values().collect(),
        Value::Array(items) => items.iter().collect(),
        _ => return,
    };
    let to = schema["$ref"].as_str();
    if let Some(name) = to.and_then(|to| to.rsplit('/').next())
        && names.insert(name)
        && let Some(found) = definitions.get(name)
    {
        reached(definitions, found, names);
    }
    for one in inside {
        reached(definitions, one, names);
    }
}

/// The forms of a union, with one that is itself a union taken apart.
fn forms<'a>(definitions: &'a Definitions, members: &'a [Value]) -> Vec<&'a Value> {
    let members = members.iter();
    let apart = |member| match resolve(definitions, member)["anyOf"].as_array() {
        Some(inner) => forms(definitions, inner),
        None => vec![member],
    };
    members.flat_map(apart).collect()
}

fn kind(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// A value as a message says it, cut where it is long.
fn said(value: &Value) -> String {
    let text = value.to_string();
    match text.char_indices().nth(60) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text,
    }
}

/// JSON has one kind of number: `1` and `1.0` are the same.
fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(a), Some(b)) => a.total_cmp(&b).is_eq(),
        _ => a == b,
    }
}

/// `null` where upstream reads it as the absent key, or as a value of its own.
fn may_be_null(schema: &Value) -> bool {
    [
        "x-talia-undefined-or",
        "x-talia-null-as-default",
        "x-talia-omitted-when-null",
    ]
    .iter()
    .any(|mark| schema[*mark] == true)
        || schema.get("x-talia-null-reads").is_some()
}

struct Walk<'a> {
    definitions: &'a Definitions,
    missing: Missing,
    faults: Vec<String>,
}

impl Walk<'_> {
    fn fault(&mut self, path: &str, what: impl std::fmt::Display) {
        self.faults.push(format!("`{path}` {what}"));
    }

    /// The faults of one value against one schema, by themselves.
    fn tried(&self, schema: &Value, value: &Value, path: &str) -> Vec<String> {
        let mut walk = Walk {
            definitions: self.definitions,
            missing: self.missing,
            faults: Vec::new(),
        };
        walk.node(schema, value, path);
        walk.faults
    }

    fn node(&mut self, schema: &Value, value: &Value, path: &str) {
        if value.is_null() && may_be_null(schema) {
            return;
        }
        if schema.get("$ref").is_some() {
            let found = resolve(self.definitions, schema);
            if found.get("$ref").is_some() {
                return self.fault(path, "points to a definition that is not there");
            }
            return self.node(found, value, path);
        }
        if let Some(members) = schema["anyOf"].as_array() {
            return self.union(members, value, path);
        }
        if let Some(only) = schema.get("const") {
            if !same(only, value) {
                self.fault(path, format!("is {}, and has to be {only}", said(value)));
            }
            return;
        }
        if let Some(members) = schema["enum"].as_array() {
            if !members.iter().any(|one| same(one, value)) {
                let all: Vec<String> = members.iter().map(Value::to_string).collect();
                let all = all.join(", ");
                self.fault(path, format!("is {}, not one of {all}", said(value)));
            }
            return;
        }
        match schema["type"].as_str() {
            Some("string") => self.string(schema, value, path),
            Some(wanted @ ("number" | "integer")) => self.number(schema, wanted, value, path),
            Some("boolean") if value.is_boolean() => {}
            Some("null") if value.is_null() => {}
            Some("array") => self.array(schema, value, path),
            Some("object") if value.is_object() => self.object(schema, value, path),
            Some(wanted) => self.wrong_kind(wanted, value, path),
            // No type: any value (`Schema.Unknown`, JSON of any shape).
            None => {}
        }
    }

    fn wrong_kind(&mut self, wanted: &str, value: &Value, path: &str) {
        self.fault(
            path,
            format!("is {} {}, and has to be {wanted}", kind(value), said(value)),
        );
    }

    fn union(&mut self, members: &[Value], value: &Value, path: &str) {
        let members = forms(self.definitions, members);
        if members
            .iter()
            .any(|member| self.tried(member, value, path).is_empty())
        {
            return;
        }
        // Which one was meant? The one whose tag it carries.
        if let Value::Object(object) = value {
            for key in ["_tag", "type", "kind"]
                .into_iter()
                .chain(object.keys().map(String::as_str))
            {
                let Some(tag) = object.get(key) else {
                    continue;
                };
                let mut known = Vec::new();
                let mut meant = Vec::new();
                for member in members.iter().copied() {
                    let found = resolve(self.definitions, member);
                    let field = resolve(self.definitions, &found["properties"][key]);
                    let values: Vec<&Value> = match field.get("const") {
                        Some(one) => vec![one],
                        None => field["enum"].as_array().into_iter().flatten().collect(),
                    };
                    if values.iter().any(|one| same(one, tag)) {
                        meant.push(member);
                    }
                    known.extend(values);
                }
                if let [only] = meant.as_slice() {
                    let faults = self.tried(only, value, path);
                    self.faults.extend(faults);
                    return;
                }
                if meant.is_empty() && !known.is_empty() && ["_tag", "type", "kind"].contains(&key)
                {
                    let known: Vec<String> = known.iter().map(|one| one.to_string()).collect();
                    let known = known.join(", ");
                    let at = format!("{path}.{key}");
                    return self.fault(&at, format!("is {}, not one of {known}", said(tag)));
                }
            }
        }
        // Or the only one of this kind: `X | null`, `string | object`.
        let of_this_kind: Vec<&Value> = members
            .iter()
            .copied()
            .filter(|member| {
                let found = resolve(self.definitions, member);
                let wanted = found["type"].as_str();
                wanted == Some(kind(value))
                    || (wanted == Some("integer") && value.is_number())
                    || (wanted.is_none() && value.is_object() && found.get("properties").is_some())
            })
            .collect();
        match of_this_kind.as_slice() {
            [only] => {
                let faults = self.tried(only, value, path);
                self.faults.extend(faults);
            }
            _ => {
                // The member that is nearest says the most.
                let nearest = { members.iter() }
                    .map(|member| self.tried(member, value, path))
                    .min_by_key(|faults| {
                        // One that only lacks fields is nearer than one with a wrong one.
                        let wrong = faults.iter().filter(|one| !one.ends_with("is missing"));
                        (wrong.count(), faults.len())
                    })
                    .unwrap_or_default();
                let nearest = nearest.join("; ");
                self.fault(
                    path,
                    format!(
                        "is {}, which fits none of the {} forms (nearest: {nearest})",
                        said(value),
                        members.len()
                    ),
                );
            }
        }
    }

    fn string(&mut self, schema: &Value, value: &Value, path: &str) {
        let Value::String(written) = value else {
            return self.wrong_kind("string", value, path);
        };
        // Upstream trims before it looks at the string.
        let trimming = &schema["x-talia-string"];
        let text = match trimming["trim"].as_str() {
            Some(_) => written.trim(),
            None => written,
        };
        if trimming["nonBlank"] == true && text.trim().is_empty() {
            return self.fault(path, "is blank");
        }
        // As JavaScript counts it.
        let length = text.encode_utf16().count() as u64;
        if let Some(least) = schema["minLength"].as_u64()
            && length < least
        {
            self.fault(path, format!("is {length} long, less than {least}"));
        }
        if let Some(most) = schema["maxLength"].as_u64()
            && length > most
        {
            self.fault(path, format!("is {length} long, more than {most}"));
        }
        if let Some(pattern) = schema["pattern"].as_str() {
            let flags = schema["x-talia-pattern-flags"].as_str().unwrap_or("");
            match regress::Regex::with_flags(pattern, flags) {
                Ok(expected) if expected.find(text).is_some() => {}
                Ok(_) => self.fault(
                    path,
                    format!("is {}, which is not written as /{pattern}/", said(value)),
                ),
                Err(error) => self.fault(path, format!("has a pattern nobody reads: {error}")),
            }
        }
        if schema["x-talia-effect"] == "effect/schema/DateTimeUtc" && !is_time(text) {
            self.fault(path, format!("is {}, which is no time", said(value)));
        }
    }

    fn number(&mut self, schema: &Value, wanted: &str, value: &Value, path: &str) {
        if schema["x-talia-non-finite"] == true
            && matches!(value.as_str(), Some("NaN" | "Infinity" | "-Infinity"))
        {
            return;
        }
        let Some(number) = value.as_f64() else {
            return self.wrong_kind(wanted, value, path);
        };
        if wanted == "integer" && number.fract() != 0.0 {
            return self.fault(path, format!("is {number}, not a whole number"));
        }
        let bounds: [Bound; 4] = [
            ("minimum", |n, to| n >= to, "at least"),
            ("maximum", |n, to| n <= to, "at most"),
            ("exclusiveMinimum", |n, to| n > to, "more than"),
            ("exclusiveMaximum", |n, to| n < to, "less than"),
        ];
        for (name, holds, words) in bounds {
            if let Some(to) = schema[name].as_f64()
                && !holds(number, to)
            {
                self.fault(path, format!("is {number}, and has to be {words} {to}"));
            }
        }
    }

    fn array(&mut self, schema: &Value, value: &Value, path: &str) {
        let Value::Array(items) = value else {
            return self.wrong_kind("array", value, path);
        };
        let length = items.len() as u64;
        if let Some(least) = schema["minItems"].as_u64()
            && length < least
            && self.missing == Missing::Fault
        {
            self.fault(path, format!("has {length} entries, less than {least}"));
        }
        if let Some(most) = schema["maxItems"].as_u64()
            && length > most
        {
            self.fault(path, format!("has {length} entries, more than {most}"));
        }
        let first = schema["prefixItems"].as_array();
        for (index, item) in items.iter().enumerate() {
            let expected = first
                .and_then(|first| first.get(index))
                .unwrap_or(&schema["items"]);
            self.node(expected, item, &format!("{path}[{index}]"));
        }
    }

    /// An object with named fields, or a record (`additionalProperties` is a schema).
    fn object(&mut self, schema: &Value, value: &Value, path: &str) {
        let Value::Object(object) = value else {
            return;
        };
        if self.missing == Missing::Fault {
            for name in schema["required"].as_array().into_iter().flatten() {
                if let Some(name) = name.as_str()
                    && !object.contains_key(name)
                {
                    self.fault(&format!("{path}.{name}"), "is missing");
                }
            }
        }
        let properties = schema["properties"].as_object();
        let others = &schema["additionalProperties"];
        for (name, field) in object {
            let at = format!("{path}.{name}");
            if let Some(expected) = properties.and_then(|properties| properties.get(name)) {
                self.node(expected, field, &at);
                continue;
            }
            if others.is_object() {
                if let Some(names) = schema.get("propertyNames") {
                    let key = Value::String(name.clone());
                    self.node(names, &key, &format!("{at} (its name)"));
                }
                self.node(others, field, &at);
            } else if others == &Value::Bool(false) || properties.is_some() {
                self.fault(&at, "is a field the contract does not have");
            }
        }
    }
}

/// `2026-01-02T03:04:05.678Z`, with or without seconds and with `Z` or an offset.
fn is_time(text: &str) -> bool {
    static TIME: std::sync::OnceLock<Option<regress::Regex>> = std::sync::OnceLock::new();
    let time = TIME.get_or_init(|| {
        regress::Regex::new(r"^\d{4}-\d\d-\d\dT\d\d:\d\d(:\d\d(\.\d+)?)?(Z|[+-]\d\d:?\d\d)$").ok()
    });
    time.as_ref().is_none_or(|time| time.find(text).is_some())
}
