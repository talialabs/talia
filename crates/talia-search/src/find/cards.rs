//! What find has to know about answered question cards and embedded results
//! (`shared/questionAnswers.ts`, `claudeCompaction.ts`, `toolOutput.ts`).

use std::sync::LazyLock;

use regress::Regex;
use serde_json::Value;
use talia_contracts::{
    OrchestrationV2UserInputQuestion as Question, UserInputAttachmentAnswerPayload as Answer,
    UserInputAttachmentsValueItem as Attached,
};
use talia_rules::is_server_tool;

use super::links::regex;

const COMPACT_ANSWER: &str = "Compact and continue";

static RESUME_QUESTION: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"^This session is (\d+h \d+m|\d+m) old and uses \d{1,3}(?:,\d{3})* tokens\. Compact it before continuing\?$",
        "u",
    )
});
static ATTACHMENT_PATH: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r#"^("(?:[^"\\]|\\.)*")(?: \(text extracted to: "(?:[^"\\]|\\.)*"\))?$"#,
        "",
    )
});
static PROVIDER_MARKER: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"\[([A-Z][^\[\]:;\n]*): ((?:&lt;|[^\[\];\n])*); ref=([^\[\]\s]+)\]",
        "g",
    )
});
static ENVELOPE_TAG: LazyLock<Regex> =
    LazyLock::new(|| regex(r"&lt;(?=\/?(?:t3_context|context)\b)", "gi"));

/// Whether the answer to a resume question was to compact
/// (`claudeResumeCompactionAge`), which the timeline shows as the compaction.
pub(super) fn resumes_by_compacting(answer: &Answer) -> bool {
    let texts = answer.question_text_by_id.as_ref().and_then(Option::as_ref);
    answer.answers.iter().any(|(id, value)| {
        let question = texts.and_then(|texts| texts.get(id)).unwrap_or(id);
        let chosen = match value {
            Value::Array(values) => values.iter().any(|v| v == COMPACT_ANSWER),
            value => value == COMPACT_ANSWER,
        };
        chosen && RESUME_QUESTION.find(question).is_some()
    })
}

/// A single-reference context envelope reads as its marker
/// (`composerContextProviderTextForDisplay`).
fn display_text(text: &str) -> String {
    const PREFIX: &str = "\n\n<t3_context version=\"1\">\n<context kind=\"";
    const CLOSE: &str = "</t3_context>";
    let mut out = String::new();
    let mut cursor = 0;
    for found in PROVIDER_MARKER.find_iter(text) {
        let group = |at: usize| found.group(at).map_or("", |range| &text[range]);
        let (kind, label, id) = (group(1), group(2), group(3));
        if found.range().start < cursor || ENVELOPE_TAG.replace_all(label, "").contains("&lt;") {
            continue;
        }
        let marker_end = found.range().end;
        let Some(rest) = text[marker_end..].strip_prefix(PREFIX) else {
            continue;
        };
        let Some(kind_end) = rest.find('"').map(|at| marker_end + PREFIX.len() + at) else {
            continue;
        };
        let escaped = id
            .replace('&', "&amp;")
            .replace('"', "&quot;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        if !text[kind_end + 1..].starts_with(&format!(" id=\"{escaped}\"")) {
            continue;
        }
        let Some(close) = text[kind_end..].find(CLOSE).map(|at| at + kind_end) else {
            continue;
        };
        out.push_str(&text[cursor..found.range().start]);
        out.push_str(&format!(
            "[{kind}: {}]",
            ENVELOPE_TAG.replace_all(label, "<")
        ));
        cursor = close + CLOSE.len();
    }
    out.push_str(&text[cursor..]);
    out
}

/// `getQuestionAnswerText`.
fn answer_text(value: &Value, question: Option<&Question>) -> String {
    match value {
        Value::String(value) => question
            .and_then(|question| {
                question.options.iter().find(|option| {
                    let chosen = option.value.as_ref().and_then(Option::as_ref);
                    chosen.is_some_and(|chosen| chosen.as_str() == value)
                })
            })
            .map_or_else(|| display_text(value), |option| option.label.to_string()),
        Value::Array(values) => values
            .iter()
            .map(|value| answer_text(value, question))
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join(", "),
        Value::Object(nested) => nested
            .get("answers")
            .map_or_else(String::new, |answers| answer_text(answers, question)),
        _ => String::new(),
    }
}

/// The type, name and id an attachment is listed by.
fn described(attached: &Attached) -> Option<(String, String, String)> {
    let value = serde_json::to_value(attached).ok()?;
    let text = |key: &str| value.get(key)?.as_str().map(str::to_owned);
    Some((text("type")?, text("name")?, text("id")?))
}

/// Whether a block only lists where the answer's attachments were stored.
fn lists_paths(text: &str, attached: &[Attached]) -> bool {
    let lines: Vec<&str> = text.split('\n').collect();
    lines.len() == attached.len()
        && lines.iter().zip(attached).all(|(line, attached)| {
            let Some((kind, name, id)) = described(attached) else {
                return false;
            };
            let Ok(name) = talia_json::to_string(&name) else {
                return false;
            };
            let Some(rest) = line.strip_prefix(&format!("Attached {kind} {name}: ")) else {
                return false;
            };
            let quoted = ATTACHMENT_PATH
                .find(rest)
                .and_then(|found| found.group(1))
                .and_then(|range| serde_json::from_str::<String>(&rest[range]).ok());
            quoted.is_some_and(|path| {
                let file = path.rsplit(['\\', '/']).next().unwrap_or_default();
                file == id
                    || file
                        .strip_prefix(&id)
                        .is_some_and(|rest| rest.starts_with('.'))
            })
        })
}

/// The answer without the lines the server added for its attachments.
fn without_paths(value: &Value, attached: &[Attached]) -> Value {
    if attached.is_empty() {
        return value.clone();
    }
    match value {
        Value::String(text) => {
            if lists_paths(text, attached) {
                return Value::from("");
            }
            let lines: Vec<&str> = text.split('\n').collect();
            match lines.len().checked_sub(attached.len()) {
                Some(start)
                    if start >= 2
                        && lines[start - 1].is_empty()
                        && lists_paths(&lines[start..].join("\n"), attached) =>
                {
                    Value::from(lines[..start - 1].join("\n"))
                }
                _ => value.clone(),
            }
        }
        Value::Array(values) => match values.split_last() {
            Some((Value::String(last), rest)) if lists_paths(last, attached) => match rest {
                [] => Value::from(""),
                rest => Value::from(rest.to_vec()),
            },
            _ => value.clone(),
        },
        value => value.clone(),
    }
}

/// The keys of an object in the order JavaScript lists them: array indexes
/// first, ascending, then the rest as they came.
fn js_order<'a>(keys: impl Iterator<Item = &'a String>) -> Vec<&'a str> {
    let mut indexes = Vec::new();
    let mut rest = Vec::new();
    for key in keys {
        match key.parse::<u32>() {
            Ok(index) if index < u32::MAX && index.to_string() == *key => {
                indexes.push((index, key.as_str()));
            }
            _ => rest.push(key.as_str()),
        }
    }
    indexes.sort_unstable();
    indexes
        .into_iter()
        .map(|(_, key)| key)
        .chain(rest)
        .collect()
}

/// What an answered question card shows: each question, then its answer.
pub(super) fn segments(
    answer: &Answer,
    questions: &[Question],
    none_selected: Option<&str>,
) -> Vec<String> {
    let texts = answer.question_text_by_id.as_ref().and_then(Option::as_ref);
    let mut ids: Vec<&str> = Vec::new();
    let keys = texts
        .map(|texts| js_order(texts.keys()))
        .unwrap_or_default()
        .into_iter()
        .chain(js_order(answer.answers.keys()))
        .chain(js_order(answer.attachments_by_question_id.keys()));
    for id in keys {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    let mut segments = Vec::new();
    for id in ids {
        let question = questions.iter().find(|question| question.id.as_str() == id);
        let attached = answer.attachments_by_question_id.get(id);
        let value = answer
            .answers
            .get(id)
            .map(|value| without_paths(value, attached.map_or(&[][..], Vec::as_slice)));
        if let Some(text) = texts.and_then(|texts| texts.get(id)) {
            segments.push(text.clone());
        }
        let optional = question.is_some_and(|question| {
            question.multi_select.flatten() == Some(true)
                && question.required.flatten() != Some(true)
        });
        let unchosen = optional
            && value
                .as_ref()
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty);
        segments.push(match unchosen {
            true => none_selected.unwrap_or("None selected").to_owned(),
            false => value.map_or_else(String::new, |value| answer_text(&value, question)),
        });
    }
    segments.retain(|segment| !segment.is_empty());
    segments
}

/// `claudeMcpToolName`, its prefix and its part.
fn claude_tool_name(server: &str, tool: &str) -> String {
    let part = |name: &str| -> String {
        name.encode_utf16()
            .map(|unit| match char::from_u32(u32::from(unit)) {
                Some(c) if c.is_ascii_alphanumeric() || c == '_' || c == '-' => c,
                _ => '_',
            })
            .collect()
    };
    let mut prefix = part(server);
    if server.starts_with("claude.ai ") {
        prefix = prefix
            .split('_')
            .filter(|word| !word.is_empty())
            .collect::<Vec<_>>()
            .join("_");
    }
    format!("mcp__{prefix}__{}", part(tool))
}

/// Whether a completed tool shows a page or an app in place of a reply.
pub(super) fn embeds_result(tool: Option<&str>, output: &Value, completed: bool) -> bool {
    let Some(compact) = talia_timeline::compact_dynamic_output(output, None) else {
        return false;
    };
    let name = tool.unwrap_or_default();
    let renders = completed
        && (name == "execute" || is_server_tool(name, "html_render"))
        && compact.get("isError").is_none()
        && compact.get("htmlRender").is_some();
    if renders {
        return true;
    }
    if output.is_null() || !(name.contains('.') || name.starts_with("mcp__")) {
        return false;
    }
    let app = compact.get("t3McpApp");
    let field = |key: &str| app.and_then(|app| app.get(key)).and_then(Value::as_str);
    match (field("server"), field("tool")) {
        (Some(server), Some(tool)) => {
            name == format!("{server}.{tool}") || name == claude_tool_name(server, tool)
        }
        _ => false,
    }
}
