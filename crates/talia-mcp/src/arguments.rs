//! Checks a call's arguments as upstream's decoder does, in its words
//! (`decodeAsAdvertised`, `McpHttpServer.ts:711-749`, over Effect's schemas).
//!
//! The schema agents are shown says which arguments are kept. It merges the
//! shapes of a union, so upstream's own schema has the last word on what is
//! refused. What that cannot say is the tool's to check.

use std::collections::BTreeSet;

use serde_json::{Map, Value};
use talia_prims::js;

use crate::catalogue::Definition;
use crate::thread_group;

const MAX_NAMED: usize = 5;
const MAX_NAME_CHARS: usize = 64;
/// `PROVIDER_SEND_TURN_MAX_IMAGE_BYTES`
const MAX_IMAGE_BYTES: f64 = 10_485_760.0;
/// `PROVIDER_SEND_TURN_MAX_FILE_BYTES`
const MAX_FILE_BYTES: f64 = 52_428_800.0;
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
/// `OrchestratorMcpClientRequestId`.
const MAX_REQUEST_ID: usize = 256;

impl Definition {
    /// The arguments the tool sees, or why it is not called.
    pub fn check(&self, mut arguments: Map<String, Value>) -> Result<Map<String, Value>, String> {
        // OpenCode writes a nested union as its JSON text
        // (`OrchestratorMcpSchedule`).
        if self.name == "schedule_task"
            && let Some(Value::String(text)) = arguments.get("schedule")
            && let Ok(schedule @ Value::Object(_)) = serde_json::from_str(text)
        {
            arguments.insert("schedule".to_owned(), schedule);
        }
        let empty = Map::new();
        let properties = self.input_schema["properties"].as_object();
        let properties = properties.unwrap_or(&empty);
        let unknown: Vec<&String> = arguments
            .keys()
            .filter(|name| !properties.contains_key(*name))
            .collect();
        if !unknown.is_empty() {
            return Err(unknown_arguments(&unknown, properties));
        }
        let mut upstreams = arguments.clone();
        upstreams.retain(|name, _| !self.added.contains(name));
        if let Some(refused) = refusal(&self.name, upstreams) {
            return Err(refused);
        }
        // Their elements are a union, which the advertised schema shows as one object.
        if self.name.starts_with("t3_widget_") {
            return decoded(&self.name, arguments);
        }
        // The last argument of this tool is decoded by hand.
        let group = match self.name.as_str() {
            "t3_thread_group" => arguments
                .shift_remove("group")
                .filter(|group| !group.is_null()),
            _ => None,
        };
        // The advertised schema merges the two variants of an upload: only an
        // image's MIME type is from a list. A file's is taken out of the check.
        let file_type = arguments
            .get_mut("upload")
            .filter(|_| self.name == "t3_attachment_prepare_upload")
            .filter(|upload| upload["type"] == "file")
            .and_then(|upload| upload.get_mut("mimeType"))
            .filter(|mime| mime.as_str().is_some_and(is_file_type))
            .map(|mime| std::mem::replace(mime, Value::from("image/png")));
        let image = self.image_upload(&arguments);
        let mut check = Check {
            definition: self,
            problems: Vec::new(),
            image: image.is_some(),
        };
        let schema = image.as_ref().unwrap_or(&self.input_schema);
        let mut accepted = check.object(schema, arguments, "", "");
        if let Some(group) = group {
            let group = thread_group::decode(group, &mut check.problems);
            accepted.insert("group".to_owned(), group);
        }
        if self.name == "create_threads" {
            long_texts(&accepted, &mut check.problems);
        }
        if let Some(given) = file_type
            && let Some(mime) = accepted
                .get_mut("upload")
                .and_then(|it| it.get_mut("mimeType"))
        {
            *mime = given;
        }
        if check.problems.is_empty() {
            Ok(accepted)
        } else {
            Err(check.problems.join("\n"))
        }
    }

    /// The two kinds of uploads are shown as one object, but an upload without
    /// `type`, or with "image", is an image and nothing else
    /// (`ImageAttachmentCreateUploadUrlInput`): the schema of just that.
    fn image_upload(&self, arguments: &Map<String, Value>) -> Option<Value> {
        let upload = arguments.get("upload")?.as_object()?;
        if self.name != "t3_attachment_prepare_upload"
            || upload.get("type").is_some_and(|it| it != "image")
        {
            return None;
        }
        let mut schema = self.input_schema.clone();
        let image = &mut schema["properties"]["upload"];
        (image["required"].as_array_mut()?).retain(|name| name != "type");
        for name in ["mimeType", "sizeBytes"] {
            let listed = image["properties"][name]["anyOf"][0].take();
            image["properties"][name] = listed;
        }
        Some(schema)
    }
}

/// Why upstream's own schema refuses the arguments as they were given. A tool
/// upstream has no schema for is not refused here.
fn refusal(tool: &str, arguments: Map<String, Value>) -> Option<String> {
    let schema = talia_schema::schema(&format!("mcp:{tool}:parameters"))?;
    let refused = schema.decode(&Value::Object(arguments)).err();
    refused.map(|error| error.message())
}

/// The arguments as upstream's own schema decodes them, or its words.
fn decoded(tool: &str, arguments: Map<String, Value>) -> Result<Map<String, Value>, String> {
    let schema = talia_schema::schema(&format!("mcp:{tool}:parameters"))
        .ok_or_else(|| format!("No schema for the arguments of {tool}."))?;
    match schema.decode(&Value::Object(arguments)) {
        Ok(Value::Object(arguments)) => Ok(arguments),
        Ok(_) => Ok(Map::new()),
        Err(error) => Err(error.message()),
    }
}

/// A file upload's MIME type as upstream decodes it.
fn is_file_type(mime: &str) -> bool {
    let trimmed = js::trim(mime);
    !trimmed.is_empty() && js::utf16_len(trimmed) <= 100
}

/// `ProviderOptionSelection`.
fn is_choice(choice: &Value) -> bool {
    let text = |value: &Value| value.as_str().is_some_and(|it| !js::trim(it).is_empty());
    text(&choice["id"]) && (text(&choice["value"]) || choice["value"].is_boolean())
}

/// The lengths a decoder of `create_threads` allows, which its advertised
/// schema leaves out (`OrchestratorMcpPrompt`, `OrchestratorMcpTitle`).
fn long_texts(arguments: &Map<String, Value>, problems: &mut Vec<String>) {
    let threads = arguments.get("threads").and_then(Value::as_array);
    for (index, thread) in threads.into_iter().flatten().enumerate() {
        for (key, max) in [("prompt", 120_000), ("title", 512)] {
            let text = thread[key].as_str().map(js::trim);
            if text.is_some_and(|text| js::utf16_len(text) > max) {
                problems.push(format!(
                    "Expected a value with a length of at most {max}\n  at [\"threads\"][{index}][\"{key}\"]"
                ));
            }
        }
    }
}

fn is_field_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && name.len() <= 32
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A web page a secret card may open (`secretRequestPageUrl`).
fn is_page(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| {
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some_and(|host| !host.is_empty())
    })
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

/// `cutText`: never half of a character.
fn cut(name: &str) -> String {
    if js::utf16_len(name) <= MAX_NAME_CHARS {
        return name.to_owned();
    }
    let mut left = MAX_NAME_CHARS;
    let kept = name.chars().take_while(|c| {
        let fits = c.len_utf16() <= left;
        left = left.saturating_sub(c.len_utf16());
        fits
    });
    format!("{}…", kept.collect::<String>())
}

fn options(schema: &Value) -> Option<&Vec<Value>> {
    let options = schema["anyOf"].as_array();
    options.or_else(|| schema["oneOf"].as_array())
}

fn allows_null(schema: &Value) -> bool {
    // A schema that says nothing is any JSON value, and `null` is one.
    schema.as_object().is_some_and(Map::is_empty)
        || schema["type"] == "null"
        || options(schema).is_some_and(|it| it.iter().any(allows_null))
}

/// Whether a value is of the kind a schema is about, before its details.
fn is_of_kind(schema: &Value, value: &Value) -> bool {
    if let Some(options) = options(schema) {
        return options.iter().any(|option| is_of_kind(option, value));
    }
    match schema["type"].as_str() {
        Some("string") => value.is_string(),
        Some("boolean") => value.is_boolean(),
        Some("number" | "integer") => value.is_number(),
        Some("array") => value.is_array(),
        Some("object") => value.is_object(),
        Some("null") => value.is_null(),
        _ => true,
    }
}

/// Whether a value is tried against an option of a union, as Effect picks them
/// (`getCandidateIndex`): an object with a required member of one value only
/// when it has that value, any other option for every value of its kind.
fn can_be(option: &Value, value: &Value) -> bool {
    is_of_kind(option, value)
        && match (tag(option), value) {
            (Some((name, wanted, true)), Value::Object(object)) => object.get(name) == Some(wanted),
            _ => true,
        }
}

/// The member that says which option of a union an object is.
fn tag(schema: &Value) -> Option<(&String, &Value, bool)> {
    let properties = schema["properties"].as_object()?;
    let (name, only) = properties.iter().find_map(|(name, property)| {
        let values = property["enum"].as_array()?;
        (values.len() == 1).then(|| (name, &values[0]))
    })?;
    Some((name, only, is_required(schema, name)))
}

fn is_required(schema: &Value, name: &str) -> bool {
    let required = schema["required"].as_array();
    required.is_some_and(|names| names.iter().any(|required| required == name))
}

fn names(schema: &Value) -> String {
    if let Some(options) = options(schema) {
        let options: Vec<String> = options.iter().map(names).collect();
        return options.join(" | ");
    }
    if let Some(values) = schema["enum"].as_array() {
        let values: Vec<String> = values.iter().map(talia_json::stringify).collect();
        return values.join(" | ");
    }
    if schema["type"] == "object"
        && let Some((name, value, required)) = tag(schema)
    {
        let mark = if required { "" } else { "?" };
        let value = talia_json::stringify(value);
        return format!("{{ readonly {}{mark}: {value}, ... }}", quoted(name));
    }
    match schema["type"].as_str() {
        Some("integer") => "number".to_owned(),
        Some(kind) => kind.to_owned(),
        None => "unknown".to_owned(),
    }
}

struct Check<'a> {
    definition: &'a Definition,
    problems: Vec<String>,
    /// Whether the attachment or upload being looked at is an image, not a file.
    image: bool,
}

impl Check<'_> {
    fn expected(&mut self, what: &str, at: &str) {
        self.problems.push(format!("Expected {what}\n  at {at}"));
    }

    /// `at` is where the object is; `kind` is that with every index left out.
    fn object(
        &mut self,
        schema: &Value,
        mut given: Map<String, Value>,
        at: &str,
        kind: &str,
    ) -> Map<String, Value> {
        // An object that names no fields is a record: it keeps every key.
        if !schema["properties"].is_object() && schema.get("additionalProperties").is_none() {
            return given;
        }
        let mut accepted = Map::new();
        for (name, property) in schema["properties"].as_object().into_iter().flatten() {
            let at = format!("{at}[{}]", quoted(name));
            let kind = format!("{kind}[{}]", quoted(name));
            let required = is_required(schema, name);
            let nullable = !required && !self.definition.not_null.contains(&kind);
            match given.shift_remove(name) {
                None if required => self.problems.push(format!("Missing key\n  at {at}")),
                None => {}
                // Advertised schemas say nothing about it: `null` is an omission.
                Some(Value::Null) if nullable && !allows_null(property) => {}
                Some(value) => {
                    let value = self.value(property, value, nullable, &at, &kind);
                    accepted.insert(name.clone(), value);
                }
            }
        }
        if let Some(rest) = schema.get("additionalProperties") {
            for (name, value) in given {
                let at = format!("{at}[{}]", quoted(&name));
                let value = match rest.is_object() {
                    true => self.value(rest, value, false, &at, kind),
                    false => value,
                };
                accepted.insert(name, value);
            }
        }
        accepted
    }

    fn value(
        &mut self,
        schema: &Value,
        value: Value,
        nullable: bool,
        at: &str,
        kind: &str,
    ) -> Value {
        // A model's options are a list of choices, or the object older clients
        // wrote; the advertised schema shows only the object.
        if kind.ends_with(r#"["modelSelection"]["options"]"#)
            && value
                .as_array()
                .is_some_and(|list| list.iter().all(is_choice))
        {
            return value;
        }
        // The two kinds of attachments are shown as one.
        if kind.ends_with(r#"["attachments"][]["sizeBytes"]"#) {
            let least = if self.image { 0.0 } else { 1.0 };
            let most = if self.image {
                MAX_IMAGE_BYTES
            } else {
                MAX_FILE_BYTES
            };
            return self.size(value, &[least], most, at);
        }
        // An image upload's: `NonNegativeInt`, then from 1, each its own check.
        if kind == r#"["upload"]["sizeBytes"]"# && self.image {
            return self.size(value, &[0.0, 1.0], MAX_IMAGE_BYTES, at);
        }
        if !is_of_kind(schema, &value) {
            let or_null = if nullable { " | null" } else { "" };
            self.expected(&format!("{}{or_null}", names(schema)), at);
            return value;
        }
        if let Some(options) = options(schema) {
            return self.option(schema, options, value, at, kind);
        }
        if let Some(values) = schema["enum"].as_array() {
            if !values.contains(&value) {
                self.expected(&names(schema), at);
            }
            return value;
        }
        match value {
            Value::String(text) => {
                self.text(schema, &text, at, kind);
                self.unsaid(&text, at, kind);
                Value::String(text)
            }
            Value::Number(number) => {
                self.number(schema, number.as_f64().unwrap_or(f64::NAN), at);
                Value::Number(number)
            }
            Value::Array(items) => {
                self.length(schema, "Items", items.len(), at);
                let before = self.problems.len();
                let item_kind = format!("{kind}[]");
                let items = items.into_iter().enumerate().map(|(index, item)| {
                    self.value(
                        &schema["items"],
                        item,
                        false,
                        &format!("{at}[{index}]"),
                        &item_kind,
                    )
                });
                let items: Vec<Value> = items.collect();
                if self.problems.len() == before {
                    self.unique_names(&items, at, kind);
                }
                Value::Array(items)
            }
            Value::Object(object) => {
                if kind.ends_with(r#"["attachments"][]"#) {
                    self.image = object.get("type").is_some_and(|it| it == "image");
                }
                Value::Object(self.object(schema, object, at, kind))
            }
            value => value,
        }
    }

    /// A union: the value is tried against each option it can be, and the
    /// first that takes it is what it is. When none does, each says why.
    fn option(
        &mut self,
        schema: &Value,
        options: &[Value],
        value: Value,
        at: &str,
        kind: &str,
    ) -> Value {
        let mut candidates = options.iter().filter(|option| can_be(option, &value));
        let Some(mut option) = candidates.next() else {
            self.expected(&names(schema), at);
            return value;
        };
        let before = self.problems.len();
        for next in candidates {
            let tried = self.problems.len();
            let taken = self.value(option, value.clone(), false, at, kind);
            if self.problems.len() == tried {
                self.problems.truncate(before);
                return taken;
            }
            option = next;
        }
        let tried = self.problems.len();
        let taken = self.value(option, value, false, at, kind);
        if self.problems.len() == tried {
            self.problems.truncate(before);
        }
        taken
    }

    fn text(&mut self, schema: &Value, text: &str, at: &str, kind: &str) {
        let trimmed = js::trim(text);
        if trimmed.is_empty() && self.definition.non_blank.iter().any(|path| path == kind) {
            self.expected("a non-blank string", at);
        }
        // The only pattern that says this; the others are not checked.
        let trims = schema["pattern"]
            .as_str()
            .is_some_and(|it| it.starts_with(r"^\S[\s\S]*\S$"));
        if trims && trimmed != text {
            self.expected("a string with no leading or trailing whitespace", at);
        }
        self.length(schema, "Length", js::utf16_len(text), at);
    }

    /// What upstream's decoder checks of a text and its advertised schema
    /// does not say.
    fn unsaid(&mut self, text: &str, at: &str, kind: &str) {
        // A pasted secret is kept as it is.
        if self.definition.name == "request_secret" && kind == r#"["value"]"# && text.is_empty() {
            self.expected("a non-empty string", at);
        }
        let text = js::trim(text);
        self.attachment_text(text, at, kind);
        if kind == r#"["clientRequestId"]"# && js::utf16_len(text) > MAX_REQUEST_ID {
            self.expected("a value with a length of at most 256", at);
        }
        if self.definition.name != "request_secret" {
            return;
        }
        match kind {
            r#"["url"]"# if !is_page(text) => {
                self.expected("an http(s) URL", at);
            }
            r#"["fields"][]["name"]"# if !is_field_name(text) => {
                self.expected(
                    "a string matching the RegExp ^[A-Za-z][A-Za-z0-9_]{0,31}$",
                    at,
                );
            }
            _ => {}
        }
    }

    /// The limits of an attachment (`McpAttachmentInput`). The web app opens no
    /// thread with a message whose attachment breaks one.
    fn attachment_text(&mut self, text: &str, at: &str, kind: &str) {
        let (max, pattern, fits) = match kind.split_once(r#"["attachments"][]"#) {
            Some(("", r#"["id"]"#)) => {
                let fits = |it: u8| it.is_ascii_alphanumeric() || matches!(it, b'_' | b'-');
                let fits = !text.is_empty() && text.bytes().all(fits);
                (128, r"^[a-z0-9_-]+$", fits)
            }
            Some(("", r#"["name"]"#)) => (255, "", true),
            Some(("", r#"["mimeType"]"#)) => {
                let start = text.as_bytes().get(..6);
                let fits = start.is_some_and(|it| it.eq_ignore_ascii_case(b"image/"));
                (100, r"^image\/", fits || !self.image)
            }
            _ => return,
        };
        if js::utf16_len(text) > max {
            self.expected(&format!("a value with a length of at most {max}"), at);
        }
        if !fits {
            self.expected(&format!("a string matching the RegExp {pattern}"), at);
        }
    }

    /// A size in bytes, each of its bounds a check of its own.
    fn size(&mut self, value: Value, floors: &[f64], most: f64, at: &str) -> Value {
        match value.as_f64() {
            None => self.expected("number", at),
            Some(size) => {
                if size.fract() != 0.0 || size.abs() > MAX_SAFE_INTEGER {
                    self.expected("an integer", at);
                }
                for least in floors.iter().filter(|least| size < **least) {
                    self.expected(&format!("a value greater than or equal to {least}"), at);
                }
                if size > most {
                    self.expected(&format!("a value less than or equal to {most}"), at);
                }
            }
        }
        value
    }

    fn unique_names(&mut self, items: &[Value], at: &str, kind: &str) {
        if self.definition.name != "request_secret" || kind != r#"["fields"]"# {
            return;
        }
        let names = items.iter().filter_map(|item| item["name"].as_str());
        let distinct: BTreeSet<&str> = names.map(js::trim).collect();
        if distinct.len() != items.len() {
            self.problems
                .push(format!("Field names must be unique.\n  at {at}"));
        }
    }

    fn length(&mut self, schema: &Value, of: &str, length: usize, at: &str) {
        let limit = |name: String| schema[name].as_u64();
        let length = u64::try_from(length).unwrap_or(u64::MAX);
        if let Some(min) = limit(format!("min{of}")).filter(|min| length < *min) {
            self.expected(&format!("a value with a length of at least {min}"), at);
        }
        if let Some(max) = limit(format!("max{of}")).filter(|max| length > *max) {
            self.expected(&format!("a value with a length of at most {max}"), at);
        }
    }

    fn number(&mut self, schema: &Value, number: f64, at: &str) {
        if schema["type"] == "integer" && (number.fract() != 0.0 || number.abs() > MAX_SAFE_INTEGER)
        {
            self.expected("an integer", at);
        }
        let limit = |name: &str| schema[name].as_f64();
        if let (Some(min), Some(max)) = (limit("minimum"), limit("maximum")) {
            if number < min || number > max {
                self.expected(&format!("a value between {min} and {max}"), at);
            }
            return;
        }
        if let Some(min) = limit("exclusiveMinimum").filter(|min| number <= *min) {
            self.expected(&format!("a value greater than {min}"), at);
        }
        if let Some(min) = limit("minimum").filter(|min| number < *min) {
            self.expected(&format!("a value greater than or equal to {min}"), at);
        }
        if let Some(max) = limit("maximum").filter(|max| number > *max) {
            self.expected(&format!("a value less than or equal to {max}"), at);
        }
        if let Some(max) = limit("exclusiveMaximum").filter(|max| number >= *max) {
            self.expected(&format!("a value less than {max}"), at);
        }
    }
}
