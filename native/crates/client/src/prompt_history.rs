//! Up and Down in the message field: the thread's earlier messages come back into it
//! (`composerPromptHistory.ts`).

use std::ops::Range;
use std::sync::Arc;

use serde_json::Value;

use crate::events::Author;
use crate::many::trim_message;
use crate::quotes::context_links;
use crate::rewind::{ATTACHMENTS_ONLY, PLAN_IMPLEMENTATION, ULTRATHINK};
use crate::thread::{Item, Kind};

/// A message as the field can hold it, with the records its chips need.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub id: String,
    pub prompt: String,
    pub records: Vec<Value>,
}

/// The message that was brought back last. It holds only while the field still says that.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Position {
    pub entry: String,
    pub recalled: String,
}

/// What the field is to say now.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub position: Option<Position>,
    pub prompt: String,
    pub records: Vec<Value>,
}

/// The words of a sent message without what the app added, and without chips but those of `kept`
/// (`recallableComposerPrompt`). Empty for a message that the app wrote itself. Blocks of context
/// that old versions of the web app wrote into the words stay, as the conversation shows them.
#[must_use]
pub fn recallable(sent: &str, kept: &[Value]) -> String {
    let sent = trim_message(sent);
    let mut words = sent.strip_prefix(ULTRATHINK).unwrap_or(sent).to_owned();
    let is_kept = |id: &str| kept.iter().any(|one| one["contextId"] == id);
    let gone: Vec<Range<usize>> = { context_links(&words).into_iter() }
        .filter(|link| !is_kept(link.id))
        .map(|link| link.range)
        .collect();
    for Range { mut start, mut end } in gone.into_iter().rev() {
        // One space beside it goes along.
        if words[end..].starts_with(' ') {
            end += 1;
        } else if words[..start].ends_with(' ') {
            start -= 1;
        }
        words.replace_range(start..end, "");
    }
    let words = trim_message(&words);
    if words == ATTACHMENTS_ONLY || words.starts_with(PLAN_IMPLEMENTATION) {
        return String::new();
    }
    words.to_owned()
}

/// What can be brought back of a conversation, the oldest first: what the user typed there, not
/// what automations, other agents and guests sent (`buildComposerPromptHistoryEntries`).
#[must_use]
pub fn entries<'a>(items: impl IntoIterator<Item = &'a Arc<Item>>) -> Vec<Entry> {
    let mut entries: Vec<Entry> = Vec::new();
    for item in items {
        let Kind::User {
            text,
            context,
            author: Author::You,
            ..
        } = &item.kind
        else {
            continue;
        };
        // Mentions of threads and machines are the records that a field can hold again.
        let mention = |one: &&Value| matches!(one["kind"].as_str(), Some("thread" | "environment"));
        let records = context["records"].as_array().into_iter().flatten();
        let mut records: Vec<Value> = records.filter(mention).cloned().collect();
        let prompt = recallable(text, &records);
        if prompt.is_empty() {
            continue;
        }
        let links = context_links(&prompt);
        records.retain(|one| links.iter().any(|link| one["contextId"] == link.id));
        let entry = Entry {
            id: item.message.as_ref().unwrap_or(&item.id).clone(),
            prompt,
            records,
        };
        match entries.last_mut() {
            Some(last) if last.prompt == entry.prompt => *last = entry,
            _ => entries.push(entry),
        }
    }
    entries
}

fn active(entries: &[Entry], position: &Position) -> Option<usize> {
    let by_id = entries.iter().position(|one| one.id == position.entry);
    by_id.or_else(|| {
        entries
            .iter()
            .rposition(|one| one.prompt == position.recalled)
    })
}

/// Up (`back`) or Down in a field that says `current` (`stepComposerPromptHistory`). None when the
/// key is not for the history, or there is nothing further that way.
#[must_use]
pub fn step(
    back: bool,
    entries: &[Entry],
    position: Option<&Position>,
    current: &str,
) -> Option<Step> {
    let at = position
        .filter(|one| one.recalled == current)
        .and_then(|one| active(entries, one));
    let entry = match (back, at) {
        (true, None) if current.is_empty() => entries.last()?,
        (true, Some(at)) => entries.get(at.checked_sub(1)?)?,
        (_, None) => return None,
        (false, Some(at)) => match entries.get(at + 1) {
            Some(entry) => entry,
            None => {
                return Some(Step {
                    position: None,
                    prompt: String::new(),
                    records: Vec::new(),
                });
            }
        },
    };
    Some(Step {
        position: Some(Position {
            entry: entry.id.clone(),
            recalled: entry.prompt.clone(),
        }),
        prompt: entry.prompt.clone(),
        records: entry.records.clone(),
    })
}

/// The cases of `composerPromptHistory.test.ts`, but for those of the old blocks of context.
#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn said(id: &str, text: &str, author: Author, context: Value) -> Arc<Item> {
        Arc::new(Item {
            id: format!("item-{id}"),
            run: None,
            status: crate::thread::Status::Done,
            ending: None,
            started: None,
            completed: None,
            kind: Kind::User {
                steer: None,
                text: text.to_owned(),
                attachments: Vec::new(),
                context,
                retried: false,
                author,
                fresh: false,
                script: None,
                switch: None,
            },
            message: Some(id.to_owned()),
        })
    }

    fn typed(id: &str, text: &str) -> Arc<Item> {
        said(id, text, Author::You, Value::Null)
    }

    fn position(entry: &str, recalled: &str) -> Position {
        Position {
            entry: entry.to_owned(),
            recalled: recalled.to_owned(),
        }
    }

    #[test]
    fn a_sent_message_comes_back_as_it_was_typed() {
        let sent = "Look at [Terminal](t3-context://v1/terminal/term-1) please\n    indented  \
            code\n![image](t3-context://v1/image/img-1)";
        assert_eq!(recallable(sent, &[]), "Look at please\n    indented  code");
        let picture = "![image](t3-context://v1/image/img-1)";
        assert_eq!(recallable(picture, &[]), "");
        let code = "    if ready:\n        print(\"go\")";
        assert_eq!(recallable(code, &[]), code);
        assert_eq!(recallable(&format!("Ultrathink:\n{code}"), &[]), code);
        assert_eq!(recallable(&format!("{picture}\n{code}"), &[]), code);
        assert_eq!(recallable(ATTACHMENTS_ONLY, &[]), "");
        assert_eq!(recallable("PLEASE IMPLEMENT THIS PLAN:\n# Lamp", &[]), "");
    }

    #[test]
    fn only_what_the_user_typed_is_there_and_repeats_are_one() {
        let agent = Author::Agent(crate::events::Sender::default());
        let items = [
            typed("m1", "typed"),
            said("m2", "scheduled", Author::Automation(None), Value::Null),
            said("m3", "from agent", agent, Value::Null),
            typed("m4", "typed"),
        ];
        let found = entries(&items);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "m4");
    }

    #[test]
    fn a_mention_keeps_its_chip_and_its_record() {
        let mention = json!({"kind": "thread", "contextId": "t-1"});
        let context = json!({"version": 1, "records": [
            mention,
            {"kind": "environment", "contextId": "not-in-the-words"},
            {"kind": "terminal", "contextId": "term-1"},
        ]});
        let text =
            "As in [Lamp](t3-context://v1/thread/t-1) [Shell](t3-context://v1/terminal/term-1)";
        let found = entries(&[said("m1", text, Author::You, context)]);
        assert_eq!(found[0].prompt, "As in [Lamp](t3-context://v1/thread/t-1)");
        assert_eq!(found[0].records, [mention]);
    }

    #[test]
    fn up_goes_back_and_down_returns_to_an_empty_field() {
        let all = entries(&[
            typed("m1", "first"),
            typed("m2", "second"),
            typed("m3", "third"),
        ]);
        let first = step(true, &all, None, "").expect("the newest");
        assert_eq!(first.position, Some(position("m3", "third")));
        let next = step(true, &all, first.position.as_ref(), "third").expect("one before it");
        assert_eq!(next.prompt, "second");
        assert_eq!(
            step(true, &all, Some(&position("m1", "first")), "first"),
            None
        );

        let newer = step(false, &all, next.position.as_ref(), "second").expect("the next");
        assert_eq!(newer.prompt, "third");
        let end = step(false, &all, newer.position.as_ref(), "third").expect("the end");
        assert_eq!((end.position, end.prompt.as_str()), (None, ""));

        // A message that was changed is a new one, and an emptied field starts anew.
        let third = position("m3", "third");
        assert_eq!(step(true, &all, Some(&third), "third edited"), None);
        assert_eq!(step(false, &all, Some(&third), "third edited"), None);
        let again = step(true, &all, Some(&third), "").expect("the newest");
        assert_eq!(again.prompt, "third");
    }
}
