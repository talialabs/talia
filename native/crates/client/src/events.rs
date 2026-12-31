//! What a thread tells besides the agent's work: who sent a message, the context it took along,
//! a run that failed and a notice of the server. Upstream's `client-runtime/userMessage.ts`,
//! `work-log/presentation.ts` and `UserMessageContextChips.tsx`.

use std::ops::Range;

use jiff::tz::TimeZone;
use serde_json::Value;

use crate::attached::Attached;
use crate::quotes::context_links;
use crate::time::{Millis, millis};
use crate::turns::banners::upcoming;
use crate::wire::TurnItem;

/// Who wrote a message.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Author {
    /// The user of this server.
    #[default]
    You,
    /// The server itself.
    T3Code,
    /// An agent, from another thread.
    Agent(Sender),
    /// A scheduled task, by its id where one is known.
    Automation(Option<String>),
    Guest(String),
    /// The message that a move to this machine started the thread with, and where it came from.
    Moved(Option<String>),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sender {
    pub thread: Option<String>,
    /// As the sender told it, for a thread this server does not have.
    pub title: Option<String>,
    /// Set for a thread of a linked server.
    pub environment: Option<String>,
}

/// The words a message without any was sent to the agent with.
const ONLY_FILES: &str = "[User attached one or more files without additional text. Respond \
                          using the conversation context and the attached files.]";

/// Who sent a user's message, and the words to show where they are not the stored ones
/// (`resolveUserMessagePresentation`).
#[must_use]
pub fn author(item: &TurnItem) -> (Author, Option<String>) {
    let guest = &item.context["guest"];
    if let (Some(name), Some(words)) = (guest["name"].as_str(), guest["text"].as_str()) {
        return (Author::Guest(name.to_owned()), Some(words.to_owned()));
    }
    let message = item.message_id.as_deref().unwrap_or_default();
    let linked = item.linked_sender["environmentId"].as_str();
    if linked.is_some() && is_move(message) {
        return (Author::Moved(linked.map(str::to_owned)), None);
    }
    if let Some(task) = &item.scheduled_task_id {
        return (Author::Automation(Some(task.clone())), None);
    }
    let text = item.text.as_deref().unwrap_or_default();
    let agent = item.created_by.as_deref() == Some("agent");
    if let Some((task, rest)) = old_automation(message, text)
        && (task.is_some() || agent)
    {
        return (Author::Automation(task), Some(rest.to_owned()));
    }
    let bare = match text.get(..11) {
        Some(head) if head.eq_ignore_ascii_case("ultrathink:") => text[11..].trim_start(),
        _ => text,
    };
    let words = (bare == ONLY_FILES).then(String::new);
    let author = if !agent {
        Author::You
    } else if item.creation_source.as_deref() == Some("server") {
        Author::T3Code
    } else {
        let told = |name: &str| item.linked_sender[name].as_str().map(str::to_owned);
        Author::Agent(Sender {
            thread: told("threadId").or_else(|| item.sender_thread_id.clone()),
            title: told("title").filter(|title| !title.trim().is_empty()),
            environment: linked.map(str::to_owned),
        })
    };
    (author, words)
}

/// `thread:import:<hex>:continue` (`isThreadMoveMessage`).
fn is_move(message: &str) -> bool {
    { message.strip_prefix("thread:import:") }
        .and_then(|rest| rest.strip_suffix(":continue"))
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|one| one.is_ascii_hexdigit()))
}

/// A scheduled task's message as older servers wrote it: the task, and the words without the
/// head.
fn old_automation<'a>(message: &str, text: &'a str) -> Option<(Option<String>, &'a str)> {
    let rest = text.strip_prefix("[Triggered by schedule task: ")?;
    let (head, rest) = rest.split_once('\n')?;
    head.trim_end_matches('\r').strip_suffix(']')?;
    let rest = rest
        .strip_prefix("\r\n")
        .or_else(|| rest.strip_prefix('\n'))?;
    let task = (|| {
        let id = message.strip_prefix("scheduled-task-message:")?;
        let (id, how) = id.rsplit_once(':')?;
        let (id, at) = id.rsplit_once(':')?;
        let numbered = !at.is_empty() && at.bytes().all(|one| one.is_ascii_digit());
        (matches!(how, "scheduled" | "manual") && numbered && !id.is_empty()).then(|| id.to_owned())
    })();
    Some((task, rest))
}

/// A run that could not go on, or a provider that tries again (`providerErrorPresentation`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Failure {
    pub label: String,
    pub detail: String,
    /// It is over, and no retry follows.
    pub failed: bool,
    /// The provider refused for a usage limit.
    pub limit: bool,
    pub reset_at: Option<Millis>,
    /// Where an account has to be verified first.
    pub verify: Option<String>,
}

impl Failure {
    #[must_use]
    pub fn of(title: Option<&str>, status: &str, failure: &Value, retry: &Value) -> Self {
        let limit = failure["class"] == "usage_limit";
        let message = failure["message"].as_str().unwrap_or_default();
        let mut out = Self {
            label: match title.map(str::trim).filter(|title| !title.is_empty()) {
                _ if limit => "Usage limit reached".to_owned(),
                Some(title) => title.to_owned(),
                None => "Provider error".to_owned(),
            },
            detail: message.to_owned(),
            failed: status == "failed",
            limit,
            reset_at: failure["resetAt"].as_str().and_then(millis),
            verify: { failure["verificationUrl"].as_str() }
                .filter(|url| url.starts_with("https://"))
                .map(str::to_owned),
        };
        let Some(attempt) = retry["attempt"].as_u64() else {
            return out;
        };
        let progress = match retry["maxAttempts"].as_u64() {
            Some(most) => format!("{attempt}/{most}"),
            None => attempt.to_string(),
        };
        let retries = if attempt == 1 { "retry" } else { "retries" };
        out.label = match status {
            "running" => format!("Retrying provider ({progress})"),
            "completed" => format!("Provider recovered ({progress} {retries})"),
            "failed" if limit => format!("Usage limit reached after {progress} {retries}"),
            "failed" => format!("Provider error after {progress} {retries}"),
            _ => format!("Provider retry stopped ({progress})"),
        };
        if let Some(wait) = retry["retryDelayMs"].as_u64()
            && status == "running"
            && wait > 0
        {
            let wait = match wait {
                ..1_000 => format!("{wait}ms"),
                _ => {
                    let tenths = (wait + 50) / 100;
                    match tenths % 10 {
                        0 => format!("{}s", tenths / 10),
                        rest => format!("{}.{rest}s", tenths / 10),
                    }
                }
            };
            out.detail = format!("{message} Retrying in {wait}.");
        }
        out
    }
}

/// The line of a run that a usage limit ended, with the time on this computer.
#[must_use]
pub fn limit_words(reset: Option<Millis>, now: Millis) -> String {
    limit_words_in(reset, now, &TimeZone::system())
}

fn limit_words_in(reset: Option<Millis>, now: Millis, zone: &TimeZone) -> String {
    let Some(reset) = reset else {
        return "Usage limit reached.".to_owned();
    };
    let time = upcoming(reset, now, zone);
    match zone.iana_name() {
        Some(zone) => format!("Usage limit reached. Retry after {time} ({zone})."),
        None => format!("Usage limit reached. Retry after {time}."),
    }
}

/// A notice's words, with a server of a plugin called by its own name
/// (`formatSystemNoticeDisplayText`).
#[must_use]
pub fn notice_words(message: &str, sign_in: Option<&str>) -> String {
    let mut words = message.to_owned();
    if let Some(server) = sign_in {
        let name = plugin_name(server.trim()).unwrap_or_else(|| server.trim());
        if !name.is_empty() && name != server {
            words = words.replace(server, name);
        }
    }
    let ends = |c: char| c.is_whitespace() || "\"'`,;()[]{}".contains(c);
    let mut from = 0;
    while let Some(at) = words[from..].find("plugin:") {
        let start = from + at;
        let rest = &words[start + "plugin:".len()..];
        let plugin = rest.find(|c| ends(c) || c == ':');
        let name = plugin.filter(|&end| end > 0 && rest[end..].starts_with(':'));
        let bound = words[..start]
            .chars()
            .next_back()
            .is_none_or(|before| !before.is_ascii_alphanumeric() && before != '_');
        match name {
            Some(end) if bound => {
                let after = &rest[end + 1..];
                let long = after.find(|c| ends(c) || c == ':').unwrap_or(after.len());
                if long > 0 {
                    words.replace_range(start..start + "plugin:".len() + end + 1, "");
                }
                from = start + 1;
            }
            _ => from = start + 1,
        }
    }
    words
}

pub(crate) fn plugin_name(server: &str) -> Option<&str> {
    let rest = server.strip_prefix("plugin:")?;
    let name = match rest.split_once(':') {
        Some(("", _)) => return None,
        Some((_, name)) => name,
        None => rest,
    };
    let starts = name.chars().next()?;
    (starts != ':' && !starts.is_whitespace()).then(|| name.trim())
}

/// What a press on a piece of context opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Opens {
    Nothing,
    /// The message names a context that it does not carry.
    Gone,
    File(String),
    Thread(String),
    Page(String),
    /// A picture of the message, by its attachment.
    Picture(String),
    /// A file of the message, by its attachment.
    Attachment(String),
    /// Its words, under the message.
    Details,
}

/// A piece of context in the words of a sent message, by where its label stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chip {
    pub range: Range<usize>,
    pub opens: Opens,
}

/// The words with each link to a context as its label, and what stands where. `attached`: what
/// the message carries; a picture or a file it names and does not carry is gone.
#[must_use]
pub fn chips(words: &str, context: &Value, attached: &[Attached]) -> (String, Vec<Chip>) {
    let mut out = String::with_capacity(words.len());
    let mut chips = Vec::new();
    let mut at = 0;
    for link in context_links(words) {
        out.push_str(&words[at..link.range.start]);
        let start = out.len();
        let record = record(context, link.id);
        let text = |name: &str| record.and_then(|record| record[name].as_str());
        let carried = |picture: bool| {
            let id = text("attachmentId")?;
            attached
                .iter()
                .find(|one| one.id == id && one.picture == picture)
        };
        match carried(false).filter(|one| one.pasted && text("kind") == Some("file")) {
            Some(one) => out.push_str(one.label()),
            None => out.push_str(&link.name()),
        }
        let opens = match text("kind") {
            None => Opens::Gone,
            Some("mention") => {
                text("path").map_or(Opens::Nothing, |path| Opens::File(path.to_owned()))
            }
            Some("thread") => {
                text("threadId").map_or(Opens::Nothing, |id| Opens::Thread(id.to_owned()))
            }
            Some("review-comment") => record
                .and_then(|record| record["pullRequest"]["url"].as_str())
                .filter(|url| url.starts_with("https://") || url.starts_with("http://"))
                .map_or(Opens::Nothing, |url| Opens::Page(url.to_owned())),
            Some("image") => {
                carried(true).map_or(Opens::Gone, |one| Opens::Picture(one.id.clone()))
            }
            Some("file") => {
                carried(false).map_or(Opens::Gone, |one| Opens::Attachment(one.id.clone()))
            }
            Some("terminal" | "element" | "preview-annotation" | "skill") => Opens::Details,
            Some(_) => Opens::Nothing,
        };
        chips.push(Chip {
            range: start..out.len(),
            opens,
        });
        at = link.range.end;
    }
    out.push_str(&words[at..]);
    (out, chips)
}

/// The threads that were given with a message.
pub fn threads(context: &Value) -> impl Iterator<Item = &str> {
    let records = context["records"].as_array().into_iter().flatten();
    records
        .filter(|record| record["kind"] == "thread")
        .filter_map(|record| record["threadId"].as_str())
}

/// The words only name the message's files, which then show as their cards, without a bubble.
#[must_use]
pub fn only_files(words: &str, context: &Value, attached: &[Attached]) -> bool {
    if attached.is_empty() || attached.iter().any(|one| one.picture) {
        return false;
    }
    let (shown, chips) = chips(words, context, attached);
    let mut at = 0;
    for chip in chips {
        if matches!(chip.opens, Opens::Attachment(_)) {
            if !shown[at..chip.range.start].trim().is_empty() {
                return false;
            }
            at = chip.range.end;
        }
    }
    shown[at..].trim().is_empty()
}

fn record<'a>(context: &'a Value, id: &str) -> Option<&'a Value> {
    let records = context["records"].as_array()?;
    records.iter().find(|record| record["contextId"] == id)
}

/// What a terminal excerpt or a part of a page holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub title: String,
    pub note: String,
    /// Text in a fixed width.
    pub code: String,
    /// The skill this is, whose description and instructions the provider's list has.
    pub skill: Option<String>,
    /// The card of an annotation, which shows it in place of the fields above.
    pub annotation: Option<crate::browser_draw::card::Card>,
}

/// What a card says of a picked element: its component, the file and line it is from, and the
/// selector.
fn element_lines(element: &Value) -> impl Iterator<Item = String> {
    let text = |value: &Value| {
        value
            .as_str()
            .filter(|one| !one.is_empty())
            .map(str::to_owned)
    };
    let source = &element["source"];
    let location = text(&source["fileName"]).map(|mut location| {
        if let Some(line) = source["lineNumber"].as_u64() {
            location = format!("{location}:{line}");
            if let Some(column) = source["columnNumber"].as_u64() {
                location = format!("{location}:{column}");
            }
        }
        location
    });
    let component = text(&element["componentName"]).map(|name| format!("<{name}>"));
    [component, location, text(&element["selector"])]
        .into_iter()
        .flatten()
}

/// Those of a message's contexts that open under it.
#[must_use]
pub fn held(context: &Value) -> Vec<Held> {
    let records = context["records"].as_array();
    let held = |record: &Value| {
        let text = |name: &str| record[name].as_str().unwrap_or_default().trim().to_owned();
        let page = || match text("pageTitle") {
            title if title.is_empty() => text("pageUrl"),
            title => title,
        };
        match record["kind"].as_str()? {
            "terminal" => {
                let (from, to) = (record["lineStart"].as_u64()?, record["lineEnd"].as_u64()?);
                let lines = if from == to {
                    format!("line {from}")
                } else {
                    format!("lines {from}-{to}")
                };
                Some(Held {
                    title: format!("{} {lines}", text("terminalLabel")),
                    note: String::new(),
                    code: text("text"),
                    skill: None,
                    annotation: None,
                })
            }
            "element" => Some(Held {
                title: page(),
                note: match text("selector") {
                    selector if selector.is_empty() => format!("<{}>", text("tagName")),
                    selector => selector,
                },
                code: text("htmlPreview"),
                skill: None,
                annotation: None,
            }),
            "preview-annotation" => {
                let elements = record["elements"].as_array().into_iter().flatten();
                let lines = elements.flat_map(element_lines);
                Some(Held {
                    title: page(),
                    note: text("comment"),
                    code: lines.collect::<Vec<_>>().join("\n"),
                    skill: None,
                    annotation: crate::browser_draw::card::card(
                        record,
                        records.map_or(&[][..], Vec::as_slice),
                    ),
                })
            }
            "skill" => {
                let name = text("name");
                let title = match text("label") {
                    label if label.is_empty() => name.clone(),
                    label => label,
                };
                Some(Held {
                    title,
                    note: String::new(),
                    code: String::new(),
                    skill: Some(name),
                    annotation: None,
                })
            }
            _ => None,
        }
    };
    records.into_iter().flatten().filter_map(held).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::attached::attached;

    fn sent(more: Value) -> TurnItem {
        let mut item = json!({
            "id": "i", "type": "user_message", "ordinal": 1, "status": "completed",
            "messageId": "m", "createdBy": "user", "creationSource": "web", "text": "Run it",
        });
        for (name, value) in more.as_object().expect("an object") {
            item[name.as_str()] = value.clone();
        }
        serde_json::from_value(item).expect("an item")
    }

    #[test]
    fn a_message_is_of_the_one_who_sent_it() {
        let of = |more: Value| author(&sent(more));
        assert_eq!(of(json!({})), (Author::You, None));
        assert_eq!(
            of(json!({"createdBy": "agent", "creationSource": "server"})).0,
            Author::T3Code
        );
        let agent = json!({"createdBy": "agent", "creationSource": "mcp", "senderThreadId": "t9"});
        let Author::Agent(sender) = of(agent).0 else {
            panic!("an agent's")
        };
        assert_eq!(sender.thread.as_deref(), Some("t9"));
        assert_eq!(
            of(json!({"scheduledTaskId": "nightly"})).0,
            Author::Automation(Some("nightly".into()))
        );
        let old = json!({
            "createdBy": "agent",
            "messageId": "scheduled-task-message:nightly:17:manual",
            "text": "[Triggered by schedule task: Nightly]\n\nTidy up",
        });
        let tidy = Some("Tidy up".to_owned());
        assert_eq!(of(old), (Author::Automation(Some("nightly".into())), tidy));
        let guest = json!({"context": {"guest": {"name": "Ada", "text": "hello"}}});
        assert_eq!(
            of(guest),
            (Author::Guest("Ada".into()), Some("hello".into()))
        );
        let moved = json!({
            "createdBy": "agent", "messageId": "thread:import:0af1:continue",
            "linkedSender": {"environmentId": "far", "threadId": "t", "title": "T"},
        });
        assert_eq!(of(moved).0, Author::Moved(Some("far".into())));
        let files = format!("Ultrathink: {ONLY_FILES}");
        assert_eq!(of(json!({"text": files})).1, Some(String::new()));
    }

    #[test]
    fn a_failure_says_what_the_web_app_says() {
        let limit = json!({"class": "usage_limit", "message": "Out of turns"});
        let one = Failure::of(None, "failed", &limit, &Value::Null);
        assert_eq!(one.label, "Usage limit reached");
        assert!(one.limit && one.failed);
        let other = json!({"class": "provider_error", "message": "Overloaded."});
        let again = json!({"attempt": 2, "maxAttempts": 5, "retryDelayMs": 1500});
        let one = Failure::of(Some("Ignored"), "running", &other, &again);
        assert_eq!(one.label, "Retrying provider (2/5)");
        assert_eq!(one.detail, "Overloaded. Retrying in 1.5s.");
        let now = 1_800_000_000_000;
        let zone = TimeZone::get("Europe/Berlin").expect("a zone");
        let words = limit_words_in(Some(now + 60_000), now, &zone);
        assert_eq!(
            words,
            "Usage limit reached. Retry after 9:01 AM (Europe/Berlin)."
        );
        assert_eq!(limit_words_in(None, now, &zone), "Usage limit reached.");
        let once = json!({"attempt": 1, "maxAttempts": null, "retryDelayMs": null});
        let one = Failure::of(None, "completed", &other, &once);
        assert_eq!(one.label, "Provider recovered (1 retry)");
    }

    #[test]
    fn a_plugins_server_is_called_by_its_own_name() {
        assert_eq!(
            notice_words(
                "Failed to connect to plugin:acme:linear-mcp right now.",
                None
            ),
            "Failed to connect to linear-mcp right now."
        );
        assert_eq!(
            notice_words(
                "MCP server \"plugin:figma:figma\" requires authentication.",
                Some("plugin:figma:figma")
            ),
            "MCP server \"figma\" requires authentication."
        );
        assert_eq!(notice_words("No plugins here.", None), "No plugins here.");
    }

    #[test]
    fn context_links_become_chips_that_open_what_they_stand_for() {
        let context = json!({"records": [
            {"kind": "mention", "contextId": "a", "path": "src/tide.rs"},
            {"kind": "terminal", "contextId": "b", "terminalLabel": "shell",
             "lineStart": 2, "lineEnd": 3, "text": "one\ntwo"},
        ]});
        let words = "See [tide.rs](t3-context://v1/mention/a) and \
                     [shell](t3-context://v1/terminal/b) [gone](t3-context://v1/skill/c)";
        let (shown, chips) = chips(words, &context, &[]);
        assert_eq!(shown, "See tide.rs and shell gone");
        let opens: Vec<&Opens> = chips.iter().map(|chip| &chip.opens).collect();
        assert_eq!(
            opens,
            [
                &Opens::File("src/tide.rs".into()),
                &Opens::Details,
                &Opens::Gone
            ]
        );
        assert_eq!(&shown[chips[1].range.clone()], "shell");
        assert_eq!(held(&context)[0].title, "shell lines 2-3");
    }

    #[test]
    fn a_files_chip_opens_it_and_one_that_did_not_come_along_is_gone() {
        let context = json!({"records": [
            {"kind": "file", "contextId": "a", "attachmentId": "f1", "name": "paste.txt"},
            {"kind": "file", "contextId": "b", "attachmentId": "f2", "name": "lost.csv"},
        ]});
        let words = "[paste.txt](t3-context://v1/file/a) [lost.csv](t3-context://v1/file/b)";
        let carried = attached(&[json!({
            "type": "file", "id": "f1", "name": "paste.txt", "sizeBytes": 2048,
            "source": {"_tag": "pasted-text"},
        })]);
        let (shown, chips) = chips(words, &context, &carried);
        assert_eq!(shown, "Pasted text lost.csv");
        let opens: Vec<&Opens> = chips.iter().map(|chip| &chip.opens).collect();
        assert_eq!(opens, [&Opens::Attachment("f1".into()), &Opens::Gone]);
        assert_eq!(carried[0].facts(), "2.00 KB");
        let alone = "[paste.txt](t3-context://v1/file/a)\n";
        assert!(only_files(alone, &context, &carried));
        assert!(!only_files(words, &context, &carried));
    }

    #[test]
    fn a_picture_opens_and_a_skill_tells_what_it_is_for() {
        let context = json!({"records": [
            {"kind": "image", "contextId": "a", "attachmentId": "p1", "name": "buoy.png"},
            {"kind": "skill", "contextId": "b", "name": "tides", "label": "Tides"},
            {"kind": "environment", "contextId": "c", "environmentId": "e", "label": "devbox"},
        ]});
        let words = "[buoy.png](t3-context://v1/image/a) [Tides](t3-context://v1/skill/b) \
                     [devbox](t3-context://v1/environment/c)";
        let carried = attached(&[json!({"type": "image", "id": "p1", "name": "buoy.png"})]);
        let (_, chips) = chips(words, &context, &carried);
        let opens: Vec<&Opens> = chips.iter().map(|chip| &chip.opens).collect();
        assert_eq!(
            opens,
            [
                &Opens::Picture("p1".into()),
                &Opens::Details,
                &Opens::Nothing
            ]
        );
        let held = held(&context);
        assert_eq!(held.len(), 1);
        assert_eq!(held[0].skill.as_deref(), Some("tides"));
    }

    #[test]
    fn a_picked_elements_card_says_its_component_and_where_it_is_from() {
        let element = json!({"componentName": "GoButton", "selector": "#go", "source":
            {"fileName": "src/Go.tsx", "lineNumber": 7, "columnNumber": 3}});
        let context = json!({"records": [{"kind": "preview-annotation", "contextId": "a",
            "pageUrl": "http://here/", "elements": [element]}]});
        assert_eq!(held(&context)[0].code, "<GoButton>\nsrc/Go.tsx:7:3\n#go");
    }
}
