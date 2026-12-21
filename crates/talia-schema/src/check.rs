//! Effect's built-in checks, and upstream's hand-written predicates.

use std::collections::HashSet;

use serde::Deserialize;
use talia_json::utf16::lone_surrogate;
use unicode_normalization::UnicodeNormalization;
use url::Url;

use crate::ast::{CheckKind, Pattern};
use crate::value::Value;
use crate::{date, js};

/// The outcome of a predicate, as `Schema.makeFilter` reads its return value.
pub(crate) enum Verdict {
    Pass,
    Fail,
    Message(String),
}

impl From<bool> for Verdict {
    fn from(passed: bool) -> Self {
        if passed { Self::Pass } else { Self::Fail }
    }
}

/// `predicate || "message"`.
fn or_message(passed: bool, message: &str) -> Verdict {
    if passed {
        Verdict::Pass
    } else {
        Verdict::Message(message.to_owned())
    }
}

/// The predicates `tools/schema-ast/lib/functions.mjs` names.
#[derive(Deserialize)]
#[serde(tag = "f", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum Predicate {
    NonBlank,
    ReservedMcpServerName {
        names: Vec<String>,
    },
    NonBlankAscii,
    CitationRange,
    NoHoles,
    AccessibilityTreeLimits {
        nodes: usize,
        chars: usize,
    },
    UniqueSpellings,
    UniqueHostIds,
    HostIdNotLocal,
    IdleBelowSessionMinutes,
    BareHttpUrl,
    ViewportArea {
        max: f64,
    },
    ShortcutHasModifier,
    CompactConfigHasSettings,
    JsonSizeAtMost {
        max: usize,
    },
    LineRange,
    IndexRange,
    HttpUrl,
    ExcludesPattern(Pattern),
    KnownKindDecodesInFull {
        known: Vec<String>,
    },
    UniqueContextIds,
    SerializedSizeAtMost {
        max: usize,
    },
    UnknownTag {
        known: Vec<String>,
        tag: String,
    },
    KnownEventDecodesInFull {
        events: Vec<String>,
        items: Vec<String>,
        tag: String,
    },
    KeyCountAtMost {
        max: usize,
    },
    HttpsHost,
    TurnCountRange,
    SingleLineTag,
    RecoveryUpdate,
    PairedSurrogates,
    IsoWithOffset,
    WebhookDedupeTemplate,
    Always,
    SecretRequestPageUrl,
    UniqueFieldNames,
    NonEmptyLength,
    PreviewClickTarget,
    PreviewNavigateTarget,
    PreviewOpenTab,
    PreviewResize {
        max: f64,
    },
    PreviewScroll,
    ExactlyOneSelectorOrLocator,
    AtMostOneSelectorOrLocator,
    PreviewWaitFor,
    AttachmentLimit {
        count: usize,
        image_bytes: f64,
        image_types: Vec<String>,
    },
    RelayDevicePlatform,
    PlainWriteAbort,
    RenameNeedsTitle,
    UnknownArguments {
        accepted: Vec<String>,
        text: String,
        named: usize,
        chars: usize,
    },
}

/// Runs a check that is not a group.
pub(crate) fn run(kind: &CheckKind, value: &Value) -> Verdict {
    let number = value.number();
    match kind {
        CheckKind::MaxLength { n } => (length(value) as f64 <= *n).into(),
        CheckKind::MinLength { n } => (length(value) as f64 >= *n).into(),
        CheckKind::MaxCodePoints { n } => (code_points(value) as f64 <= *n).into(),
        CheckKind::MinCodePoints { n } => (code_points(value) as f64 >= *n).into(),
        CheckKind::MaxProperties { n } => (key_count(value) as f64 <= *n).into(),
        CheckKind::Int => (number.fract() == 0.0 && number.abs() <= 9_007_199_254_740_991.0).into(),
        CheckKind::Finite => number.is_finite().into(),
        CheckKind::Trimmed => value.as_str().is_none_or(|s| js::trim(s) == s).into(),
        CheckKind::Pattern(pattern) => value.as_str().is_none_or(|s| pattern.matches(s)).into(),
        // Effect orders NaN below every number.
        CheckKind::Between {
            min,
            max,
            xmin,
            xmax,
        } => {
            let above = if *xmin { number > *min } else { number >= *min };
            let below = number.is_nan() || if *xmax { number < *max } else { number <= *max };
            (above && below).into()
        }
        CheckKind::GreaterThan { n } => (number > *n).into(),
        CheckKind::AtLeast { n } => (number >= *n).into(),
        CheckKind::LessThan { n } => (number.is_nan() || number < *n).into(),
        CheckKind::AtMost { n } => (number.is_nan() || number <= *n).into(),
        CheckKind::Group { .. } => Verdict::Pass,
        CheckKind::Custom(predicate) => predicate.run(value),
    }
}

fn length(value: &Value) -> usize {
    match value {
        Value::String(text) => js::length(text),
        Value::Array(items) => items.len(),
        _ => 0,
    }
}

fn code_points(value: &Value) -> usize {
    value.as_str().map_or(0, |text| text.chars().count())
}

fn key_count(value: &Value) -> usize {
    value.as_object().map_or(0, |entries| entries.len())
}

/// Effect's `isJson`.
pub(crate) fn is_json(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(_) | Value::String(_) => true,
        Value::Number(number) => number.is_finite(),
        Value::Array(items) => items.iter().all(is_json),
        Value::Object(entries) => entries.values().all(is_json),
        _ => false,
    }
}

fn items(value: &Value) -> &[Value] {
    value.as_array().unwrap_or_default()
}

/// `new Set(items.map(item => item[key])).size === items.length`.
fn unique_by(value: &Value, key: &str) -> bool {
    let mut seen = HashSet::new();
    items(value).iter().all(|item| match item.get(key) {
        Value::String(text) => seen.insert(Some(text.clone())),
        Value::Undefined => seen.insert(None),
        _ => true,
    })
}

fn contains(list: &[String], value: &Value) -> bool {
    value
        .as_str()
        .is_some_and(|text| list.iter().any(|entry| entry == text))
}

fn http_url(text: &str) -> Option<Url> {
    Url::parse(text)
        .ok()
        .filter(|url| matches!(url.scheme(), "http" | "https"))
}

/// How many of the named properties are not `undefined`.
fn given(value: &Value, keys: &[&str]) -> usize {
    keys.iter()
        .filter(|key| value.get(key).is_defined())
        .count()
}

/// `McpHttpServer`'s `cutText`: at most `max` UTF-16 units and an ellipsis,
/// never half a surrogate pair.
fn cut_text(text: &str, max: usize) -> String {
    if js::length(text) <= max {
        return text.to_owned();
    }
    let mut units = 0;
    let mut out: String = text
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= max
        })
        .collect();
    out.push('…');
    out
}

fn is_iso_with_offset(text: &str) -> bool {
    // yyyy-mm-ddThh:mm[:ss[.fff]](Z|±hh:mm)
    let shape = |pattern: &str, part: &[u8]| {
        part.len() == pattern.len()
            && pattern.bytes().zip(part).all(|(p, &b)| match p {
                b'd' => b.is_ascii_digit(),
                _ => p == b,
            })
    };
    let bytes = text.as_bytes();
    if bytes.len() < 17 || !shape("dddd-dd-ddTdd:dd", &bytes[..16]) {
        return false;
    }
    let number = |range: std::ops::Range<usize>| {
        bytes[range]
            .iter()
            .fold(0, |total, b| total * 10 + i64::from(b - b'0'))
    };
    let (year, month, day) = (number(0..4), number(5..7), number(8..10));
    if number(11..13) > 23 || number(14..16) > 59 {
        return false;
    }
    let mut rest = &bytes[16..];
    if rest.len() >= 3 && shape(":dd", &rest[..3]) {
        if rest[1] > b'5' {
            return false;
        }
        rest = &rest[3..];
        if let Some(fraction) = rest.strip_prefix(b".") {
            let digits = fraction.iter().take_while(|b| b.is_ascii_digit()).count();
            if digits == 0 {
                return false;
            }
            rest = &fraction[digits..];
        }
    }
    let zone =
        rest == b"Z" || (rest.len() == 6 && (shape("+dd:dd", rest) || shape("-dd:dd", rest)));
    if !zone {
        return false;
    }
    // Year 0000 to 9999, in UTC.
    let in_range = date::parse(text)
        .is_some_and(|time| (-62_167_219_200_000.0..253_402_300_800_000.0).contains(&time));
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => 28 + i64::from(leap),
        _ => return false,
    };
    in_range && (1..=days).contains(&day)
}

/// Whether a text between `{{` and `}}` names a part of a webhook request.
fn is_placeholder(expression: &str) -> bool {
    let expression = js::trim(expression);
    if expression == "request" {
        return true;
    }
    let Some(rest) = ["body", "headers", "query"]
        .iter()
        .find_map(|root| expression.strip_prefix(root))
    else {
        return false;
    };
    // Segments after dots, none empty or all spaces.
    rest.is_empty()
        || rest
            .strip_prefix('.')
            .is_some_and(|path| path.split('.').all(|segment| !js::trim(segment).is_empty()))
}

fn is_webhook_dedupe_template(template: &str) -> bool {
    // The matches of /\{\{([^{}]*)\}\}/g, and what is left without them.
    let mut matches = 0;
    let mut all_known = true;
    let mut remainder = String::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        let inner = &rest[start + 2..];
        let end = inner.find(['{', '}']);
        match end {
            Some(end) if inner[end..].starts_with("}}") => {
                matches += 1;
                all_known &= is_placeholder(&inner[..end]);
                remainder.push_str(&rest[..start]);
                rest = &inner[end + 2..];
            }
            _ => {
                // No placeholder starts here; one may start a character on.
                remainder.push_str(&rest[..=start]);
                rest = &rest[start + 1..];
            }
        }
    }
    remainder.push_str(rest);
    matches > 0 && all_known && !remainder.contains("{{") && !remainder.contains("}}")
}

impl Predicate {
    pub(crate) fn run(&self, value: &Value) -> Verdict {
        let get = |key: &str| value.get(key);
        match self {
            Self::NonBlank => value
                .as_str()
                .is_none_or(|s| !js::trim(s).is_empty())
                .into(),
            Self::ReservedMcpServerName { names } => match value.as_str() {
                Some(name) if contains(names, value) => {
                    Verdict::Message(format!("\"{name}\" is reserved for T3 Code."))
                }
                _ => Verdict::Pass,
            },
            Self::NonBlankAscii => value
                .as_str()
                .is_none_or(|s| !s.bytes().all(|b| b == b' ' || (0x09..=0x0d).contains(&b)))
                .into(),
            Self::CitationRange => (get("end").number() > get("start").number()
                && get("text")
                    .as_str()
                    .is_some_and(|s| !js::trim(s).is_empty()))
            .into(),
            Self::NoHoles => items(value).iter().all(Value::is_defined).into(),
            Self::AccessibilityTreeLimits { nodes, chars } => {
                if get("format").as_str() == Some("flat-text") {
                    return Verdict::Pass;
                }
                let mut count = 0;
                let mut stack = vec![get("root")];
                while let Some(node) = stack.pop() {
                    count += 1;
                    if count > *nodes {
                        return Verdict::Message(format!(
                            "Accessibility trees must not exceed {nodes} nodes."
                        ));
                    }
                    stack.extend(items(node.get("children")));
                }
                or_message(
                    js::stringify(value).is_some_and(|s| js::length(&s) <= *chars),
                    &format!("Accessibility trees must not exceed {chars} serialized characters."),
                )
            }
            Self::UniqueSpellings => {
                let mut seen = HashSet::new();
                let unique = items(value).iter().all(|entry| {
                    std::iter::once(entry.get("term"))
                        .chain(items(entry.get("aliases")))
                        .all(|spelling| {
                            let key: String = js::trim(spelling.as_str().unwrap_or_default())
                                .nfc()
                                .collect::<String>()
                                .to_lowercase();
                            !key.is_empty() && seen.insert(key)
                        })
                });
                or_message(
                    unique,
                    "Dictionary terms and aliases must be unique and nonempty.",
                )
            }
            Self::UniqueHostIds => {
                or_message(unique_by(value, "id"), "Device host ids must be unique.")
            }
            Self::HostIdNotLocal => or_message(
                value.as_str() != Some("local"),
                "The local host id is reserved.",
            ),
            Self::IdleBelowSessionMinutes => or_message(
                get("idleMinutes").number() < get("maxSessionMinutes").number(),
                "Idle minutes must be smaller than session minutes.",
            ),
            Self::BareHttpUrl => value
                .as_str()
                .and_then(http_url)
                .is_some_and(|url| {
                    url.username().is_empty()
                        && url.password().is_none_or(str::is_empty)
                        && url.query().is_none_or(str::is_empty)
                        && url.fragment().is_none_or(str::is_empty)
                })
                .into(),
            Self::ViewportArea { max } => or_message(
                get("width").number() * get("height").number() <= *max,
                &format!(
                    "Viewport area must not exceed {} pixels.",
                    js::number_to_string(*max)
                ),
            ),
            Self::ShortcutHasModifier => or_message(
                ["metaKey", "ctrlKey", "shiftKey", "altKey", "modKey"]
                    .iter()
                    .any(|key| get(key).is_truthy()),
                "Snapshot shortcut requires a modifier.",
            ),
            Self::CompactConfigHasSettings => or_message(
                given(value, &["settings", "sparseSettings"]) > 0,
                "CompactServerConfig must include settings or sparseSettings.",
            ),
            Self::JsonSizeAtMost { max } => {
                (js::stringify(value).is_some_and(|s| js::length(&s) <= *max) && is_json(value))
                    .into()
            }
            Self::LineRange => (get("lineEnd").number() >= get("lineStart").number()).into(),
            Self::IndexRange => (get("endIndex").number() >= get("startIndex").number()).into(),
            Self::HttpUrl => value.as_str().and_then(http_url).is_some().into(),
            Self::ExcludesPattern(pattern) => {
                value.as_str().is_none_or(|s| !pattern.matches(s)).into()
            }
            Self::KnownKindDecodesInFull { known } => {
                or_message(!contains(known, value), "A known kind must decode in full.")
            }
            Self::UniqueContextIds => unique_by(value, "contextId").into(),
            Self::SerializedSizeAtMost { max } => js::stringify(value)
                .is_some_and(|s| js::length(&s) <= *max)
                .into(),
            Self::UnknownTag { known, tag } => or_message(
                !contains(known, value),
                &format!("A known {tag} must decode in full."),
            ),
            Self::KnownEventDecodesInFull { events, items, tag } => {
                let payload = get("payload");
                let unknown_item = payload.as_object().is_some_and(|entries| {
                    entries
                        .get(tag)
                        .is_some_and(|found| !contains(items, found))
                });
                or_message(
                    !contains(events, get("type"))
                        || (get("type").as_str() == Some("turn-item.updated") && unknown_item),
                    "A known event type must decode in full.",
                )
            }
            Self::KeyCountAtMost { max } => (key_count(value) <= *max).into(),
            Self::HttpsHost => value
                .as_str()
                .map(js::trim)
                .and_then(|s| {
                    s.get(..8)
                        .filter(|scheme| scheme.eq_ignore_ascii_case("https://"))
                        .and_then(|_| s[8..].chars().next())
                })
                .is_some_and(|c| c != '/' && !js::is_whitespace(c))
                .into(),
            Self::TurnCountRange => or_message(
                get("fromTurnCount").number() <= get("toTurnCount").number(),
                "fromTurnCount must be less than or equal to toTurnCount",
            ),
            Self::SingleLineTag => or_message(
                !value
                    .as_str()
                    .is_some_and(|s| s.chars().any(char::is_control)),
                "A thread tag must be a single line of text.",
            ),
            Self::RecoveryUpdate => or_message(
                given(value, &["autoResume", "snooze"]) > 0,
                "A recovery update must include autoResume or snooze.",
            ),
            // `talia-json` holds an unpaired surrogate as a stand-in character.
            Self::PairedSurrogates => or_message(
                value
                    .as_str()
                    .is_none_or(|s| !s.chars().any(|c| lone_surrogate(c).is_some())),
                "clientRequestId must contain valid paired Unicode surrogates.",
            ),
            Self::Always => Verdict::Pass,
            Self::IsoWithOffset => or_message(
                value.as_str().is_some_and(is_iso_with_offset),
                "Expected an ISO date and time with an offset.",
            ),
            Self::WebhookDedupeTemplate => or_message(
                value.as_str().is_some_and(is_webhook_dedupe_template),
                "Expected at least one request placeholder ({{body.<path>}}, {{headers.<name>}}, \
                 {{query.<name>}} or {{request}}), such as {{body.id}}.",
            ),
            Self::SecretRequestPageUrl => value
                .as_str()
                .and_then(http_url)
                .is_some_and(|url| url.host_str().is_some_and(|host| !host.is_empty()))
                .into(),
            Self::UniqueFieldNames => {
                or_message(unique_by(value, "name"), "Field names must be unique.")
            }
            Self::NonEmptyLength => (length(value) > 0).into(),
            Self::PreviewClickTarget => {
                let (x, y) = (get("x").is_defined(), get("y").is_defined());
                if x != y {
                    return Verdict::Message("Coordinates require both x and y.".to_owned());
                }
                or_message(
                    given(value, &["selector", "locator"]) + usize::from(x) == 1,
                    "Provide exactly one target.",
                )
            }
            Self::PreviewNavigateTarget => or_message(
                given(value, &["url", "target"]) == 1,
                "Provide exactly one of url or target.",
            ),
            Self::PreviewOpenTab => or_message(
                !(get("tabId").is_defined() && *get("reuseExistingTab") == Value::Bool(false)),
                "tabId cannot be combined with reuseExistingTab=false.",
            ),
            Self::PreviewResize { max } => preview_resize(value, *max),
            Self::PreviewScroll => {
                if given(value, &["selector", "locator"]) == 2 {
                    return Verdict::Message(
                        "Provide at most one of selector or locator.".to_owned(),
                    );
                }
                or_message(
                    given(value, &["deltaX", "deltaY"]) > 0,
                    "Provide deltaX or deltaY.",
                )
            }
            Self::ExactlyOneSelectorOrLocator => or_message(
                given(value, &["selector", "locator"]) == 1,
                "Provide exactly one of selector or locator.",
            ),
            Self::AtMostOneSelectorOrLocator => or_message(
                given(value, &["selector", "locator"]) < 2,
                "Provide at most one of selector or locator.",
            ),
            Self::PreviewWaitFor => {
                if given(value, &["selector", "locator"]) == 2 {
                    return Verdict::Message(
                        "Provide at most one of selector or locator.".to_owned(),
                    );
                }
                or_message(
                    given(value, &["selector", "locator", "text", "urlIncludes"]) > 0,
                    "Provide at least one wait condition.",
                )
            }
            Self::AttachmentLimit {
                count,
                image_bytes,
                image_types,
            } => {
                let attachments = items(value);
                if attachments.len() > *count {
                    return Verdict::Message(format!(
                        "You can attach up to {count} files per message or question response."
                    ));
                }
                let total: f64 = attachments
                    .iter()
                    .filter(|a| {
                        a.get("type").as_str() == Some("image")
                            || a.get("mimeType")
                                .as_str()
                                .is_some_and(|m| image_types.contains(&m.to_lowercase()))
                    })
                    .map(|a| a.get("sizeBytes").number())
                    .sum();
                if total > *image_bytes {
                    return Verdict::Message(
                        "Images can total up to 80 MiB per message or question response. \
                         Use smaller images or send fewer at once."
                            .to_owned(),
                    );
                }
                Verdict::Pass
            }
            Self::RelayDevicePlatform => if get("platform").as_str() == Some("ios") {
                get("iosMajorVersion").is_defined()
            } else {
                get("androidApiLevel").is_defined()
                    && given(
                        value,
                        &["iosMajorVersion", "apsEnvironment", "pushToStartToken"],
                    ) == 0
            }
            .into(),
            Self::PlainWriteAbort => {
                ((get("plainWrite").as_str() == Some("abort")) == (length(get("data")) == 0)).into()
            }
            Self::RenameNeedsTitle => or_message(
                (get("action").as_str() == Some("rename")) == get("title").is_defined(),
                "rename requires title; regenerate_title does not accept one.",
            ),
            Self::UnknownArguments {
                accepted,
                text,
                named,
                chars,
            } => {
                let unknown: Vec<&String> = value
                    .as_object()
                    .into_iter()
                    .flat_map(|entries| entries.keys())
                    .filter(|key| !accepted.contains(key))
                    .collect();
                if unknown.is_empty() {
                    return Verdict::Pass;
                }
                let shown: Vec<String> = unknown
                    .iter()
                    .take(*named)
                    .map(|key| js::quote(&cut_text(key, *chars)))
                    .collect();
                let more = if unknown.len() > shown.len() {
                    format!(" and {} more", unknown.len() - shown.len())
                } else {
                    String::new()
                };
                let plural = if unknown.len() == 1 { "" } else { "s" };
                Verdict::Message(format!(
                    "Unknown argument{plural} {}{more}. Accepted arguments: {text}.",
                    shown.join(", ")
                ))
            }
        }
    }
}

fn preview_resize(value: &Value, max: f64) -> Verdict {
    let preset = value.get("preset").is_defined();
    let width = value.get("width").is_defined();
    let height = value.get("height").is_defined();
    let orientation = value.get("orientation").is_defined();
    let refuse = |message: &str| Verdict::Message(message.to_owned());
    if width != height {
        return refuse("Custom dimensions require both width and height.");
    }
    match value.get("mode").as_str() {
        Some("fill") => {
            return or_message(
                !preset && !width && !orientation,
                "Fill mode does not accept a preset, dimensions, or orientation.",
            );
        }
        Some("freeform") => {
            if !width || preset || orientation {
                return refuse(
                    "Freeform mode requires width and height and does not accept a preset or orientation.",
                );
            }
        }
        _ => {
            if !preset || width || height {
                return refuse(
                    "Preset mode requires a preset and does not accept custom dimensions.",
                );
            }
        }
    }
    if width && value.get("width").number() * value.get("height").number() > max {
        return Verdict::Message(format!(
            "Custom viewport area must not exceed {} pixels.",
            js::number_to_string(max)
        ));
    }
    Verdict::Pass
}
