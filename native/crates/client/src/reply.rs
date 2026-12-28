//! "Reply to this response": the next message names an earlier answer. It goes as a `response`
//! context record with a link to it in front of the words (`responseContextRecord`,
//! `withReplyReference`). Only which answer it is and how it starts travel: the agent reads the
//! rest by the item's id.

use serde_json::{Map, Value, json};

use crate::forks::aside::{label_or, scoped_id};
use crate::quotes::{self, context_links};

/// `RESPONSE_LABEL_MAX_CHARS`, in UTF-16 units.
const LABEL: usize = 64;
/// How many subagents a reply names.
const MOST_SUBAGENTS: usize = 20;

/// The answer that is replied to.
#[derive(Clone, Copy, Debug)]
pub struct Answer<'a> {
    pub environment: &'a str,
    pub thread: &'a str,
    /// What a quote names it by.
    pub message: &'a str,
    /// The turn item, which the agent reads it by.
    pub item: &'a str,
    /// Its Markdown as shown.
    pub words: &'a str,
}

/// A subagent whose result the answer reported on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Subagent {
    pub thread: String,
    pub title: String,
    /// Set where its thread is on a linked server.
    pub environment: Option<String>,
}

/// None for an answer without words. One record for each answer, so that replying to it again
/// makes the same link.
#[must_use]
pub fn record(answer: &Answer, subagents: &[Subagent]) -> Option<Value> {
    let selector = quotes::opening(answer.words)?;
    let mut units = 0;
    let short: String = { selector.text.chars() }
        .take_while(|letter| {
            units += letter.len_utf16();
            units <= LABEL
        })
        .collect();
    let mut record = json!({
        "version": 1,
        "kind": "response",
        "contextId": scoped_id("response", answer.message),
        "label": label_or(&short, "response"),
        "citation": {
            "version": 1,
            "environmentId": answer.environment,
            "threadId": answer.thread,
            "messageId": answer.message,
            "text": selector.text,
            "start": selector.start,
            "end": selector.end,
            "prefix": selector.prefix,
            "suffix": selector.suffix,
        },
        "itemId": answer.item,
    });
    if !subagents.is_empty() {
        let named = subagents.iter().take(MOST_SUBAGENTS).map(|one| {
            let mut named = Map::new();
            named.insert("threadId".into(), one.thread.clone().into());
            if let Some(environment) = &one.environment {
                named.insert("environmentId".into(), environment.clone().into());
            }
            named.insert("title".into(), label_or(&one.title, "response").into());
            Value::from(named)
        });
        record["subagents"] = named.collect();
    }
    Some(record)
}

/// The words with the reply in front of them. Words that already link to that answer, from a
/// pasted card or a message that came back, keep their one link.
#[must_use]
pub fn led(words: &str, record: &Value) -> String {
    let (Some(id), Some(label)) = (record["contextId"].as_str(), record["label"].as_str()) else {
        return words.to_owned();
    };
    if context_links(words).iter().any(|link| link.id == id) {
        return words.to_owned();
    }
    format!("[{label}](t3-context://v1/response/{id}) {words}")
}

/// The replies that a sent message makes, and its words without their links: each shows as a card
/// over the words.
#[must_use]
pub fn sent<'a>(words: &str, context: &'a Value) -> (Vec<&'a Value>, String) {
    let records = context["records"].as_array();
    let mut replies = Vec::new();
    let mut rest = String::with_capacity(words.len());
    let mut at = 0;
    for link in context_links(words) {
        let found = records.into_iter().flatten().find(|record| {
            record["kind"] == "response"
                && record["contextId"] == link.id
                && record["citation"].is_object()
        });
        let Some(record) = found else {
            continue;
        };
        rest.push_str(&words[at..link.range.start]);
        at = link.range.end;
        at += usize::from(words[at..].starts_with(' '));
        replies.push(record);
    }
    rest.push_str(&words[at..]);
    (replies, rest)
}

/// What the bar over the message field says of a pending reply: its title, and how the answer
/// starts.
#[must_use]
pub fn banner(record: &Value) -> (String, String) {
    let titles = record["subagents"].as_array().into_iter().flatten();
    let titles: Vec<&str> = titles.filter_map(|one| one["title"].as_str()).collect();
    let title = if titles.is_empty() {
        "Replying to".to_owned()
    } else {
        format!("Replying to {}", titles.join(", "))
    };
    let text = record["citation"]["text"].as_str().unwrap_or_default();
    let flat = text.split(quotes::space).filter(|word| !word.is_empty());
    let flat = flat.collect::<Vec<_>>().join(" ");
    let mut units = 0;
    let mut short: String = { flat.chars() }
        .take_while(|letter| {
            units += letter.len_utf16();
            units <= LABEL
        })
        .collect();
    if short.len() < flat.len() {
        short.push('…');
    }
    (title, short)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(words: &str) -> Answer<'_> {
        Answer {
            environment: "env",
            thread: "thread:1",
            message: "message:1",
            item: "item:1",
            words,
        }
    }

    #[test]
    fn a_reply_names_the_answer_and_how_it_starts() {
        let record =
            record(&answer("## All done\n\nThe **lamp** is [lit]."), &[]).expect("a record");
        // A colon is not a letter of an id: the id is a slug with a hash.
        let id = record["contextId"].as_str().expect("an id");
        assert!(id.starts_with("response_message-1-"), "{id}");
        assert_eq!(record["label"], "All done The lamp is lit .");
        // As upstream's own reader has it (`tests/upstream/quotes.mjs`).
        assert_eq!(
            record["citation"]["text"],
            "All done\n\n\nThe lamp is [lit]."
        );
        assert_eq!(record["citation"]["start"], 0);
        assert_eq!(record["itemId"], "item:1");
        assert_eq!(record["subagents"], Value::Null);
    }

    #[test]
    fn an_answer_without_words_takes_no_reply() {
        assert_eq!(record(&answer("  \n "), &[]), None);
    }

    #[test]
    fn a_long_answer_sends_only_its_opening() {
        let words = "word ".repeat(200);
        let record = record(&answer(&words), &[]).expect("a record");
        let text = record["citation"]["text"].as_str().expect("text");
        assert_eq!(text.len(), 300);
    }

    #[test]
    fn the_reply_leads_the_words_once_and_shows_apart_from_them() {
        let child = Subagent {
            thread: "thread:2".to_owned(),
            title: "Look [here]".to_owned(),
            environment: None,
        };
        let record = record(&answer("Yes."), &[child]).expect("a record");
        assert_eq!(record["subagents"][0]["title"], "Look here");
        let words = led("And the other one?", &record);
        assert!(
            words.starts_with("[Yes.](t3-context://v1/response/"),
            "{words}"
        );
        assert_eq!(led(&words, &record), words);
        let context = json!({"version": 1, "records": [record]});
        let (replies, rest) = sent(&words, &context);
        assert_eq!(replies.len(), 1);
        assert_eq!(rest, "And the other one?");
        assert_eq!(banner(replies[0]).0, "Replying to Look here");
    }
}
