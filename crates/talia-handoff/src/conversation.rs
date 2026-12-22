//! The conversation a move takes along, and what its subagents were asked and
//! last reported: they stay here, and the agent that goes on over there cannot
//! ask this machine for them (`ThreadHandoff.ts`, `conversation` and
//! `subagentReports`).

use serde_json::{Value, json};
use talia_contracts::{
    OrchestrationV2ConversationMessageRole as Role, OrchestrationV2Subagent as Subagent,
};
use talia_kernel::RecordFilter;
use talia_model::{RecordField, Thread, ThreadId, Timestamp};
use talia_prims::js;

use crate::refusal::Refusal;
use crate::service::Moves;

const MAX_MESSAGES: usize = 2_000;
const MAX_MESSAGE_CHARS: i64 = 200_000;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const MAX_SUBAGENTS: usize = 500;
const MAX_REPORT_CHARS: i64 = 8_000;
const MAX_REPORTS_CHARS: i64 = 150_000;
const MAX_LISTING_CHARS: usize = 190_000;
/// Reports are joined up to this, so a long one cannot crowd out the others.
const REPORT_MESSAGE_BYTES: usize = 12_000;

/// A subagent with the thread it ran in.
pub(crate) struct Child {
    pub subagent: Subagent,
    pub thread: Option<Thread>,
    last: Option<String>,
}

/// The thread's subagents, newest last.
pub(crate) struct Subagents {
    pub listed: Vec<Child>,
    unlisted: usize,
}

/// Where the work of one subagent's own checkout is after the move.
#[derive(Clone, Debug)]
pub(crate) struct Carried {
    /// The checkout it was in here; `None` for a branch an earlier move carried.
    pub cwd: Option<String>,
    pub branch: String,
    pub commit: Option<String>,
    pub uncommitted: bool,
    pub lfs: bool,
    pub separate_index: bool,
    /// Its work was pushed: the remote has this commit.
    pub pushed_commit: Option<String>,
    /// Why it stayed behind.
    pub left: Option<String>,
}

fn bytes_of(message: &Value) -> usize {
    talia_json::stringify(message).len()
}

fn cut(text: &str, chars: i64) -> String {
    js::slice(text, 0, Some(chars)).into_owned()
}

fn iso(at: Timestamp) -> Value {
    serde_json::to_value(at).unwrap_or_default()
}

fn checkout_report(moved: Option<&Carried>) -> Option<String> {
    let moved = moved?;
    if let Some(commit) = &moved.pushed_commit {
        return Some(format!("Its work is on the remote at commit {commit}."));
    }
    if let Some(left) = &moved.left {
        return Some(format!(
            "The work in its own checkout stayed on that machine. {left}"
        ));
    }
    moved.commit.as_ref()?;
    let place = format!(
        "The work from its own checkout is here as the branch {}",
        moved.branch
    );
    Some(if moved.separate_index {
        format!(
            "{place}. Its last commit holds the working tree and its parent holds the staged version."
        )
    } else if moved.uncommitted {
        format!("{place}, whose last commit holds what was uncommitted when the thread moved.")
    } else {
        format!("{place}.")
    })
}

/// History selection keeps or drops whole messages.
fn report_messages(summary: String, sections: Vec<String>) -> Vec<String> {
    let mut bytes = bytes_of(&json!(summary));
    let mut reports = vec![summary];
    for section in sections {
        let size = bytes_of(&json!(section)) + 4;
        match reports.last_mut() {
            Some(last) if bytes + size <= REPORT_MESSAGE_BYTES => {
                last.push_str("\n\n");
                last.push_str(&section);
                bytes += size;
            }
            _ => {
                reports.push(section);
                bytes = size;
            }
        }
    }
    reports
}

impl Subagents {
    /// The messages that tell of the subagents, newest report first.
    pub fn reports(&self, extras: &[Carried]) -> Vec<String> {
        if self.listed.is_empty() && extras.is_empty() {
            return Vec::new();
        }
        let mut budget = MAX_REPORTS_CHARS;
        let mut listing = 0;
        let mut unfit = 0;
        let mut sections = Vec::new();
        // Newest first: when there are too many to carry in full, the older ones keep one line.
        for child in self.listed.iter().rev() {
            let Child {
                subagent,
                thread,
                last,
            } = child;
            let worktree = thread.as_ref().and_then(|it| it.worktree_path.as_ref());
            let moved = worktree.and_then(|path| {
                extras
                    .iter()
                    .rfind(|extra| extra.cwd.as_deref() == Some(path.as_str()))
            });
            let title = subagent.title.clone();
            let title = title.or_else(|| thread.as_ref().map(|it| it.title.to_string()));
            let title = cut(title.as_deref().unwrap_or("Subagent"), 200);
            let status = serde_json::to_value(subagent.status).unwrap_or_default();
            let heading = format!("{title} ({})", status.as_str().unwrap_or_default());
            let place = checkout_report(moved);
            let task = js::trim(&subagent.prompt);
            let said = subagent
                .result
                .as_deref()
                .map(js::trim)
                .filter(|it| !it.is_empty())
                .or(last.as_deref().filter(|it| !it.is_empty()))
                .or_else(|| {
                    let progress = subagent.progress.as_ref().and_then(|it| it.as_deref());
                    progress.map(js::trim).filter(|it| !it.is_empty())
                })
                .unwrap_or("It reported nothing.");
            let section = if budget > 0 {
                let mut parts = vec![
                    format!("## {heading}"),
                    format!("Task: {}", cut(task, 2_000)),
                ];
                parts.extend(place);
                parts.push(cut(said, MAX_REPORT_CHARS));
                parts.join("\n\n")
            } else {
                let mut parts = vec![
                    format!("- {heading}"),
                    format!("Task: {}", cut(task, 100)),
                    format!("Report: {}", cut(said, 160)),
                ];
                parts.extend(place);
                collapsed(&parts.join(" "))
            };
            let length = js::utf16_len(&section);
            if listing + length > MAX_LISTING_CHARS {
                unfit += 1;
                continue;
            }
            budget -= i64::try_from(length).unwrap_or(i64::MAX);
            listing += length + 2;
            sections.push(section);
        }
        let branches: Vec<String> = extras
            .iter()
            .filter(|extra| extra.commit.is_some())
            .map(|extra| {
                let lfs = if extra.lfs { " (Git LFS pointers)" } else { "" };
                format!("{}{lfs}", extra.branch)
            })
            .collect();
        let missing: Vec<String> = extras
            .iter()
            .filter(|extra| extra.cwd.is_none())
            .filter_map(|extra| {
                let left = extra.left.as_ref()?;
                Some(format!("{} stayed behind. {left}", extra.branch))
            })
            .collect();
        let names = branches.join(", ");
        let long = js::utf16_len(&names) > 4_000;
        let mut summary = vec![
            "Subagents this thread started before it moved stayed on the source machine. Their reports are in the imported conversation.".to_owned(),
        ];
        if !names.is_empty() {
            summary.push(if long {
                format!(
                    "This move carried {} branches. List them with git branch --list 't3code/moved/*'.",
                    branches.len()
                )
            } else {
                format!("Branches carried by this move: {names}.")
            });
        }
        if !missing.is_empty() {
            summary.push(format!(
                "{} previously carried branches did not move this time.",
                missing.len()
            ));
        }
        if self.unlisted + unfit > 0 {
            summary.push(format!(
                "{} earlier subagents are not listed.",
                self.unlisted + unfit
            ));
        }
        if long {
            sections.extend(missing);
            sections.extend(branches.iter().map(|branch| format!("- {branch}")));
        } else {
            sections.extend(missing);
        }
        report_messages(summary.join("\n\n"), sections)
    }
}

/// `replace(/\s+/g, " ")`.
fn collapsed(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for ch in text.chars() {
        if js::is_js_whitespace(ch) {
            space = true;
            continue;
        }
        if space {
            out.push(' ');
            space = false;
        }
        out.push(ch);
    }
    if space {
        out.push(' ');
    }
    out
}

impl Moves {
    pub async fn subagents(&self, thread_id: &ThreadId) -> Subagents {
        let filter = RecordFilter::default();
        let records = self
            .records(thread_id, &[RecordField::Subagents], filter)
            .await;
        let all = records.map(|it| it.subagents).unwrap_or_default();
        let unlisted = all.len().saturating_sub(MAX_SUBAGENTS);
        let mut listed = Vec::new();
        for subagent in all.into_iter().skip(unlisted) {
            let mut child = Child {
                subagent,
                thread: None,
                last: None,
            };
            if let Some(id) = &child.subagent.child_thread_id {
                let silent = child
                    .subagent
                    .result
                    .as_deref()
                    .is_none_or(|it| js::trim(it).is_empty());
                let fields: &[RecordField] = match silent {
                    true => &[RecordField::Messages],
                    false => &[],
                };
                let filter = RecordFilter {
                    message_roles: Some(vec!["assistant"]),
                    recent_message_limit: Some(1),
                    ..RecordFilter::default()
                };
                if let Ok(records) = self.records(id, fields, filter).await {
                    let last = records.messages.last();
                    child.last = last.map(|it| cut(js::trim(&it.text), MAX_REPORT_CHARS));
                    child.thread = Some(records.thread);
                }
            }
            listed.push(child);
        }
        Subagents { listed, unlisted }
    }

    /// The messages the thread there begins with.
    pub async fn conversation(
        &self,
        thread_id: &ThreadId,
        reports: Vec<String>,
    ) -> Result<Vec<Value>, Refusal> {
        let filter = RecordFilter {
            message_roles: Some(vec!["user", "assistant"]),
            ..RecordFilter::default()
        };
        let records = self
            .records(thread_id, &[RecordField::Messages], filter)
            .await
            .map_err(|_| Refusal::failed("The conversation could not be read."))?;
        let now = iso(self.services.env.get().now());
        let reports: Vec<Value> = reports
            .into_iter()
            .map(|text| json!({ "role": "assistant", "text": text, "createdAt": now }))
            .collect();
        let mut bytes: usize = reports.iter().map(|it| bytes_of(it) + 1).sum();
        // Newest first until the reports are in.
        let mut messages: Vec<Value> = Vec::new();
        // Upstream's read is limited to the newest, which the reader here does
        // not do yet (`recentMessageLimit`).
        for message in records.messages.iter().rev().take(MAX_MESSAGES) {
            if messages.len() + reports.len() == MAX_MESSAGES {
                break;
            }
            let notification = matches!(message.notification, Some(Some(_)));
            let delegated = matches!(message.delegated_completion, Some(Some(_)));
            if message.streaming || notification || delegated || js::trim(&message.text).is_empty()
            {
                continue;
            }
            let role = match message.role {
                Role::User => "user",
                _ => "assistant",
            };
            let imported = json!({
                "role": role,
                "text": cut(&message.text, MAX_MESSAGE_CHARS),
                "createdAt": iso(message.created_at),
            });
            bytes += bytes_of(&imported) + 1;
            if bytes > MAX_BYTES {
                break;
            }
            messages.push(imported);
        }
        if !reports.is_empty() {
            // Both import budgets favor recent messages. Keep the last exchange after the reports.
            let first = |role: &str| messages.iter().position(|it| it["role"] == role);
            let after = [first("user"), first("assistant")];
            let at = after.into_iter().flatten().max().map_or(0, |at| at + 1);
            messages.splice(at..at, reports);
        }
        messages.reverse();
        Ok(messages)
    }
}
