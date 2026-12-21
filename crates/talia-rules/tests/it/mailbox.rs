use serde_json::{Value, json};
use talia_contracts::OrchestrationV2TurnItemUserMessage as UserMessageItem;
use talia_model::*;
use talia_rules::{self as rules, PromptMessage, Sender};

use crate::support::{Case, check, read};

#[test]
fn matches_upstream() {
    check(include_str!("../data/cases_mailbox.jsonl"), answer);
}

fn each<T>(records: &[T], found: impl Fn(&T) -> bool) -> Value {
    json!(records.iter().map(found).collect::<Vec<_>>())
}

fn answer(case: &Case) -> Value {
    let r = || case.records();
    match case.function {
        "delegated_completion_text" => {
            json!(rules::delegated_completion_text(
                &case.arg::<Vec<NodeId>>("taskIds")
            ))
        }
        "with_message_sender_note" => {
            let message: Message = case.arg("message");
            json!(rules::with_message_sender_note(
                Sender::of_message(&message),
                &message.text
            ))
        }
        "message_reference" => {
            let opens_thread = case.flag("opensThread");
            if case.flag("item") {
                let TurnItem::UserMessage(item) = read::<TurnItem>(&case.args["message"]) else {
                    panic!("not a user message");
                };
                let item: &UserMessageItem = &item;
                json!(rules::message_reference(
                    PromptMessage::Item(item),
                    opens_thread
                ))
            } else {
                let message: Message = case.arg("message");
                json!(rules::message_reference(
                    PromptMessage::Message(&message),
                    opens_thread
                ))
            }
        }
        "is_launch_completion" => each(&r().messages, rules::is_launch_completion),
        "is_launch_notice_item" => each(&r().turn_items, rules::is_launch_notice_item),
        "is_unread_steer" => each(&r().turn_items, rules::is_unread_steer),
        "is_buffered_provider_notification" => {
            each(&r().messages, rules::is_buffered_provider_notification)
        }
        "is_undelivered_mailbox_steer" => json!(
            (1..=7)
                .map(|n| {
                    let id = MessageId::new(format!("msg-{n}")).expect("an id");
                    rules::is_undelivered_mailbox_steer(r(), &id)
                })
                .collect::<Vec<_>>()
        ),
        other => panic!("no arm for {other}"),
    }
}
