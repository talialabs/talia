//! Checks a call's arguments as upstream's decoder does, in its words
//! (`decodeAsAdvertised`, `McpHttpServer.ts:711-749`, over Effect's schemas).

use serde_json::{Map, Value};

const MAX_NAMED: usize = 5;
const MAX_NAME_CHARS: usize = 64;

/// The arguments a tool sees, or why it is not called.
pub fn check(schema: &Value, arguments: Map<String, Value>) -> Result<Map<String, Value>, String> {
    let empty = Map::new();
    let properties = schema["properties"].as_object().unwrap_or(&empty);
    let unknown: Vec<&String> = arguments
        .keys()
        .filter(|name| !properties.contains_key(*name))
        .collect();
    if !unknown.is_empty() {
        return Err(unknown_arguments(&unknown, properties));
    }
    let required = |name: &str| {
        let required = schema["required"].as_array();
        required.is_some_and(|names| names.iter().any(|required| required == name))
    };
    let mut problems = Vec::new();
    let mut accepted = Map::new();
    let mut given = arguments;
    for (name, property) in properties {
        let at = format!("[{}]", quoted(name));
        match given.remove(name) {
            None if required(name) => problems.push(format!("Missing key\n  at {at}")),
            None => {}
            // Advertised schemas say nothing about it: `null` is an omission.
            Some(Value::Null) if !required(name) && !allows_null(property) => {}
            Some(value) => {
                find_problems(property, &value, &at, &mut problems);
                accepted.insert(name.clone(), value);
            }
        }
    }
    if problems.is_empty() {
        Ok(accepted)
    } else {
        Err(problems.join("\n"))
    }
}

fn quoted(name: &str) -> String {
    talia_json::stringify(&Value::from(name))
}

fn unknown_arguments(unknown: &[&String], properties: &Map<String, Value>) -> String {
    let named: Vec<String> = unknown
        .iter()
        .take(MAX_NAMED)
        .map(|name| quoted(&cut(name)))
        .collect();
    let more = match unknown.len() - named.len() {
        0 => String::new(),
        more => format!(" and {more} more"),
    };
    let accepted: Vec<&str> = properties.keys().map(String::as_str).collect();
    let accepted = if accepted.is_empty() {
        "none".to_owned()
    } else {
        accepted.join(", ")
    };
    format!(
        "Unknown argument{} {}{more}. Accepted arguments: {accepted}.",
        if unknown.len() == 1 { "" } else { "s" },
        named.join(", ")
    )
}

fn cut(name: &str) -> String {
    name.chars().take(MAX_NAME_CHARS).collect()
}

fn allows_null(schema: &Value) -> bool {
    schema["type"] == "null"
        || schema["anyOf"]
            .as_array()
            .is_some_and(|options| options.iter().any(allows_null))
}

fn find_problems(schema: &Value, value: &Value, at: &str, problems: &mut Vec<String>) {
    let expected = match schema["type"].as_str() {
        Some("string") if !value.is_string() => "string",
        Some("boolean") if !value.is_boolean() => "boolean",
        Some("number" | "integer") if !value.is_number() => "number",
        Some("array") if !value.is_array() => "array",
        Some("object") if !value.is_object() => "object",
        _ => return,
    };
    problems.push(format!("Expected {expected}\n  at {at}"));
}
