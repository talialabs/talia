//! The message Claude predicts the user will send next (`promptSuggestion.ts`
//! of `provider-core` and the `prompt_suggestion` branch of the adapter).

use talia_model::Timestamp;
use talia_prims::js;
use talia_provider::{AdapterEvent, StartTurn};

use crate::api::{ProcessId, Step};
use crate::session::ClaudeEvents;

/// `ATTACHMENT_ONLY_BOOTSTRAP_PROMPT` up to its first full stop, in lower case.
const ATTACHMENT_PLACEHOLDER_OPENING: &str =
    "[user attached one or more files without additional text";

/// Whether the turn a person started is one to predict the next message after
/// (`canSuggestPrompt`). Tasks inherit their author's identity and imports lose
/// the original sender, so only what a person just sent counts.
pub fn can_suggest_prompt(input: &StartTurn) -> bool {
    let message = &input.message;
    let compacts =
        message.attachments.is_empty() && js::to_lower_case(js::trim(&message.text)) == "/compact";
    !input.resume
        && input.restart_continuation_of.is_none()
        && message.created_by == "user"
        && matches!(message.creation_source.as_str(), "web" | "mobile")
        && message.scheduled_task_id.is_none()
        && !is_delegated(input)
        && !compacts
}

/// `isDelegatedAppThread`.
fn is_delegated(input: &StartTurn) -> bool {
    use talia_contracts::OrchestrationV2AppThreadLineageRelationshipToParent as Relationship;
    input.app_thread.lineage.relationship_to_parent == Some(Relationship::Subagent)
        || matches!(input.app_thread.delegated_from, Some(Some(_)))
}

/// `repeatsAttachmentPrompt`: a model can echo the text that stands for an
/// upload, or the text of the message it answers.
fn repeats_attachment_prompt(input: &StartTurn, suggestion: &str) -> bool {
    let lower = js::to_lower_case(suggestion);
    // `^Ultrathink:\s*`, without regard to case.
    let unprefixed = match lower.strip_prefix("ultrathink:") {
        Some(rest) => js::trim_start(rest),
        None => &lower,
    };
    if unprefixed.starts_with(ATTACHMENT_PLACEHOLDER_OPENING) {
        return true;
    }
    let inline = input.inline_context_length.unwrap_or(0);
    let own = js::slice(
        &input.message.text,
        i64::try_from(inline).unwrap_or(0),
        None,
    );
    !input.message.attachments.is_empty() && js::to_lower_case(js::trim(&own)) == lower
}

/// `^Update on pull request #\d+(?: \(|[,:])`, without regard to case.
fn is_pull_request_update(text: &str) -> bool {
    let lower = js::to_lower_case(text);
    let Some(rest) = lower.strip_prefix("update on pull request #") else {
        return false;
    };
    let after = rest.trim_start_matches(|digit: char| digit.is_ascii_digit());
    after.len() < rest.len()
        && (after.starts_with(" (") || after.starts_with(',') || after.starts_with(':'))
}

/// The trimmed suggestion to offer after the turn, or `None` when it is not
/// worth offering (`offerablePromptSuggestion`).
/// The suggestion to offer after `input`'s turn, or `None` when it is not worth
/// offering (`offerablePromptSuggestion`).
pub fn offerable<'a>(input: &StartTurn, suggestion: &'a str) -> Option<&'a str> {
    let text = js::trim(suggestion);
    // `[\p{L}\p{N}]`: models asked to "reply with nothing" send a lone dash.
    static LETTER: std::sync::OnceLock<Option<regex::Regex>> = std::sync::OnceLock::new();
    let letter = LETTER.get_or_init(|| regex::Regex::new(r"[\p{L}\p{N}]").ok());
    let says_something = letter.as_ref().is_some_and(|letter| letter.is_match(text));
    let refused = !says_something
        || is_delegated(input)
        || text.starts_with("Delegated task")
        || is_pull_request_update(text)
        || repeats_attachment_prompt(input, text);
    (!refused).then_some(text)
}

impl ClaudeEvents {
    /// A `prompt_suggestion` line of a CLI that was started with suggestions on,
    /// while the setting still is. It comes after the `result`, so it is offered
    /// only while that completed turn is still the latest.
    pub fn prompt_suggestion(
        &mut self,
        process: ProcessId,
        suggestion: &str,
        now: Timestamp,
    ) -> Step {
        self.now = now;
        let offered = self
            .process
            .as_ref()
            .filter(|live| live.id == process && self.active.is_none())
            .and_then(|live| self.settled(&live.native_thread_id))
            .map(|turn| &turn.turn.input)
            .filter(|input| can_suggest_prompt(input))
            .and_then(|input| {
                let text = offerable(input, suggestion)?.to_owned();
                Some((input.thread_id.clone(), input.run_id.clone(), text))
            });
        if let Some((thread, run, text)) = offered {
            self.emit(AdapterEvent::PromptSuggestion { thread, run, text });
        }
        self.take()
    }
}
