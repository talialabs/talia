//! What is checked before and after a message is decided.

use talia_contracts::{
    OrchestrationV2Actor as Actor, OrchestrationV2AppThreadForkedFrom as ForkedFrom,
    OrchestrationV2AppThreadLineageRelationshipToParent as Relationship,
    OrchestrationV2CommandMessageDispatch as MessageCommand,
    OrchestrationV2CreationSource as CreationSource, OrchestrationV2SubagentOrigin as Origin,
    OrchestrationV2ThreadHandoff as Handoff,
};
use talia_kernel::{Decide, DispatchError, ReadError, RecordFilter};
use talia_model::*;
use talia_prims::js::utf16_len;
use talia_rules::is_compaction_command;

use crate::refuse::{projection, unbuilt, value};

/// Refuses threads whose messages belong elsewhere: a subagent its provider
/// runs, and a thread that moved to another machine (`Orchestrator.ts:8517-8548`).
pub(crate) async fn thread_takes_messages(
    cx: &Decide<'_>,
    command: &Command,
) -> Result<Thread, DispatchError> {
    let thread_id = command.thread_id();
    let thread = cx.reads.find_thread(thread_id).await;
    let thread = thread
        .and_then(|found| found.ok_or_else(|| ReadError::NotFound(thread_id.clone())))
        .map_err(|error| projection(thread_id, error))?;
    if thread.lineage.relationship_to_parent == Some(Relationship::Subagent)
        && thread.creation_source == CreationSource::Provider
    {
        return Err(DispatchError::SubagentReadOnly {
            command_id: command.command_id().clone(),
            thread_id: thread_id.clone(),
        });
    }
    let moved = |label: &str, departed| DispatchError::ThreadMoved {
        command_id: command.command_id().clone(),
        thread_id: thread_id.clone(),
        label: label.to_owned(),
        departed,
    };
    match value(&thread.handoff) {
        Some(Handoff::Variant1(departing)) => Err(moved(&departing.label, false)),
        Some(Handoff::Variant2(departed)) => Err(moved(&departed.label, true)),
        _ => Ok(thread),
    }
}

/// Upstream's `PROVIDER_SEND_TURN_MAX_INPUT_CHARS`, in UTF-16 units.
const MAX_INPUT: usize = 120_000;
const CITATION_START: &str = "[Assistant quote](t3-citation://v1/";

/// A message no provider turn can accept is refused before it is stored
/// (`ensureWithinTurnInputLimit`).
pub(crate) fn within_turn_input_limit(
    cx: &Decide<'_>,
    command: &Command,
    text: &str,
) -> Result<(), DispatchError> {
    let length = utf16_len(text);
    let quotes = text.matches(CITATION_START).count();
    if quotes > 0 {
        // Quotes are written out for the agent. Decoded and written as JSON, a
        // link is at most six times its length; keys and the introduction come
        // on top. A message under that bound fits, whatever its quotes hold.
        if length * 7 + quotes * 400 + 1_000 <= MAX_INPUT {
            return Ok(());
        }
        return Err(unbuilt(cx, command, "Measuring a long message with quotes"));
    }
    if length <= MAX_INPUT {
        return Ok(());
    }
    Err(cx.reject(
        command,
        format!(
            "Message exceeds {} characters after expanding quotes (it has {}). Shorten it and try again.",
            grouped(MAX_INPUT),
            grouped(length)
        ),
    ))
}

/// `toLocaleString("en-US")` of a whole number.
fn grouped(number: usize) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// A message to a delegated child that already gave its result becomes a new
/// task of the parent (`recordSubagentFollowup`, `Orchestrator.ts:11858`). That
/// is not built, and without it the parent would never hear of the answer.
pub(crate) async fn refuse_subagent_follow_up(
    cx: &Decide<'_>,
    command: &Command,
    message: &MessageCommand,
    child: &Thread,
) -> Result<(), DispatchError> {
    let may_start = value(&message.scheduled_task_id).is_none()
        && !is_compaction_command(&message.text, &message.attachments)
        && (message.created_by == Actor::User || message.creation_source == CreationSource::Mcp);
    let own_message = message.created_by != Actor::User
        && value(&message.sender_thread_id) == Some(&message.thread_id);
    let (Some(parent), Some(ForkedFrom::Node(task))) =
        (&child.lineage.parent_thread_id, &child.forked_from)
    else {
        return Ok(());
    };
    if !may_start
        || own_message
        || child.lineage.relationship_to_parent != Some(Relationship::Subagent)
    {
        return Ok(());
    }
    let filter = RecordFilter {
        subagent_ids: Some(vec![task.node_id.clone()]),
        ..Default::default()
    };
    let parent = cx
        .records(parent, &[RecordField::Subagents], filter)
        .await?;
    let answered = parent.subagents.iter().any(|subagent| {
        subagent.origin == Origin::AppOwned
            && subagent.child_thread_id.as_ref() == Some(&child.id)
            && subagent.id == task.node_id
            && subagent.result.is_some()
    });
    if answered {
        return Err(unbuilt(
            cx,
            command,
            "A message to a delegated task that already finished",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn groups_thousands() {
        let text: Vec<_> = [7, 999, 1_000, 120_001, 1_234_567]
            .map(super::grouped)
            .to_vec();
        assert_eq!(text, ["7", "999", "1,000", "120,001", "1,234,567"]);
    }
}
