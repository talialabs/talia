//! Which agents run `/goal` themselves, and what they make of it.

use talia_kernel::{Decide, DispatchError};
use talia_model::*;
use talia_rules::{self as rules, GoalCommand};

use crate::refuse::failed;
use crate::{Services, ask};

/// What a message says and brings.
pub(crate) type Content<'a> = (&'a str, &'a [ChatAttachment]);

/// Whether the instance's provider runs `/goal` itself (`goalDriverFor`).
async fn driver(
    services: &Services,
    cx: &Decide<'_>,
    command: &Command,
    instance: &ProviderInstanceId,
) -> Result<Option<String>, DispatchError> {
    let adapter = ask::dispatch_adapter(services, cx, command, instance).await?;
    let driver = adapter.driver().as_str();
    let native = match driver {
        "codex" | "claudeAgent" => true,
        "opencode" | "antigravity" => {
            let capabilities = adapter.capabilities().await;
            let capabilities = capabilities.map_err(|error| failed(cx, command, error))?;
            capabilities.turns.supports_native_goals == Some(Some(true))
        }
        _ => false,
    };
    Ok(native.then(|| driver.to_owned()))
}

/// The goal command a message is, if its provider runs those.
pub(crate) async fn native(
    services: &Services,
    cx: &Decide<'_>,
    command: &Command,
    (text, attachments): Content<'_>,
    instance: &ProviderInstanceId,
) -> Result<Option<GoalCommand>, DispatchError> {
    let Some(goal) = rules::parse_goal_command(text, attachments) else {
        return Ok(None);
    };
    let driver = driver(services, cx, command, instance).await?;
    Ok(driver.map(|_| goal))
}

/// A provider would take a goal control it does not know for a new goal
/// (`ensureGoalCommandSupported`).
pub(crate) async fn ensure_supported(
    services: &Services,
    cx: &Decide<'_>,
    command: &Command,
    (text, attachments): Content<'_>,
    instance: &ProviderInstanceId,
) -> Result<(), DispatchError> {
    let goal = rules::parse_goal_command(text, attachments);
    let Some(goal) = goal.filter(|goal| !matches!(goal, GoalCommand::Set { .. })) else {
        return Ok(());
    };
    let why = match driver(services, cx, command, instance).await?.as_deref() {
        Some("antigravity") => {
            "Antigravity accepts /goal followed by an objective. Interrupt the running turn, then ask Antigravity to stop the current goal."
        }
        Some("claudeAgent") if matches!(goal, GoalCommand::Pause | GoalCommand::Resume) => {
            "Claude goals cannot be paused or resumed. Send /goal clear to remove the goal."
        }
        _ => return Ok(()),
    };
    Err(failed(cx, command, why))
}
