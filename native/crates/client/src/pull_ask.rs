//! What a pull request's page puts into a message: a question about it, its explanation, one
//! remark of its conversation (`buildAskAboutPullRequestHandoff`,
//! `buildExplainPullRequestHandoff`, `buildPullRequestCommentContext`).

use crate::commits::pulls::Detail;
use crate::pull_talk::{Remark, Thread};
use crate::pullwork::{self, Subject};
use crate::review::Record;

const ANSWER: &str = "Answer the question asked in this message. Do not change any code, and do \
not check anything out unless asked to.";

const EXPLAIN: [&str; 2] = [
    "Walk through this pull request as if the reader is reviewing it for the first time. Cover, \
in this order: what the change is for; how it goes about it, file by file where that matters; \
anything surprising or risky in it; and what is worth reading closely before approving.",
    "Read the diff before answering, and say plainly where you are unsure rather than filling \
the gap. Explain only. Do not change any code.",
];

/// The chip that says which pull request it is, with nothing asked of it.
#[must_use]
pub fn reference(detail: &Detail, number: u64) -> Record {
    let mut record = pullwork::context_record(&Subject::of(detail, number));
    if let Some(pull) = record.pull_request.as_mut() {
        pull["state"] = detail.state.clone().into();
    }
    record
}

/// "Ask a question": the reader writes it.
#[must_use]
pub fn question(detail: &Detail, number: u64) -> (String, Record) {
    let mut record = reference(detail, number);
    record.text = format!("{}\n{ANSWER}", record.text);
    (String::new(), record)
}

/// "Explain this PR".
#[must_use]
pub fn explain(detail: &Detail, number: u64) -> (String, Record) {
    let mut record = reference(detail, number);
    record.text = format!("{}\n{}", record.text, EXPLAIN.join("\n"));
    ("Explain this pull request.".to_owned(), record)
}

/// One comment brought in to talk about; none where it has no words.
#[must_use]
pub fn comment(detail: &Detail, number: u64, said: &Remark) -> Option<Record> {
    let body = said.body.replace("\r\n", "\n");
    let body = body.trim();
    if body.is_empty() {
        return None;
    }
    let path = said.path.clone();
    Some(Record {
        version: 1,
        context_id: pullwork::scoped_id(&format!("pr-comment:{}:comment:{}", detail.url, said.id)),
        kind: "review-comment".to_owned(),
        label: format!("#{number}"),
        section_id: format!("pull-request:{number}"),
        section_title: format!("PR #{number} conversation"),
        file_path: path.unwrap_or_else(|| format!("@{}", said.author)),
        range_label: "comment".to_owned(),
        text: format!("{}: {body}", said.author),
        ..Record::default()
    })
}

/// A conversation on a line, whole.
#[must_use]
pub fn conversation(detail: &Detail, number: u64, thread: &Thread) -> Option<Record> {
    let said: Vec<String> = { thread.comments.iter() }
        .filter(|one| !one.body.trim().is_empty())
        .map(|one| format!("{}: {}", one.author, one.body.replace("\r\n", "\n").trim()))
        .collect();
    if said.is_empty() {
        return None;
    }
    let before = if thread.side.as_deref() == Some("left") {
        " (before)"
    } else {
        ""
    };
    let line = { thread.line }.map_or_else(|| "file".to_owned(), |line| format!("L{line}{before}"));
    let index = usize::try_from(thread.line.unwrap_or(1).saturating_sub(1)).unwrap_or(0);
    Some(Record {
        version: 1,
        context_id: pullwork::scoped_id(&format!("pr-comment:{}:thread:{}", detail.url, thread.id)),
        kind: "review-comment".to_owned(),
        label: format!("#{number}"),
        section_id: format!("pull-request:{number}"),
        section_title: format!("PR #{number} review"),
        file_path: thread.path.clone().unwrap_or_default(),
        start_index: index,
        end_index: index,
        range_label: line,
        text: said.join("\n"),
        ..Record::default()
    })
}
