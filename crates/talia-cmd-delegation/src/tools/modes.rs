//! What a child may do, never more than the thread that delegates
//! (`mcp/delegatedTaskModes.ts`).

use talia_contracts::{ProviderOptionDescriptor, ProviderOptionSelection};
use talia_kernel::AgentToolFailure;
use talia_model::*;
use talia_prims::js;

use super::provider;
use super::refusal;
use crate::support::value;

/// The option an agent's session mode is set with, listed or not
/// (`ACP_SESSION_MODE_OPTION_ID`).
const SESSION_MODE: &str = "_t3/session-mode";

/// Narrowest first.
fn runtime_rank(mode: RuntimeMode) -> u8 {
    match mode {
        RuntimeMode::ApprovalRequired => 0,
        RuntimeMode::AutoAcceptEdits => 1,
        RuntimeMode::Auto => 2,
        RuntimeMode::FullAccess => 3,
    }
}

/// The mode asked for, never broader than the parent's. An inherited one steps
/// down to what the provider offers; one that was asked for is refused.
pub(super) fn runtime_mode(
    parent: RuntimeMode,
    requested: Option<RuntimeMode>,
    instance: &ProviderInstanceId,
    supported: &[RuntimeMode],
) -> Result<RuntimeMode, AgentToolFailure> {
    let resolved = requested.unwrap_or(parent);
    let (asked, limit) = (resolved.as_str(), parent.as_str());
    if runtime_rank(resolved) > runtime_rank(parent) {
        let why = format!("Child runtime mode {asked} is broader than parent mode {limit}.");
        return Err(refusal("runtime_mode_escalation_denied", why));
    }
    if supported.is_empty() || supported.contains(&resolved) {
        return Ok(resolved);
    }
    if requested.is_some() {
        let offered: Vec<&str> = supported.iter().map(|mode| mode.as_str()).collect();
        let offered = offered.join(", ");
        let why = format!(
            "Provider {instance} does not offer runtime mode {asked}, so it would run as approval-required. Use one of: {offered}."
        );
        return Err(refusal("invalid_request", why));
    }
    let allowed = { supported.iter().copied() }
        .filter(|mode| runtime_rank(*mode) <= runtime_rank(resolved))
        .max_by_key(|mode| runtime_rank(*mode));
    Ok(allowed.unwrap_or(RuntimeMode::ApprovalRequired))
}

pub(super) fn interaction_mode(
    parent: ProviderInteractionMode,
    requested: Option<ProviderInteractionMode>,
) -> Result<ProviderInteractionMode, AgentToolFailure> {
    let resolved = requested.unwrap_or(parent);
    if parent == ProviderInteractionMode::Plan && resolved != ProviderInteractionMode::Plan {
        let (asked, limit) = (resolved.as_str(), parent.as_str());
        let why = format!("Child interaction mode {asked} is broader than parent mode {limit}.");
        return Err(refusal("interaction_mode_escalation_denied", why));
    }
    Ok(resolved)
}

fn sets_mode(picked: &ProviderOptionSelection, options: &[ProviderOptionDescriptor]) -> bool {
    *picked.id == *SESSION_MODE || { options.iter() }
        .any(|option| *provider::id(option) == *picked.id && provider::sets_mode(option))
}

/// The options without those that set an agent's own mode
/// (`withoutAgentModePicks`).
pub(super) fn without_agent_mode(
    mut picked: Vec<ProviderOptionSelection>,
    descriptors: &[ProviderOptionDescriptor],
) -> Vec<ProviderOptionSelection> {
    picked.retain(|picked| !sets_mode(picked, descriptors));
    picked
}

/// An agent's own session mode can skip the approvals a runtime mode asks for,
/// so only a caller with full access may pick one. Repeating what the caller
/// already `held` grants nothing new (`refuseAgentModePick`).
pub(super) fn refuse_agent_mode(
    caller: RuntimeMode,
    picked: &[ProviderOptionSelection],
    descriptors: &[ProviderOptionDescriptor],
    held: &[ProviderOptionSelection],
) -> Result<(), AgentToolFailure> {
    if caller == RuntimeMode::FullAccess {
        return Ok(());
    }
    let picks = |picked: &&ProviderOptionSelection| {
        sets_mode(picked, descriptors) && !held.contains(picked)
    };
    let Some(pick) = picked.iter().find(picks) else {
        return Ok(());
    };
    let why = format!(
        "Option {} sets the agent's own mode, which T3 cannot hold to {}. Only a full-access caller may set it; leave it out.",
        pick.id,
        caller.as_str()
    );
    Err(refusal("runtime_mode_escalation_denied", why))
}

/// Providers run a native slash command only when the prompt starts with one
/// (`SLASH_COMMAND_PATTERN`).
fn is_slash_command(prompt: &str) -> bool {
    let Some(rest) = prompt.strip_prefix('/') else {
        return false;
    };
    let end = rest.find(|c| js::is_js_whitespace(c) || c == '/');
    let end = end.unwrap_or(rest.len());
    end > 0 && !rest[end..].starts_with('/')
}

/// The task as its child receives it (`taskPrompt`).
pub(super) fn task_prompt(task: &str, role: Option<&str>) -> String {
    match role {
        Some(role) if role != "general" && !is_slash_command(js::trim_start(task)) => {
            format!("Act as the {role} sub-agent for this task.\n\n{task}")
        }
        _ => task.to_owned(),
    }
}

/// The modes a provider offers. An empty list says it did not tell.
pub(super) fn supported(provider: &talia_kernel::ProviderSnapshot) -> &[RuntimeMode] {
    value(&provider.supported_runtime_modes).map_or(&[], |modes| modes)
}
