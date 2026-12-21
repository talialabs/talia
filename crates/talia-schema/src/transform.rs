//! Rust versions of the functions upstream's transformations run, named by
//! `tools/schema-ast/lib/functions.mjs`.

use serde::{Deserialize, Deserializer};

use crate::ast::{Literal, NodeId};
use crate::issue::Issue;
use crate::value::{Map, Value};
use crate::wire::{CompactShell, RecordIds};
use crate::{base64, date, js, settings};

/// A transformation of a link between two nodes.
#[derive(Deserialize)]
pub(crate) struct Getter {
    /// Whether the transformation is run for a missing value.
    #[serde(default)]
    pub(crate) m: u8,
    #[serde(flatten)]
    pub(crate) transform: Transform,
}

#[derive(Deserialize)]
#[serde(tag = "f", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum Transform {
    Trim,
    TrimAscii,
    TrimCliArgs,
    DecodeDefect,
    EncodeDefect,
    Constant {
        v: Literal,
    },
    Default {
        v: Literal,
    },
    Succeed {
        v: Literal,
    },
    Omit,
    Forbidden {
        message: String,
    },
    /// `catchDecoding` and `catchEncoding`: what a failure turns into, or
    /// nothing. The parser applies it, to the outcome rather than the input.
    Catch {
        #[serde(default, deserialize_with = "present")]
        v: Option<Literal>,
    },
    ToNumber,
    NumberToJson,
    DecodeModelSelection,
    EncodeModelSelection,
    OptionsFromLegacyObject,
    OptionsToLegacyObject,
    FromLegacyMonogram,
    ReceivedProjectIcon,
    DropUndefinedItems,
    DateTimeFromString,
    DateTimeToString,
    Redact,
    Unredact,
    DurationFromMillis,
    DurationToMillis,
    OptionFromTagged,
    OptionToTagged,
    OptionFromNull,
    OptionOrElse {
        v: Literal,
    },
    DecodeFileSize,
    EncodeFileSize {
        max: f64,
    },
    DropUnreadable {
        s: NodeId,
    },
    DropUndefined,
    NullUnreadable {
        s: NodeId,
    },
    NullAbsentOrUnreadable {
        s: NodeId,
    },
    OmitNull,
    OrElse {
        v: Literal,
    },
    DecodeSecretVariable,
    EncodeSecretVariable,
    ConfirmQuitToMode,
    ModeToConfirmQuit,
    LegacyReadAloud,
    DecodeCustomInstructions,
    EncodeCustomInstructions,
    KeepStrings,
    DecodeBase64,
    EncodeBase64,
    MergeDeviceHosts,
    SplitDeviceHosts,
    DecodeSpeechSeconds,
    EncodeSpeechSeconds,
    SpeechBenchmarkTier,
    ExpandRecordIds(RecordIds),
    InternRecordIds(RecordIds),
    ExpandShell(Box<CompactShell>),
    CompactShell(Box<CompactShell>),
    GuestTask,
    GuestSubagent,
    GuestSubagentTask,
    UnknownEvent,
    DropUnknownMembers,
    DropUnknownRows,
    UnknownMember {
        tag: String,
    },
    RecordToSelections,
    SelectionsToRecord,
    ParseJson,
    StringifyJson,
    AtMost {
        max: f64,
    },
    HydrateSettings(settings::Hydrate),
    StripSettings(settings::Strip),
}

/// Tells a `null` constant from none at all.
fn present<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Literal>, D::Error> {
    Literal::deserialize(deserializer).map(Some)
}

fn invalid(expected: &str) -> Issue {
    Issue::InvalidValue {
        expected: Some(expected.to_owned()),
        message: None,
    }
}

/// An object literal.
pub(crate) fn object<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Object(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

/// The properties of an object, for a spread; other values have none.
fn entries(value: Value) -> Map {
    match value {
        Value::Object(entries) => entries,
        _ => Map::new(),
    }
}

/// `const { [key]: taken, ...rest } = map`.
fn take(map: &mut Map, key: &str) -> Value {
    map.shift_remove(key).unwrap_or(Value::Undefined)
}

fn set(map: &mut Map, key: &str, value: Value) {
    map.insert(key.to_owned(), value);
}

/// Sets `key` unless `value` is `undefined`: `...(v === undefined ? {} : { v })`.
fn set_defined(map: &mut Map, key: &str, value: Value) {
    if value.is_defined() {
        set(map, key, value);
    }
}

fn items(value: Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items,
        _ => Vec::new(),
    }
}

fn map_text(value: Value, f: impl Fn(&str) -> &str) -> Value {
    match value {
        Value::String(text) => {
            let kept = f(&text);
            if kept.len() == text.len() {
                Value::String(text)
            } else {
                Value::text(kept)
            }
        }
        other => other,
    }
}

fn trim_ascii(text: &str) -> &str {
    text.trim_matches(|c| c == ' ' || ('\t'..='\r').contains(&c))
}

/// Keeps a trailing backslash-escaped space as part of the last argument.
fn trim_cli_args(text: &str) -> &str {
    let start = js::trim_start(text);
    let trimmed = js::trim_end(start);
    if trimmed.len() < start.len() && trimmed.ends_with('\\') {
        let next = start[trimmed.len()..]
            .chars()
            .next()
            .map_or(0, char::len_utf8);
        &start[..trimmed.len() + next]
    } else {
        trimmed
    }
}

/// `{ message: string, name?, cause? }` as the `Error` it describes.
fn decode_defect(value: Value) -> Value {
    let Value::Object(mut map) = value else {
        return value;
    };
    if map.get("message").and_then(Value::as_str).is_none() {
        return Value::Object(map);
    }
    let mut error = Map::new();
    let name = map
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Error")
        .to_owned();
    set(&mut error, "name", Value::String(name));
    set(&mut error, "message", take(&mut map, "message"));
    if let Some(cause) = map.shift_remove("cause") {
        set(&mut error, "cause", decode_defect(cause));
    }
    Value::Error(Box::new(error))
}

fn encode_defect(value: Value) -> Value {
    match value {
        Value::Error(mut error) => {
            if let Some(cause) = error.get_mut("cause") {
                *cause = encode_defect(std::mem::replace(cause, Value::Undefined));
            }
            Value::Object(*error)
        }
        plain => plain,
    }
}

fn legacy_icon(icon: Value) -> Value {
    if icon.get("kind").as_str() != Some("lucide") {
        return icon;
    }
    let text = match icon.get("monogramText") {
        Value::Undefined | Value::Null => icon.get("monogram"),
        text => text,
    };
    if text.is_defined() {
        object([
            ("kind", Value::text("monogram")),
            ("text", text.clone()),
            ("color", icon.get("color").clone()),
        ])
    } else {
        object([
            ("kind", Value::text("lucide")),
            ("name", icon.get("name").clone()),
            ("color", icon.get("color").clone()),
        ])
    }
}

/// What a transformation may ask of the parser.
pub(crate) trait Decoder {
    /// Whether the node decodes the value, under the default parse options.
    fn accepts(&self, node: NodeId, value: &Value) -> bool;
}

impl Transform {
    /// Runs the transformation on a value, `None` when it is missing. The caller
    /// only passes `None` to the ones that see missing values.
    pub(crate) fn apply(
        &self,
        decoder: &impl Decoder,
        input: Option<Value>,
    ) -> Result<Option<Value>, Issue> {
        let accepted = |node: NodeId, input: &Option<Value>| {
            input.as_ref().is_some_and(|v| decoder.accepts(node, v))
        };
        Ok(match self {
            Self::Omit => None,
            Self::Succeed { v } => Some(v.0.clone()),
            Self::Default { v } => Some(match input {
                None | Some(Value::Undefined) => v.0.clone(),
                Some(value) => value,
            }),
            Self::DropUnreadable { s } => {
                let keep = accepted(*s, &input);
                input.filter(|_| keep)
            }
            Self::NullAbsentOrUnreadable { s } => {
                let keep = accepted(*s, &input);
                Some(input.filter(|_| keep).unwrap_or(Value::Null))
            }
            Self::DropUndefined => input.filter(Value::is_defined),
            Self::OmitNull => input.filter(|v| *v != Value::Null),
            Self::Forbidden { message } => {
                return Err(Issue::Forbidden {
                    message: message.clone(),
                });
            }
            _ => match input {
                None => None,
                Some(value) => Some(self.map(decoder, value)?),
            },
        })
    }

    fn map(&self, decoder: &impl Decoder, value: Value) -> Result<Value, Issue> {
        Ok(match self {
            // Handled by `apply`, or by the parser.
            Self::Omit
            | Self::Succeed { .. }
            | Self::Default { .. }
            | Self::DropUnreadable { .. }
            | Self::NullAbsentOrUnreadable { .. }
            | Self::DropUndefined
            | Self::OmitNull
            | Self::Forbidden { .. }
            | Self::Catch { .. } => value,
            Self::Trim => map_text(value, js::trim),
            Self::TrimAscii => map_text(value, trim_ascii),
            Self::TrimCliArgs => map_text(value, trim_cli_args),
            Self::DecodeDefect => decode_defect(value),
            Self::EncodeDefect => encode_defect(value),
            Self::Constant { v } => v.0.clone(),
            Self::ToNumber => match value {
                Value::String(text) => Value::Number(js::to_number(&text)),
                other => other,
            },
            Self::NumberToJson => match value {
                Value::Number(n) if !n.is_finite() => Value::String(js::number_to_string(n)),
                other => other,
            },
            Self::DecodeModelSelection => {
                let instance = match value.get("instanceId") {
                    Value::Undefined => match value.get("provider") {
                        provider @ Value::String(_) => provider,
                        _ => &Value::Undefined,
                    },
                    instance => instance,
                };
                let mut out = entries(object([
                    ("instanceId", instance.clone()),
                    ("model", value.get("model").clone()),
                ]));
                let options = value.get("options");
                if !matches!(options, Value::Undefined | Value::Null) {
                    set(&mut out, "options", options.clone());
                }
                Value::Object(out)
            }
            Self::EncodeModelSelection => {
                let mut out = entries(object([
                    ("instanceId", value.get("instanceId").clone()),
                    ("model", value.get("model").clone()),
                ]));
                set_defined(&mut out, "options", value.get("options").clone());
                Value::Object(out)
            }
            Self::OptionsFromLegacyObject => Value::Array(
                entries(value)
                    .into_iter()
                    .filter_map(|(key, entry)| {
                        let id = js::trim(&key);
                        let entry = match entry {
                            Value::String(text) => {
                                let text = js::trim(&text);
                                (!text.is_empty()).then(|| Value::text(text))?
                            }
                            flag @ Value::Bool(_) => flag,
                            _ => return None,
                        };
                        (!id.is_empty())
                            .then(|| object([("id", Value::text(id)), ("value", entry)]))
                    })
                    .collect(),
            ),
            Self::OptionsToLegacyObject => Value::object(
                items(value)
                    .iter()
                    .filter_map(|selection| {
                        let id = selection.get("id").as_str()?.to_owned();
                        Some((id, selection.get("value").clone()))
                    })
                    .collect(),
            ),
            Self::FromLegacyMonogram => legacy_icon(value),
            Self::ReceivedProjectIcon => match value {
                Value::UnknownMember(_) => Value::Null,
                icon => legacy_icon(icon),
            },
            Self::DropUndefinedItems => {
                let mut kept = items(value);
                kept.retain(Value::is_defined);
                Value::Array(kept)
            }
            Self::DateTimeFromString => value
                .as_str()
                .and_then(date::date_time_from_string)
                .map(Value::DateTime)
                .ok_or_else(|| invalid("a valid UTC DateTime string"))?,
            Self::DateTimeToString | Self::DurationToMillis | Self::OptionToTagged => {
                value.to_plain()
            }
            Self::Redact => Value::Redacted(Box::new(value)),
            Self::Unredact => match value {
                Value::Redacted(inner) => *inner,
                other => other,
            },
            Self::DurationFromMillis => Value::Duration(duration_millis(value.number())),
            Self::OptionFromTagged => Value::Option(match value.get("_tag").as_str() {
                Some("None") => None,
                _ => Some(Box::new(value.get("value").clone())),
            }),
            Self::OptionFromNull => Value::Option(match value {
                Value::Null => None,
                some => Some(Box::new(some)),
            }),
            Self::OptionOrElse { v } => match value {
                Value::Option(Some(some)) => *some,
                _ => v.0.clone(),
            },
            Self::DecodeFileSize => {
                let mut file = entries(value);
                let full = take(&mut file, "fullSizeBytes");
                let size = match full {
                    Value::Undefined | Value::Null => {
                        file.get("sizeBytes").cloned().unwrap_or(Value::Undefined)
                    }
                    full => full,
                };
                set(&mut file, "sizeBytes", size);
                Value::Object(file)
            }
            Self::EncodeFileSize { max } => {
                let size = value.get("sizeBytes").number();
                if size > *max {
                    let mut file = entries(value);
                    set(&mut file, "sizeBytes", Value::Number(*max));
                    set(&mut file, "fullSizeBytes", Value::Number(size));
                    Value::Object(file)
                } else {
                    value
                }
            }
            Self::NullUnreadable { s } => {
                if decoder.accepts(*s, &value) {
                    value
                } else {
                    Value::Null
                }
            }
            Self::OrElse { v } => {
                if value.is_truthy() {
                    value
                } else {
                    v.0.clone()
                }
            }
            Self::DecodeSecretVariable => {
                let mut variable = entries(value);
                let secret = take(&mut variable, "secret");
                if secret.is_defined() {
                    set(&mut variable, "value", secret);
                    set(&mut variable, "sensitive", Value::Bool(true));
                }
                Value::Object(variable)
            }
            Self::EncodeSecretVariable => {
                let mut variable = entries(value);
                let secret = take(&mut variable, "value");
                if matches!(secret, Value::String(_)) {
                    set(&mut variable, "value", secret);
                } else {
                    set(&mut variable, "value", Value::text(""));
                    set(&mut variable, "secret", secret);
                }
                Value::Object(variable)
            }
            Self::ConfirmQuitToMode => {
                Value::text(if value.is_truthy() { "hold" } else { "direct" })
            }
            Self::ModeToConfirmQuit => Value::Bool(value.as_str() == Some("hold")),
            Self::LegacyReadAloud => match value.as_str() {
                Some("chatgpt" | "openai") => Value::text("off"),
                _ => value,
            },
            Self::DecodeCustomInstructions => {
                let custom = value.as_str().is_some_and(|s| !s.is_empty());
                object([
                    (
                        "mode",
                        Value::text(if custom { "custom" } else { "repo_conventions" }),
                    ),
                    ("customInstructions", value),
                    ("followChangeRequestTemplates", Value::Bool(true)),
                ])
            }
            Self::EncodeCustomInstructions => value.get("customInstructions").clone(),
            Self::KeepStrings => {
                let mut kept = items(value);
                kept.retain(|v| matches!(v, Value::String(_)));
                Value::Array(kept)
            }
            Self::DecodeBase64 => value
                .as_str()
                .and_then(base64::decode)
                .map(Value::Bytes)
                .ok_or_else(|| invalid("a valid Base64 string"))?,
            Self::EncodeBase64 => match value {
                Value::Bytes(bytes) => Value::String(base64::encode(&bytes)),
                Value::String(text) => Value::String(base64::encode(text.as_bytes())),
                other => other,
            },
            Self::MergeDeviceHosts => {
                let mut state = entries(value);
                let eas = items(take(&mut state, "easHosts"));
                let simlock = items(take(&mut state, "simlockHosts"));
                let mut hosts = items(state.get("hosts").cloned().unwrap_or(Value::Undefined));
                hosts.extend(eas);
                hosts.extend(simlock);
                set(&mut state, "hosts", Value::Array(hosts));
                Value::Object(state)
            }
            Self::SplitDeviceHosts => {
                let hosts = items(value.get("hosts").clone());
                let of = |kinds: &[&str]| {
                    Value::Array(
                        hosts
                            .iter()
                            .filter(|h| h.get("kind").as_str().is_some_and(|k| kinds.contains(&k)))
                            .cloned()
                            .collect(),
                    )
                };
                let mut state = entries(value);
                set(&mut state, "hosts", of(&["local", "ssh"]));
                set(&mut state, "easHosts", of(&["eas"]));
                set(&mut state, "simlockHosts", of(&["simlock"]));
                Value::Object(state)
            }
            Self::DecodeSpeechSeconds => {
                let seconds = match value.get("secondsPer30s") {
                    accelerated @ (Value::Number(_) | Value::Null) => {
                        let mut seconds = entries(object([("accelerated", accelerated.clone())]));
                        set_defined(&mut seconds, "cpu", value.get("cpuSecondsPer30s").clone());
                        Value::Object(seconds)
                    }
                    other => other.clone(),
                };
                object([
                    ("accuracy", value.get("accuracy").clone()),
                    ("secondsPer30s", seconds),
                ])
            }
            Self::EncodeSpeechSeconds => {
                let seconds = value.get("secondsPer30s");
                let mut out = entries(object([
                    ("accuracy", value.get("accuracy").clone()),
                    ("secondsPer30s", seconds.get("accelerated").clone()),
                ]));
                set_defined(&mut out, "cpuSecondsPer30s", seconds.get("cpu").clone());
                Value::Object(out)
            }
            Self::SpeechBenchmarkTier => {
                let tier = match value.get("benchmarkTier") {
                    Value::Undefined | Value::Null => {
                        let acceleration = value.get("acceleration").as_str();
                        let cpu = acceleration == Some("cpu")
                            || (acceleration == Some("auto")
                                && value
                                    .get("gpuDevices")
                                    .as_array()
                                    .is_some_and(<[_]>::is_empty));
                        Value::text(if cpu { "cpu" } else { "accelerated" })
                    }
                    tier => tier.clone(),
                };
                let mut status = entries(value);
                set(&mut status, "benchmarkTier", tier);
                Value::Object(status)
            }
            Self::ExpandRecordIds(wire) => wire.expand(value),
            Self::InternRecordIds(wire) => wire.intern(value),
            Self::ExpandShell(wire) => wire.expand(value),
            Self::CompactShell(wire) => wire.compact(value),
            Self::GuestTask => {
                let mut out = entries(object([("taskId", value.get("taskId").clone())]));
                for key in ["runId", "description", "parentTaskId"] {
                    set_defined(&mut out, key, value.get(key).clone());
                }
                set(&mut out, "kind", Value::text("background_task"));
                Value::Object(out)
            }
            Self::GuestSubagent => {
                let mut out = entries(object([("kind", Value::text("subagent"))]));
                set_defined(
                    &mut out,
                    "childThreadId",
                    value.get("childThreadId").clone(),
                );
                Value::Object(out)
            }
            Self::GuestSubagentTask => {
                let mut out = entries(object([
                    ("kind", Value::text("background_task")),
                    ("work", Value::text("subagent")),
                ]));
                set_defined(
                    &mut out,
                    "childThreadId",
                    value.get("childThreadId").clone(),
                );
                Value::Object(out)
            }
            Self::UnknownEvent => object([
                ("kind", Value::text("unknown-event")),
                ("sequence", value.get("sequence").clone()),
                ("eventType", value.get("event").get("type").clone()),
            ]),
            Self::DropUnknownMembers => {
                let mut kept = items(value);
                kept.retain(|v| !matches!(v, Value::UnknownMember(_)));
                Value::Array(kept)
            }
            Self::DropUnknownRows => {
                let mut kept = items(value);
                kept.retain(|v| !matches!(v.get("item"), Value::UnknownMember(_)));
                Value::Array(kept)
            }
            Self::UnknownMember { tag } => {
                let name = value.get(tag).clone();
                Value::UnknownMember(Box::new((tag.clone(), name)))
            }
            Self::RecordToSelections => Value::Array(
                entries(value)
                    .into_iter()
                    .map(|(id, value)| object([("id", Value::String(id)), ("value", value)]))
                    .collect(),
            ),
            Self::SelectionsToRecord => Value::object(
                items(value)
                    .iter()
                    .filter_map(|selection| {
                        let id = selection.get("id").as_str()?.to_owned();
                        Some((id, selection.get("value").clone()))
                    })
                    .collect(),
            ),
            Self::ParseJson => value
                .as_str()
                .and_then(|text| talia_json::parse(text).ok())
                .map(|json| Value::from_json(&json))
                .ok_or_else(|| invalid("a valid JSON string"))?,
            Self::StringifyJson => js::stringify(&value)
                .map(Value::String)
                .ok_or_else(|| invalid("a JSON-serializable value"))?,
            Self::AtMost { max } => {
                let n = value.number();
                Value::Number(if n.is_nan() { n } else { n.min(*max) })
            }
            Self::HydrateSettings(wire) => wire.apply(value),
            Self::StripSettings(wire) => wire.apply(value),
        })
    }
}

/// `Duration.toMillis(Duration.millis(n))`: fractions are kept to a nanosecond.
fn duration_millis(n: f64) -> f64 {
    if n.is_nan() || n == 0.0 {
        0.0
    } else if !n.is_finite() || n.fract() == 0.0 {
        n
    } else {
        (n * 1e6).round() / 1e6
    }
}
