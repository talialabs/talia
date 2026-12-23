//! What a pull request's page puts into a message: a question about it, its explanation, one
//! remark of its conversation (`buildAskAboutPullRequestHandoff`,
//! `buildExplainPullRequestHandoff`, `buildPullRequestCommentContext`).

use crate::commits::pulls::Detail;
use crate::pull_talk::{Remark, Thread};
use crate::pull_timeline::visible_body;
use crate::pullwork::{self, Subject};
use crate::review::Record;

const ANSWER: &str = "Answer the question asked in this message. Do not change any code, and do \
not check anything out unless asked to.";

/// `PR` and `pull request`, or what the forge of this one calls it.
#[must_use]
pub fn terms(url: &str) -> (&'static str, &'static str) {
    pullwork::words(url)
}

/// `buildExplainPullRequestHandoff`'s instructions.
fn explained(term: &str) -> [String; 2] {
    [
        format!(
            "Walk through this {term} as if the reader is reviewing it for the first time. \
             Cover, in this order: what the change is for; how it goes about it, file by file \
             where that matters; anything surprising or risky in it; and what is worth reading \
             closely before approving."
        ),
        "Read the diff before answering, and say plainly where you are unsure rather than \
         filling the gap. Explain only. Do not change any code."
            .to_owned(),
    ]
}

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
    let (_, term) = terms(&detail.url);
    let mut record = reference(detail, number);
    record.text = format!("{}\n{}", record.text, explained(term).join("\n"));
    (format!("Explain this {term}."), record)
}

/// One comment brought in to talk about; none where it has no words.
#[must_use]
pub fn comment(detail: &Detail, number: u64, said: &Remark) -> Option<Record> {
    let path = said.path.as_deref();
    remark(detail, number, &said.id, &said.author, &said.body, path)
}

/// The same of a comment that is not held as one: a review of the timeline.
#[must_use]
pub fn remark(
    detail: &Detail,
    number: u64,
    id: &str,
    author: &str,
    body: &str,
    path: Option<&str>,
) -> Option<Record> {
    let body = visible_body(&body.replace("\r\n", "\n"))?;
    Some(Record {
        version: 1,
        context_id: pullwork::scoped_id(&format!("pr-comment:{}:comment:{id}", detail.url)),
        kind: "review-comment".to_owned(),
        label: format!("#{number}"),
        section_id: format!("pull-request:{number}"),
        section_title: format!("PR #{number} conversation"),
        file_path: path.map_or_else(|| format!("@{author}"), str::to_owned),
        range_label: "comment".to_owned(),
        text: format!("{author}: {}", body.trim()),
        ..Record::default()
    })
}

/// A conversation on a line, whole.
#[must_use]
pub fn conversation(detail: &Detail, number: u64, thread: &Thread) -> Option<Record> {
    let said: Vec<String> = { thread.comments.iter() }
        .filter_map(|one| {
            let body = visible_body(&one.body.replace("\r\n", "\n"))?;
            Some(format!("{}: {}", one.author, body.trim()))
        })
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
