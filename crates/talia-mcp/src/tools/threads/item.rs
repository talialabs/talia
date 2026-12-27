//! One timeline item as an agent reads it (`timelineItem` in
//! `OrchestratorMcpService.ts`): its text, cut into pages.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};
use talia_json::stringify;
use talia_timeline::VisibleItem;

use super::access::text;
use super::rows::Fields;

const WITHHELD: &str = "[withheld]";
const COMMAND_PREFIX: &str = "$ ";

/// Tool output can hold escaped slashes and percent-encoded bytes.
static WEBHOOK_URL_TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    let pattern = concat!(
        r#"(/(?:v1\\*/hooks\\*/[0-9a-f]{16}|api\\*/hooks)\\*/[^/\s"'\\]+\\*/)"#,
        r"(?:[A-Za-z0-9_-]|%[0-9A-Fa-f]{2})+",
    );
    #[expect(clippy::expect_used, reason = "the pattern is a constant")]
    Regex::new(pattern).expect("a valid pattern")
});

/// `withoutWebhookUrlToken`: the full URL is only shown in Settings.
fn without_token(text: &str) -> String {
    WEBHOOK_URL_TOKEN
        .replace_all(text, format!("${{1}}{WITHHELD}"))
        .into_owned()
}

fn without_signing_secret(input: &Value) -> Value {
    let mut input = input.clone();
    if let Some(secret) = input.pointer_mut("/schedule/signature/secret")
        && secret.is_string()
    {
        *secret = WITHHELD.into();
    }
    input
}

/// Texts that exist, one per line.
fn lines<'a>(parts: impl IntoIterator<Item = Option<&'a str>>) -> String {
    let parts: Vec<&str> = parts.into_iter().flatten().collect();
    parts.join("\n")
}

/// An object of the fields that exist.
fn object(fields: &[(&str, Option<&Value>)]) -> String {
    let mut map = Map::new();
    for (key, value) in fields {
        if let Some(value) = value {
            map.insert((*key).to_owned(), (*value).clone());
        }
    }
    stringify(&Value::Object(map))
}

fn answers(item: &Value, answer: &Value) -> String {
    let mut attached = Map::new();
    let by_question = answer.get("attachmentsByQuestionId");
    for (question, files) in by_question.and_then(Value::as_object).into_iter().flatten() {
        let files = files.as_array().map_or(&[][..], Vec::as_slice);
        let shown = files.iter().map(|file| {
            let mut fields = Fields::default();
            for key in ["type", "id", "name", "mimeType", "sizeBytes"] {
                fields.maybe(key, file.get(key).cloned());
            }
            fields.into_value()
        });
        let shown: Vec<Value> = shown.collect();
        if !shown.is_empty() {
            attached.insert(question.clone(), shown.into());
        }
    }
    let attached = Value::Object(attached);
    object(&[
        ("answers", answer.get("answers")),
        (
            "attachmentsByQuestionId",
            Some(&attached).filter(|it| **it != json!({})),
        ),
        ("questions", item.get("questions")),
    ])
}

fn changed_lines(item: &Value) -> Option<String> {
    let count = |key: &str| item.get(key).and_then(Value::as_i64);
    let (added, deleted) = (count("additions"), count("deletions"));
    (added.is_some() || deleted.is_some())
        .then(|| format!("+{} -{}", added.unwrap_or(0), deleted.unwrap_or(0)))
}

/// `turnItemText`.
fn item_text(item: &Value) -> Option<String> {
    let of = |key: &str| text(item, key);
    let owned = |key: &str| of(key).map(str::to_owned);
    let kind = of("type").unwrap_or_default();
    match kind {
        "notification" => Some(lines([of("summary"), of("detail")])),
        "user_message" => {
            let text = of("text").unwrap_or_default();
            Some(talia_rules::expand_assistant_citations_for_provider(text).into_owned())
        }
        "assistant_message" | "reasoning" => owned("text"),
        "proposed_plan" => owned("markdown"),
        "todo_list" => {
            let steps = item.get("steps").and_then(Value::as_array);
            let steps: Vec<String> = steps
                .into_iter()
                .flatten()
                .map(|step| {
                    let part = |key| text(step, key).unwrap_or_default();
                    format!("[{}] {}", part("status"), part("text"))
                })
                .collect();
            let steps = steps.iter().map(|step| Some(step.as_str()));
            Some(lines(std::iter::once(of("explanation")).chain(steps)))
        }
        "user_input_request" => Some(match item.get("questionAnswer") {
            None => stringify(&item["questions"]),
            Some(answer) => answers(item, answer),
        }),
        "file_change" => {
            let changed = changed_lines(item);
            let diff = of("diffStr").or_else(|| of("newStr"));
            Some(lines([of("fileName"), changed.as_deref(), diff]))
        }
        "command_execution" => {
            let command = format!("{COMMAND_PREFIX}{}", of("input").unwrap_or_default());
            Some(lines([Some(command.as_str()), of("output")]))
        }
        "file_search" => Some(object(&[
            ("pattern", item.get("pattern")),
            ("results", item.get("results")),
        ])),
        "web_search" => Some(object(&[
            ("patterns", item.get("patterns")),
            ("results", item.get("results")),
        ])),
        "approval_request" => Some(lines([
            of("prompt").or_else(|| of("requestKind")),
            of("reason"),
        ])),
        "checkpoint" => Some(stringify(&item["files"])),
        "run_interrupt_request" | "run_interrupt_result" | "system_notice" => owned("message"),
        "error" => text(&item["failure"], "message").map(str::to_owned),
        "compaction" => owned("summary"),
        "handoff" => Some(owned("summary").unwrap_or_else(|| {
            let part = |key| of(key).unwrap_or_default();
            format!(
                "{} handoff to {}",
                part("strategy"),
                part("toProviderInstanceId")
            )
        })),
        "fork" => Some(format!(
            "Forked to thread {}.",
            of("targetThreadId").unwrap_or_default()
        )),
        "thread_created" => {
            let part = |key| of(key).unwrap_or_default();
            Some(format!(
                "Created thread {} with {} ({}).",
                part("targetThreadId"),
                part("targetProviderInstanceId"),
                part("targetModel")
            ))
        }
        "subagent" => owned("result")
            .or_else(|| owned("progress"))
            .or_else(|| owned("prompt")),
        "dynamic_tool" => {
            let input = item.get("input").map(without_signing_secret);
            Some(object(&[
                ("toolName", item.get("toolName")),
                ("input", input.as_ref()),
                ("output", item.get("output")),
                ("outputExpired", item.get("outputExpired")),
            ]))
        }
        _ => asked_text(item, kind),
    }
}

/// Items that ask the user for something outside the conversation.
fn asked_text(item: &Value, kind: &str) -> Option<String> {
    let part = |key: &str| text(item, key).unwrap_or_default();
    Some(match kind {
        "secret_request" => {
            format!(
                "Asked the user for {}: {}.",
                part("label"),
                part("secretStatus")
            )
        }
        "feedback_request" => {
            let preview = &item["preview"];
            let of = |key: &str| text(preview, key).unwrap_or_default();
            format!(
                "Asked the user to approve a {} report about {} for the T3 team: {}.",
                of("kind"),
                of("subject"),
                part("feedbackStatus")
            )
        }
        "handoff_request" => {
            let to = text(item, "label").map_or_else(String::new, |label| format!(" to {label}"));
            let status = part("handoffStatus");
            let end = text(item, "failure").map_or_else(
                || format!("{status}."),
                |failure| format!("{status}, but the move failed: {failure}"),
            );
            format!("Asked the user to move this thread{to}: {end}")
        }
        "link_request" => {
            let url = text(item, "url").unwrap_or("an environment");
            let status = part("linkStatus");
            if status == "linked" {
                let label = text(item, "linkedLabel").unwrap_or(url);
                format!("Linked {label} ({}).", part("linkedAccess"))
            } else {
                format!("Asked the user to link {url}: {status}.")
            }
        }
        _ => return None,
    })
}

/// `fileChangeOperation`.
fn file_operation(item: &Value) -> Option<Value> {
    let changes = item.get("changes").and_then(Value::as_array);
    let Some(changes) = changes.filter(|changes| !changes.is_empty()) else {
        return item.get("operation").cloned();
    };
    let [change] = changes.as_slice() else {
        return None;
    };
    let old = text(change, "oldPath").filter(|old| !old.is_empty());
    let operation = match text(change, "operation")? {
        "add" | "added" | "create" => "create",
        "modify" | "modified" | "update" | "edit"
            if old.is_some() && old != text(change, "path") =>
        {
            "move"
        }
        "modify" | "modified" | "update" | "edit" => "edit",
        "delete" | "deleted" => "delete",
        "move" => "move",
        _ => return None,
    };
    Some(operation.into())
}

/// Text as JavaScript counts it. Pages never cut a character in two.
struct Units(Vec<u16>);

impl Units {
    fn of(text: &str) -> Self {
        Self(text.encode_utf16().collect())
    }

    fn len(&self) -> usize {
        self.0.len()
    }

    fn slice(&self, start: usize, end: usize) -> String {
        let end = end.min(self.len());
        String::from_utf16_lossy(self.0.get(start.min(end)..end).unwrap_or_default())
    }

    /// `textPageEnd`.
    fn page_end(&self, offset: usize, max: usize) -> usize {
        let end = offset.saturating_add(max);
        let splits = end < self.len()
            && end
                .checked_sub(1)
                .is_some_and(|last| matches!(self.0[last], 0xD800..=0xDBFF));
        match splits {
            false => end,
            true if end - 1 > offset => end - 1,
            true => end + 1,
        }
    }

    /// `textPageStart`.
    fn page_start(&self, offset: usize) -> usize {
        let inside = offset > 0
            && offset < self.len()
            && matches!(self.0[offset], 0xDC00..=0xDFFF)
            && matches!(self.0[offset - 1], 0xD800..=0xDBFF);
        if inside { offset - 1 } else { offset }
    }
}

/// A row of the timeline with what is shown beside it.
pub(crate) struct Entry {
    row: Value,
    item: Value,
    message: Option<Value>,
    /// The whole text, once for all the cuts that are tried.
    text: Option<Units>,
}

impl Entry {
    /// `messages` are those of the thread the item comes from.
    pub fn new(row: &VisibleItem, messages: &[Value]) -> Self {
        let item = talia_contracts::stored::to_value(row.item.as_ref()).unwrap_or_default();
        let message = match text(&item, "type") {
            Some("user_message" | "assistant_message") => messages
                .iter()
                .find(|message| message["id"] == item["messageId"])
                .cloned(),
            _ => None,
        };
        let text = item_text(&item).map(|text| Units::of(&without_token(&text)));
        let row = json!({
            "position": row.position,
            "visibility": row.visibility,
            "sourceThreadId": row.source_thread_id,
            "itemId": row.source_item_id,
        });
        Self {
            row,
            item,
            message,
            text,
        }
    }

    fn title(&self) -> Option<&str> {
        text(&self.item, "title")
    }

    fn command(&self, fields: &mut Fields, all: &Units, offset: usize, end: usize) {
        let prefix = COMMAND_PREFIX.len();
        let input = without_token(text(&self.item, "input").unwrap_or_default());
        let input_end = prefix + Units::of(&input).len();
        fields.set(
            "commandInput",
            all.slice(offset.max(prefix), end.min(input_end)),
        );
        if self.item.get("output").is_some() && end > input_end {
            let output = all.slice(offset.max(input_end + 1), end);
            fields.set("commandOutput", output);
        }
    }

    /// `timelineItem`, with this title instead of the item's.
    fn page(&self, title: Option<&str>, max: usize, offset: usize) -> Value {
        let item = &self.item;
        let kind = text(item, "type").unwrap_or_default();
        let empty = Units(Vec::new());
        let all = self.text.as_ref().unwrap_or(&empty);
        let offset = all.page_start(offset);
        let end = all.page_end(offset, max);
        let truncated = self.text.is_some() && all.len() > end;

        let mut fields = Fields::default();
        for key in ["position", "visibility", "sourceThreadId", "itemId"] {
            fields.copy(&self.row, key);
        }
        if kind == "subagent" {
            fields.copy(item, "subagentId");
        }
        let is_message = matches!(kind, "user_message" | "assistant_message");
        let created_by = self.message.as_ref().map(|message| {
            if is_idle_compaction(message) {
                "system".into()
            } else {
                message["createdBy"].clone()
            }
        });
        let message = self.message.as_ref().unwrap_or(&Value::Null);
        fields
            .copy(item, "runId")
            .set("messageId", is_message.then(|| item["messageId"].clone()))
            .set("createdBy", created_by)
            .copy(message, "creationSource")
            .maybe("senderThreadId", message.get("senderThreadId").cloned())
            .set("type", kind);
        if kind == "file_change" {
            fields.maybe("fileOperation", file_operation(item));
        }
        fields.copy(item, "status").set("title", title);
        if kind == "command_execution"
            && offset == 0
            && let Some(description) = text(item, "description")
        {
            let description = Units::of(&without_token(description));
            let cut = description.page_end(0, max);
            fields.set("commandDescription", description.slice(0, cut));
            if description.len() > cut {
                fields.set("commandDescriptionTruncated", true);
            }
        }
        fields.set("text", self.text.as_ref().map(|all| all.slice(offset, end)));
        if kind == "command_execution" {
            self.command(&mut fields, all, offset, end);
        }
        fields.set("textTruncated", truncated);
        if truncated {
            fields.set("nextTextOffset", end);
        }
        fields.copy(item, "updatedAt");
        fields.into_value()
    }

    pub fn whole_page(&self, max: usize, offset: usize) -> Value {
        self.page(self.title(), max, offset)
    }

    /// The item with its text cut, and a huge title too, until it fits
    /// (`timelineItemWithin`).
    pub fn page_within(&self, max: usize, offset: usize, bytes: usize) -> Value {
        let longest = |title: Option<&str>| {
            let chars = longest_fitting(2, max.saturating_sub(1), |chars| {
                json_bytes(&self.page(title, chars, offset)) <= bytes
            });
            self.page(title, chars.max(1), offset)
        };
        let page = longest(self.title());
        let Some(title) = self.title().filter(|_| json_bytes(&page) > bytes) else {
            return page;
        };
        let title = Units::of(title);
        let cut = |chars: usize| {
            let end = if chars == 0 {
                0
            } else {
                title.page_end(0, chars)
            };
            title.slice(0, end)
        };
        // Half for the title keeps the pages of the text useful.
        let chars = longest_fitting(1, title.len().saturating_sub(1), |chars| {
            let mut page = page.clone();
            page["title"] = cut(chars).into();
            json_bytes(&page) <= bytes / 2
        });
        longest(Some(&cut(chars)))
    }
}

/// `idleCompactionOf`: a `/compact` the server sent on its own.
fn is_idle_compaction(message: &Value) -> bool {
    let command = talia_prims::js::trim(text(message, "text").unwrap_or_default());
    let attachments = message.get("attachments").and_then(Value::as_array);
    message["role"] == "user"
        && talia_prims::js::to_lower_case(command) == "/compact"
        && attachments.is_none_or(Vec::is_empty)
        && (message.get("idleCompaction").is_some()
            || (message["createdBy"] == "agent" && message["creationSource"] == "server"))
}

pub(crate) fn json_bytes(value: &Value) -> usize {
    stringify(value).len()
}

/// The longest length in the range that fits, or one below the range.
fn longest_fitting(low: usize, high: usize, fits: impl Fn(usize) -> bool) -> usize {
    let (mut low, mut high, mut best) = (low, high, low - 1);
    while low <= high {
        let middle = low.midpoint(high);
        if fits(middle) {
            best = middle;
            low = middle + 1;
        } else {
            high = middle - 1;
        }
    }
    best
}
