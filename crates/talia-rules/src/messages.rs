//! What a message's text asks for: slash commands, goals, compaction and
//! sign-out.

use talia_contracts::OrchestrationV2IdleCompaction as IdleCompaction;
use talia_model::ChatAttachment;
use talia_prims::js;

/// Upstream's `IDLE_COMPACTION_TEXT`.
pub const IDLE_COMPACTION_TEXT: &str = "/compact";

fn normalized(text: &str) -> String {
    js::to_lower_case(js::trim(text))
}

/// A message that only invokes a slash command, such as `/context all`, not a
/// path like `/src/a.ts` (`shared/composerTrigger.ts`, `isSlashCommand`).
#[must_use]
pub fn is_slash_command(text: &str, attachments: &[ChatAttachment]) -> bool {
    if !attachments.is_empty() {
        return false;
    }
    let Some(rest) = js::trim(text).strip_prefix('/') else {
        return false;
    };
    let name = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | ':' | '-')))
        .unwrap_or(rest.len());
    name > 0 && rest[name..].chars().next().is_none_or(js::is_js_whitespace)
}

/// A prompt that only asks the provider to compact, so its turn is the
/// compaction itself (`isCompactionCommandMessage`, for a message of role
/// `user`).
#[must_use]
pub fn is_compaction_command(text: &str, attachments: &[ChatAttachment]) -> bool {
    attachments.is_empty() && normalized(text) == IDLE_COMPACTION_TEXT
}

/// `/compact` or `/logout` (`CommandPolicy.ts`, `isNativeMaintenanceCommand`).
#[must_use]
pub fn is_native_maintenance_command(text: &str, attachments: &[ChatAttachment]) -> bool {
    attachments.is_empty() && matches!(normalized(text).as_str(), IDLE_COMPACTION_TEXT | "/logout")
}

/// A message that signs a provider account out at turn start. With attachments
/// the same text is an ordinary prompt (`CommandPolicy.ts`,
/// `isProviderSignOutPrompt`).
#[must_use]
pub fn is_provider_sign_out_prompt(text: &str, attachments: &[ChatAttachment]) -> bool {
    attachments.is_empty() && normalized(text) == "/logout"
}

/// Why the server sent this `/compact` on its own, `None` for one someone asked
/// for (`idleCompactionOf`). `marked` is the message's `idleCompaction`,
/// `by_server` whether an agent's `server` source created it.
#[must_use]
pub fn idle_compaction_of(
    text: &str,
    attachments: &[ChatAttachment],
    marked: Option<IdleCompaction>,
    by_server: bool,
) -> Option<IdleCompaction> {
    if !is_compaction_command(text, attachments) {
        return None;
    }
    // Servers before `idleCompaction` marked their own as agent-created.
    marked.or_else(|| by_server.then_some(IdleCompaction::BeforeCacheExpires))
}

/// A `/goal` control message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GoalCommand {
    Show,
    Clear,
    Pause,
    Resume,
    Set { objective: String },
}

/// Reads a `/goal` control message. Messages with attachments are ordinary
/// prompts (`parseGoalCommand`).
#[must_use]
pub fn parse_goal_command(text: &str, attachments: &[ChatAttachment]) -> Option<GoalCommand> {
    if !attachments.is_empty() {
        return None;
    }
    let rest = js::trim(text).strip_prefix("/goal")?;
    if !rest.chars().next().is_none_or(js::is_js_whitespace) {
        return None;
    }
    let argument = js::trim(rest);
    Some(match js::to_lower_case(argument).as_str() {
        "" | "edit" => GoalCommand::Show,
        "clear" => GoalCommand::Clear,
        "pause" => GoalCommand::Pause,
        "resume" => GoalCommand::Resume,
        _ => GoalCommand::Set {
            objective: argument.to_owned(),
        },
    })
}
